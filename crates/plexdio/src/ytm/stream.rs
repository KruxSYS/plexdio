//! Song → playable stream URL.
//!
//! The web clients need a PO token and a JavaScript challenge solver before YouTube hands out
//! media, which would mean shipping a JS engine. A few first-party clients don't, and return plain
//! AAC URLs (itag 140, `audio/mp4`, about 128 kb/s) that the decoder already plays. They are listed
//! in [`CLIENTS`], tried in order; when YouTube breaks one, update this table (yt-dlp's
//! `extractor/youtube/_base.py` `INNERTUBE_CLIENTS` is the reference: entries with
//! `REQUIRE_JS_PLAYER: False` and no HTTPS `GVS_PO_TOKEN_POLICY`).
//!
//! On desktop, yt-dlp is the last resort (`yt-dlp -f 140 -g`): the copy installed from Settings
//! (see [`super::ytdlp_install`]) first, then one on the PATH. Nothing is bundled.
//!
//! [`YtQuality`] picks between the two AAC formats these clients offer: itag 140 (about 128 kb/s
//! AAC-LC) and itag 139 (about 48 kb/s HE-AAC). There is no AAC format in between, so there is
//! no "Normal" tier.
//!
//! URLs expire after a few hours, so a song is resolved when it is opened, never when listed.
//! YouTube throttles one long download of a whole file to about twice real time, but serves
//! bounded byte ranges at full speed, so the audio cache fetches these in [`CHUNK`]-sized ranges.

use super::client::YtClient;
use super::{Result, YtError};
use serde_json::Value;

/// Bytes per range request when downloading a stream.
pub const CHUNK: u64 = 1 << 20;

/// YouTube Music stream quality (Settings → YouTube Music).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum YtQuality {
    /// itag 140, about 128 kb/s (the best these clients give).
    #[default]
    High,
    /// itag 139, about 48 kb/s HE-AAC.
    Low,
}

impl YtQuality {
    pub const ALL: [YtQuality; 2] = [YtQuality::High, YtQuality::Low];

    pub fn label(self) -> &'static str {
        match self {
            YtQuality::High => "High (Auto)",
            YtQuality::Low => "Low",
        }
    }

    /// The preferred itag.
    pub fn itag(self) -> u64 {
        match self {
            YtQuality::High => 140,
            YtQuality::Low => 139,
        }
    }

    /// yt-dlp's `-f` format selector.
    pub fn ytdlp_format(self) -> &'static str {
        match self {
            YtQuality::High => "140/bestaudio[ext=m4a]",
            YtQuality::Low => "139/worstaudio[ext=m4a]/bestaudio[ext=m4a]",
        }
    }
}

static QUALITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Set the quality used from the next stream resolved on.
pub fn set_quality(q: YtQuality) {
    QUALITY.store(q as u8, std::sync::atomic::Ordering::Relaxed);
}

pub fn quality() -> YtQuality {
    match QUALITY.load(std::sync::atomic::Ordering::Relaxed) {
        1 => YtQuality::Low,
        _ => YtQuality::High,
    }
}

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

/// Tried in order (a client whose URL was refused mid-download goes last for a while, see
/// [`refused`]). Values from yt-dlp 2026.12.12. ANDROID_VR was dropped on 2026-12-16: its URLs
/// now need a stream PO token and answer 403 after the first megabyte; IOS_PRODUCER went first
/// because it served every song whole in that day's probe.
pub static CLIENTS: &[ClientDef] = &[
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
        key: "visionos",
        name: "VISIONOS",
        id: 101,
        version: "1.02",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        device: &[("deviceMake", "Apple"), ("deviceModel", "RealityDevice17,1"), ("osName", "visionOS"), ("osVersion", "26.5.23O471")],
        android_sdk: None,
    },
];

/// How long a client whose stream URL was refused goes to the back of the order.
const REFUSED_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 60);

static REFUSED: std::sync::Mutex<Vec<(&'static str, std::time::Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// A stream URL from client `key` was refused (HTTP 403) mid-download: try the others first for
/// [`REFUSED_FOR`].
pub fn refused(key: &str) {
    let Some(c) = CLIENTS.iter().find(|c| c.key == key) else {
        return;
    };
    if let Ok(mut r) = REFUSED.lock() {
        r.retain(|(k, _)| *k != c.key);
        r.push((c.key, std::time::Instant::now()));
    }
}

/// [`CLIENTS`] in the order to try now: recently refused ones last.
fn client_order() -> Vec<&'static ClientDef> {
    let now = std::time::Instant::now();
    let refused: Vec<&'static str> = REFUSED
        .lock()
        .map(|mut r| {
            r.retain(|(_, t)| now.duration_since(*t) < REFUSED_FOR);
            r.iter().map(|(k, _)| *k).collect()
        })
        .unwrap_or_default();
    order_after(&refused)
}

/// [`CLIENTS`] with the `refused` ones last.
fn order_after(refused: &[&str]) -> Vec<&'static ClientDef> {
    let mut order: Vec<&'static ClientDef> = CLIENTS.iter().collect();
    // Stable: the table order holds within each group.
    order.sort_by_key(|c| refused.contains(&c.key));
    order
}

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
    /// Length of the audio: the format's `approxDurationMs`, else size / bitrate.
    pub duration_ms: Option<u64>,
}

/// The AAC stream of a player response for quality `q` (the preferred itag, else the closest AAC
/// format), or why there is none. Returns the URL, length, itag and duration (ms).
pub fn pick(v: &Value, q: YtQuality) -> Result<(String, Option<u64>, u64, Option<u64>)> {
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
    let bitrate = |f: &&Value| f.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
    let f = formats
        .iter()
        .filter(usable)
        .find(|f| f.get("itag").and_then(Value::as_u64) == Some(q.itag()))
        .or_else(|| {
            let all = formats.iter().filter(usable).filter(aac);
            match q {
                YtQuality::High => all.max_by_key(bitrate),
                YtQuality::Low => all.min_by_key(bitrate),
            }
        })
        .ok_or_else(|| YtError::Unplayable("no AAC audio stream".into()))?;
    let itag = f.get("itag").and_then(Value::as_u64).unwrap_or(0);
    let url = f
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let len = f
        .get("contentLength")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok());
    Ok((url, len, itag, format_duration(f, len)))
}

/// A format's duration in ms: `approxDurationMs`, else `contentLength * 8000 / bitrate`.
pub fn format_duration(f: &Value, len: Option<u64>) -> Option<u64> {
    let approx = f
        .get("approxDurationMs")
        .and_then(|d| d.as_str().and_then(|s| s.parse().ok()).or_else(|| d.as_u64()))
        .filter(|&d: &u64| d > 0);
    let bitrate = f
        .get("averageBitrate")
        .or_else(|| f.get("bitrate"))
        .and_then(Value::as_u64)
        .filter(|&b| b > 0);
    approx.or_else(|| Some(len? * 8000 / bitrate?))
}

/// Resolve a video through the client table, then yt-dlp (desktop, when installed).
pub fn resolve(client: &YtClient, video_id: &str) -> Result<Resolved> {
    let q = quality();
    let mut last = YtError::Unplayable("no stream client configured".into());
    for (round, c) in client_order().into_iter().enumerate() {
        match client.player(c, video_id).and_then(|v| pick(&v, q)) {
            Ok((url, length, itag, duration_ms)) => {
                log::info!("youtube: {video_id} resolved via {} (itag {itag}, quality {q:?})", c.key);
                return Ok(Resolved {
                    url,
                    length,
                    user_agent: c.user_agent,
                    via: c.key,
                    duration_ms,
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
    if let Some(r) = ytdlp::resolve(video_id, q) {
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
                duration_ms: r.duration_ms,
                via: r.via.to_string(),
            })
            .map_err(|e| e.to_string())
    }

    fn refused(&self, via: &str) {
        refused(via);
    }
}

/// The `yt-dlp` fallback (desktop only, and only when the user has it installed).
pub mod ytdlp {
    use super::{Resolved, Result, YtError, YtQuality};
    use std::path::PathBuf;

    /// The yt-dlp to run: the one installed from Settings, else one on the PATH.
    pub fn path() -> Option<PathBuf> {
        super::super::ytdlp_install::installed().or_else(path_lookup)
    }

    /// `yt-dlp` on the PATH, looked up once.
    pub fn path_lookup() -> Option<PathBuf> {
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

    pub fn resolve(video_id: &str, q: YtQuality) -> Option<Result<Resolved>> {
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
            q.ytdlp_format(),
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
                log::info!("youtube: {video_id} resolved via yt-dlp (quality {q:?})");
                Ok(Resolved {
                    url,
                    length: None,
                    user_agent: super::super::client::BROWSER_UA,
                    via: "yt-dlp",
                    // `-g` prints only the URL: the decoder supplies the length (engine fallback).
                    duration_ms: None,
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
        let (url, len, itag, dur) = pick(&v, YtQuality::High).unwrap();
        assert!(url.contains("itag=140") && itag == 140);
        assert!(dur.unwrap() > 1000);
        assert!(len.unwrap() > 1_000_000);
    }

    #[test]
    fn falls_back_to_other_aac_and_rejects_opus_only() {
        let v = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [
            { "itag": 251, "url": "u251", "mimeType": "audio/webm; codecs=\"opus\"" },
            { "itag": 139, "url": "u139", "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "bitrate": 48000 },
        ] } });
        assert_eq!(pick(&v, YtQuality::High).unwrap().0, "u139");
        let opus = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [{ "itag": 251, "url": "u", "mimeType": "audio/webm" }] } });
        assert!(matches!(pick(&opus, YtQuality::High), Err(YtError::Unplayable(_))));
        let cipher = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [{ "itag": 140, "signatureCipher": "s=..", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"" }] } });
        assert!(pick(&cipher, YtQuality::Low).is_err());
    }

    #[test]
    fn quality_picks_the_closest_aac_format() {
        let both = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [
            { "itag": 140, "url": "u140", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000 },
            { "itag": 139, "url": "u139", "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "bitrate": 48000 },
            { "itag": 251, "url": "u251", "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 140000 },
        ] } });
        assert_eq!(pick(&both, YtQuality::High).unwrap().2, 140);
        assert_eq!(pick(&both, YtQuality::Low).unwrap().2, 139);
        // Only 140 offered: Low falls back to it.
        let only = json!({ "playabilityStatus": { "status": "OK" }, "streamingData": { "adaptiveFormats": [
            { "itag": 140, "url": "u140", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"" },
        ] } });
        assert_eq!(pick(&only, YtQuality::Low).unwrap().2, 140);
        set_quality(YtQuality::Low);
        assert_eq!(quality(), YtQuality::Low);
        set_quality(YtQuality::High);
        assert_eq!(quality(), YtQuality::High);
        assert!(YtQuality::Low.ytdlp_format().starts_with("139/"));
    }

    #[test]
    fn a_refused_client_goes_last() {
        let first = CLIENTS[0].key;
        assert_eq!(order_after(&[])[0].key, first);
        let order = order_after(&[first]);
        assert_eq!(order.len(), CLIENTS.len());
        assert_eq!(order.last().unwrap().key, first);
        // A refusal counts from then on. (Other tests in this process may have added theirs.)
        refused(first);
        assert_ne!(client_order()[0].key, first);
    }

    #[test]
    fn unplayable_reason_is_kept() {
        let v = json!({ "playabilityStatus": { "status": "LOGIN_REQUIRED", "reason": "Sign in to confirm you’re not a bot" } });
        let Err(YtError::Unplayable(msg)) = pick(&v, YtQuality::High) else {
            panic!()
        };
        assert!(msg.contains("not a bot") && msg.contains("LOGIN_REQUIRED"));
    }
}
