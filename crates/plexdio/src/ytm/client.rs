//! InnerTube calls over ureq.
//!
//! Metadata calls go to `music.youtube.com` as the YouTube Music web client (`WEB_REMIX`); stream
//! resolution goes to `www.youtube.com` as one of [`super::stream::CLIENTS`]. With `--ytm-url`
//! (tests and mockplex) both point at one base URL.

use super::auth;
use super::parse;
use super::stream::ClientDef;
use super::{Page, Result, YtError};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

/// The YouTube Music web client version sent with metadata calls (December 2026).
pub const WEB_REMIX_VERSION: &str = "1.20261201.01.00";
/// A current desktop browser; metadata calls look like the web app's own.
pub const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";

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
            music: "https://music.youtube.com".into(),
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
    cookie: RwLock<Option<String>>,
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
    pub fn new(endpoints: Endpoints, cookie: Option<String>) -> Self {
        Self {
            agent: agent(Duration::from_secs(20)),
            endpoints,
            cookie: RwLock::new(cookie),
            visitor: Mutex::new(None),
        }
    }

    pub fn set_cookie(&self, cookie: Option<String>) {
        if let Ok(mut c) = self.cookie.write() {
            *c = cookie;
        }
    }

    pub fn cookie(&self) -> Option<String> {
        self.cookie.read().ok()?.clone()
    }

    pub fn signed_in(&self) -> bool {
        self.cookie().is_some()
    }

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
            other => YtError::Network(auth::redact(&other.to_string(), self.cookie().as_deref())),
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
            401 if self.signed_in() => Err(YtError::SignedOut),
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

    /// A metadata call as the YouTube Music web app, signed in when there is a cookie.
    pub fn music(&self, endpoint: &str, mut body: Value, query: &str) -> Result<Value> {
        body["context"] = json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": WEB_REMIX_VERSION, "hl": "en" }, "user": {} });
        let mut headers = vec![
            ("Origin", auth::ORIGIN.to_string()),
            ("Referer", format!("{}/", auth::ORIGIN)),
            ("User-Agent", BROWSER_UA.to_string()),
            ("X-YouTube-Client-Name", "67".to_string()),
            ("X-YouTube-Client-Version", WEB_REMIX_VERSION.to_string()),
        ];
        if let Some(vd) = self.visitor.lock().ok().and_then(|v| v.clone()) {
            headers.push(("X-Goog-Visitor-Id", vd));
        }
        let cookie = self.cookie();
        if let Some(c) = &cookie {
            if let Some(a) = auth::authorization(c) {
                headers.push(("Authorization", a));
            }
            headers.push(("Cookie", c.clone()));
            headers.push(("X-Goog-AuthUser", "0".into()));
            headers.push(("X-Origin", auth::ORIGIN.into()));
        }
        let url = format!(
            "{}/youtubei/v1/{endpoint}?prettyPrint=false{query}",
            self.endpoints.music
        );
        let v = self.post(&url, &headers, &body)?;
        self.remember_visitor(&v);
        if cookie.is_some() && parse::logged_in(&v) == Some(false) {
            return Err(YtError::SignedOut);
        }
        Ok(v)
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

    /// The signed-in account's name; [`YtError::SignedOut`] when the cookie doesn't sign in.
    pub fn account_name(&self) -> Result<String> {
        if !self.signed_in() {
            return Err(YtError::NeedsSignIn);
        }
        let v = self.music("account/account_menu", json!({}), "")?;
        parse::account_name(&v).ok_or(YtError::SignedOut)
    }

    /// A visitor id: without one the player API answers "Sign in to confirm you're not a bot".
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

    /// The player response for a video as one of the stream clients. Sent without the cookie:
    /// these clients don't take one, and streams don't need it.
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
            ("X-Goog-Visitor-Id", visitor),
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
