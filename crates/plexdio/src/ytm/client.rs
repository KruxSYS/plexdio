//! InnerTube calls over ureq, without an account.
//!
//! Metadata calls go to `music.youtube.com` as the YouTube Music web client (`WEB_REMIX`); stream
//! resolution goes to `www.youtube.com` as one of [`super::stream::CLIENTS`]. With `--ytm-url`
//! (tests and mockplex) both point at one base URL. Every call is anonymous: Plexdio never sends a
//! Google cookie.

use super::parse;
use super::stream::ClientDef;
use super::{Page, Result, YtError};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

/// The YouTube Music web client version sent with metadata calls (December 2026).
pub const WEB_REMIX_VERSION: &str = "1.20261201.01.00";
/// A current desktop browser; metadata calls look like the web app's own.
pub const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
/// The YouTube Music web app's origin.
pub const ORIGIN: &str = "https://music.youtube.com";

/// Where the calls go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// `https://music.youtube.com` (metadata).
    pub music: String,
    /// `https://www.youtube.com` (`player`).
    pub www: String,
}

impl Endpoints {
    pub fn live() -> Self {
        Self {
            music: ORIGIN.into(),
            www: "https://www.youtube.com".into(),
        }
    }

    /// One base for everything (mockplex).
    pub fn single(base: &str) -> Self {
        let base = base.trim_end_matches('/').to_string();
        Self {
            music: base.clone(),
            www: base,
        }
    }
}

pub struct YtClient {
    agent: ureq::Agent,
    pub endpoints: Endpoints,
    /// The visitor id: without one the player API answers "Sign in to confirm you're not a bot".
    visitor: Mutex<Option<String>>,
}

pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into()
}

impl YtClient {
    pub fn new(endpoints: Endpoints) -> Self {
        Self {
            agent: agent(Duration::from_secs(20)),
            endpoints,
            visitor: Mutex::new(None),
        }
    }

    /// POST JSON and read the answer.
    fn post(&self, url: &str, headers: &[(&str, String)], body: &Value) -> Result<Value> {
        let mut req = self
            .agent
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        for (k, v) in headers {
            req = req.header(*k, v.as_str());
        }
        let resp = req.send(body.to_string().as_bytes()).map_err(|e| match e {
            ureq::Error::Timeout(_) => YtError::Network("timed out".into()),
            other => YtError::Network(other.to_string()),
        })?;
        let status = resp.status().as_u16();
        let mut bytes = Vec::new();
        resp.into_body()
            .into_with_config()
            .limit(32 * 1024 * 1024)
            .reader()
            .read_to_end(&mut bytes)
            .map_err(|e| YtError::Network(e.to_string()))?;
        match status {
            200..=299 => serde_json::from_slice(&bytes).map_err(|e| YtError::Parse(e.to_string())),
            s => Err(YtError::Http(s)),
        }
    }

    fn remember_visitor(&self, v: &Value) {
        if let (Some(vd), Ok(mut slot)) = (parse::visitor_data(v), self.visitor.lock()) {
            if slot.is_none() {
                *slot = Some(vd);
            }
        }
    }

    /// A metadata call as the YouTube Music web app.
    pub fn music(&self, endpoint: &str, mut body: Value, query: &str) -> Result<Value> {
        body["context"] = json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": WEB_REMIX_VERSION, "hl": "en" }, "user": {} });
        let mut headers = vec![
            ("Origin", ORIGIN.to_string()),
            ("Referer", format!("{ORIGIN}/")),
            ("User-Agent", BROWSER_UA.to_string()),
            ("X-YouTube-Client-Name", "67".to_string()),
            ("X-YouTube-Client-Version", WEB_REMIX_VERSION.to_string()),
        ];
        if let Some(vd) = self.visitor.lock().ok().and_then(|v| v.clone()) {
            headers.push(("X-Goog-Visitor-Id", vd));
        }
        let url = format!(
            "{}/youtubei/v1/{endpoint}?prettyPrint=false{query}",
            self.endpoints.music
        );
        let v = self.post(&url, &headers, &body)?;
        self.remember_visitor(&v);
        Ok(v)
    }

    /// A song's radio as a page: "Mix" (the song, then what YouTube plays after it), followed by
    /// the shelves of its Related tab when that loads.
    pub fn radio(&self, video_id: &str) -> Result<Page> {
        let v = self.music(
            "next",
            json!({ "videoId": video_id, "playlistId": format!("RDAMVM{video_id}"), "isAudioOnly": true }),
            "",
        )?;
        let (songs, related) = parse::radio(&v);
        let mut sections = vec![super::Section {
            title: "Mix".into(),
            items: songs.into_iter().map(super::Item::Song).collect(),
        }];
        if let Some(id) = related {
            match self.browse(&id) {
                Ok(p) => sections.extend(p.sections),
                Err(e) => log::info!("youtube: related to {video_id}: {e}"),
            }
        }
        Ok(Page { header: None, sections, continuation: None })
    }

    pub fn browse(&self, browse_id: &str) -> Result<Page> {
        self.music("browse", json!({ "browseId": browse_id }), "")
            .map(|v| parse::page(&v))
    }

    /// The next page of a long list.
    pub fn continuation(&self, token: &str) -> Result<Page> {
        let t = urlencoding::encode(token);
        self.music(
            "browse",
            json!({ "continuation": token }),
            &format!("&ctoken={t}&continuation={t}&type=next"),
        )
        .map(|v| parse::page(&v))
    }

    /// Search; `params` narrows it (e.g. songs only), `None` searches everything.
    pub fn search(&self, query: &str, params: Option<&str>) -> Result<Page> {
        let mut body = json!({ "query": query });
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        self.music("search", body, "").map(|v| parse::page(&v))
    }

    /// A visitor id for the stream clients (fetched once, then kept).
    pub fn visitor(&self) -> Result<String> {
        if let Some(v) = self.visitor.lock().ok().and_then(|v| v.clone()) {
            return Ok(v);
        }
        let v = self.music("visitor_id", json!({}), "")?;
        parse::visitor_data(&v).ok_or_else(|| YtError::Parse("no visitorData".into()))
    }

    /// Forget the visitor id (after the player refused it).
    pub fn reset_visitor(&self) {
        if let Ok(mut v) = self.visitor.lock() {
            *v = None;
        }
    }

    /// The player response for a video as one of the stream clients.
    pub fn player(&self, client: &ClientDef, video_id: &str) -> Result<Value> {
        let visitor = self.visitor()?;
        let mut c =
            json!({ "clientName": client.name, "clientVersion": client.version, "hl": "en" });
        for (k, v) in client.device {
            c[*k] = json!(v);
        }
        if let Some(sdk) = client.android_sdk {
            c["androidSdkVersion"] = json!(sdk);
        }
        // In the context too, not only the header: without it the stream URLs of music songs
        // answer 403 after the first megabyte (December 2026).
        c["visitorData"] = json!(visitor);
        let body = json!({
            "context": { "client": c },
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": { "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" } },
        });
        let headers = [
            ("User-Agent", client.user_agent.to_string()),
            ("X-YouTube-Client-Name", client.id.to_string()),
            ("X-YouTube-Client-Version", client.version.to_string()),
            ("X-Goog-Visitor-Id", visitor.clone()),
            ("Origin", "https://www.youtube.com".to_string()),
        ];
        self.post(
            &format!(
                "{}/youtubei/v1/player?prettyPrint=false",
                self.endpoints.www
            ),
            &headers,
            &body,
        )
    }
}
