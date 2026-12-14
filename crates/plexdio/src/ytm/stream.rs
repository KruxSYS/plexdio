//! Song → playable stream URL.
//!
//! The web clients need a PO token and a JavaScript challenge solver before YouTube hands out
//! media, which would mean shipping a JS engine. A few first-party clients don't, and return plain
//! AAC URLs (itag 140, `audio/mp4`, about 128 kb/s) that the decoder already plays. They are listed
//! in [`CLIENTS`], tried in order; when YouTube breaks one, update this table (yt-dlp's
//! `extractor/youtube/_base.py` `INNERTUBE_CLIENTS` is the reference: entries with
//! `REQUIRE_JS_PLAYER: False` and no HTTPS `GVS_PO_TOKEN_POLICY`).
//!
//! On desktop, a `yt-dlp` already on the PATH is the last resort (`yt-dlp -f 140 -g`). Nothing is
//! bundled or downloaded.
//!
//! URLs expire after a few hours, so a song is resolved when it is opened, never when listed.
//! YouTube throttles one long download of a whole file to about twice real time, but serves
//! bounded byte ranges at full speed, so the audio cache fetches these in [`CHUNK`]-sized ranges.

use super::client::YtClient;
use super::{Result, YtError};
use serde_json::Value;

/// Bytes per range request when downloading a stream.
pub const CHUNK: u64 = 1 << 20;

/// A client that gets plain stream URLs without a PO token or JS player.
#[derive(Debug)]
pub struct ClientDef {
    /// Short name for logs and settings ("visionos").
    pub key: &'static str,
    /// `clientName` in the request context.
    pub name: &'static str,
    /// `X-YouTube-Client-Name`.
    pub id: u32,
    pub version: &'static str,
    pub user_agent: &'static str,
    /// Extra context fields (`deviceMake`, `osName`…).
    pub device: &'static [(&'static str, &'static str)],
    pub android_sdk: Option<u32>,
}

/// Tried in order. Values from yt-dlp 2026.12.12; all three returned itag 140 in the
/// 2026-12-14 probe (`tools/ytm/probe.py`).
pub static CLIENTS: &[ClientDef] = &[
    ClientDef {
        key: "visionos",
        name: "VISIONOS",
        id: 101,
        version: "1.02",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        device: &[("deviceMake", "Apple"), ("deviceModel", "RealityDevice17,1"), ("osName", "visionOS"), ("osVersion", "26.5.23O471")],
        android_sdk: None,
    },
    ClientDef {
        key: "ios_producer",
        name: "IOS_PRODUCER",
        id: 92,
        version: "0.147.945",
        user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        device: &[("deviceMake", "Apple"), ("deviceModel", "iPhone16,2"), ("osName", "iPhone"), ("osVersion", "18.3.2.22D82")],
        android_sdk: None,
    },
    ClientDef {
        key: "android_vr",
        name: "ANDROID_VR",
        id: 28,
        version: "1.65.10",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        device: &[("deviceMake", "Oculus"), ("deviceModel", "Quest 3"), ("osName", "Android"), ("osVersion", "12L")],
        android_sdk: Some(32),
    },
];

/// A resolved stream.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub url: String,
    /// Total size in bytes, when the player response says.
    pub length: Option<u64>,
    /// Send this `User-Agent` when downloading.
    pub user_agent: &'static str,
    /// Which client (or "yt-dlp") resolved it.
    pub via: &'static str,
}

/// The AAC stream of a player response, or why there is none.
pub fn pick(v: &Value) -> Result<(String, Option<u64>)> {
    let status = v
        .pointer("/playabilityStatus/status")
        .and_then(Value::as_str)
        .unwrap_or("");
    if status != "OK" {
        let reason = v
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or("not playable");
        return Err(YtError::Unplayable(format!("{reason} ({status})")));
    }
    let formats = v
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let usable = |f: &&Value| f.get("url").and_then(Value::as_str).is_some();
    let aac = |f: &&Value| {
        f.get("mimeType")
            .and_then(Value::as_str)
            .is_some_and(|m| m.starts_with("audio/mp4") && m.contains("mp4a"))
    };
    let f = formats
        .iter()
        .filter(usable)
        .find(|f| f.get("itag").and_then(Value::as_u64) == Some(140))
        .or_else(|| {
            formats
                .iter()
                .filter(usable)
                .filter(aac)
                .max_by_key(|f| f.get("bitrate").and_then(Value::as_u64).unwrap_or(0))
        })
        .ok_or_else(|| YtError::Unplayable("no AAC audio stream".into()))?;
    let url = f
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let len = f
        .get("contentLength")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    Ok((url, len))
}

/// Resolve a video through the client table, then yt-dlp (desktop, when installed).
pub fn resolve(client: &YtClient, video_id: &str) -> Result<Resolved> {
    let mut last = YtError::Unplayable("no stream client configured".into());
    for (round, c) in CLIENTS.iter().enumerate() {
        match client.player(c, video_id).and_then(|v| pick(&v)) {
            Ok((url, length)) => {
                log::debug!("youtube: {video_id} resolved via {}", c.key);
                return Ok(Resolved {
                    url,
                    length,
                    user_agent: c.user_agent,
                    via: c.key,
                });
            }
            Err(e) => {
                log::info!("youtube: {} could not resolve {video_id}: {e}", c.key);
                // A refused visitor id: get a fresh one for the next client.
                if round == 0
                    && matches!(&e, YtError::Unplayable(r) if r.contains("LOGIN_REQUIRED"))
                {
                    client.reset_visitor();
                }
                last = e;
            }
        }
    }
    if let Some(r) = ytdlp::resolve(video_id) {
        return r;
    }
    Err(last)
}

/// The audio cache's view of the resolver.
pub struct Resolver(pub std::sync::Arc<YtClient>);

impl crate::audio::source::StreamResolver for Resolver {
    fn resolve(
        &self,
        video_id: &str,
    ) -> std::result::Result<crate::audio::source::ResolvedStream, String> {
        resolve(&self.0, video_id)
            .map(|r| crate::audio::source::ResolvedStream {
                url: r.url,
                user_agent: r.user_agent.to_string(),
            })
            .map_err(|e| e.to_string())
    }
}

/// The `yt-dlp` fallback (desktop only, and only when the user has it installed).
pub mod ytdlp {
    use super::{Resolved, Result, YtError};
    use std::path::PathBuf;

    /// `yt-dlp` on the PATH, looked up once.
    pub fn path() -> Option<PathBuf> {
        static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        FOUND
            .get_or_init(|| {
                if cfg!(target_os = "android") {
                    return None;
                }
                let names: &[&str] = if cfg!(windows) {
                    &["yt-dlp.exe", "yt-dlp"]
                } else {
                    &["yt-dlp"]
                };
                std::env::var_os("PATH").and_then(|p| {
                    std::env::split_paths(&p)
                        .flat_map(|d| names.iter().map(move |n| d.join(n)))
                        .find(|f| f.is_file())
                })
            })
            .clone()
    }

    pub fn resolve(video_id: &str) -> Option<Result<Resolved>> {
        let exe = path()?;
        if !video_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Some(Err(YtError::Unplayable("bad video id".into())));
        }
        let mut cmd = std::process::Command::new(exe);
        cmd.args([
            "-f",
            "140/bestaudio[ext=m4a]",
            "-g",
            "--no-warnings",
            "--no-playlist",
            "--",
        ])
        .arg(format!("https://music.youtube.com/watch?v={video_id}"));
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Some(Err(YtError::Unplayable(format!("yt-dlp: {e}")))),
        };
        let started = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() > std::time::Duration::from_secs(45) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Some(Err(YtError::Unplayable("yt-dlp timed out".into())));
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(e) => return Some(Err(YtError::Unplayable(format!("yt-dlp: {e}")))),
            }
        }
        let out = match child.wait_with_output() {
            Ok(o) => o,
            Err(e) => return Some(Err(YtError::Unplayable(format!("yt-dlp: {e}")))),
        };
        let url = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("https://"))
            .map(str::to_string);
        Some(match url {
            Some(url) => {
                log::debug!("youtube: {video_id} resolved via yt-dlp");
                Ok(Resolved {
                    url,
                    length: None,
                    user_agent: super::super::client::BROWSER_UA,
                    via: "yt-dlp",
                })
            }
            None => {
                let err = String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("no URL")
                    .chars()
                    .take(200)
                    .collect::<String>();
                Err(YtError::Unplayable(format!("yt-dlp: {err}")))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_itag_140_from_the_live_response() {
        let path = format!(
            "{}/tests/fixtures/ytm/player_visionos.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let v: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let (url, len) = pick(&v).unwrap();
        assert!(url.contains("itag=140"));
        assert!(len.unwrap() > 1_000_000);
    }

    #[test]
    fn falls_back_to_other_aac_and_rejects_opus_only() {
        let v = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [
            { "itag": 251, "url": "u251", "mimeType": "audio/webm; codecs=\"opus\"" },
            { "itag": 139, "url": "u139", "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "bitrate": 48000 },
        ] } });
        assert_eq!(pick(&v).unwrap().0, "u139");
        let opus = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [{ "itag": 251, "url": "u", "mimeType": "audio/webm" }] } });
        assert!(matches!(pick(&opus), Err(YtError::Unplayable(_))));
        let cipher = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [{ "itag": 140, "signatureCipher": "s=..", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"" }] } });
        assert!(pick(&cipher).is_err());
    }

    #[test]
    fn unplayable_reason_is_kept() {
        let v = json!({ "playabilityStatus": { "status": "LOGIN_REQUIRED", "reason": "Sign in to confirm you’re not a bot" } });
        let Err(YtError::Unplayable(msg)) = pick(&v) else {
            panic!()
        };
        assert!(msg.contains("not a bot") && msg.contains("LOGIN_REQUIRED"));
    }
}
