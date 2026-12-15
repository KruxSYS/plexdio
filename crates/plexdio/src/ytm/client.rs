//! InnerTube calls over ureq.
//!
//! Metadata calls go to `music.youtube.com` as the YouTube Music web client (`WEB_REMIX`); stream
//! resolution goes to `www.youtube.com` as one of [`super::stream::CLIENTS`]. With `--ytm-url`
//! (tests and mockplex) both point at one base URL.
//!
//! The cookie jar: every answer to a request that *carried* the cookie may rotate it (`Set-Cookie`,
//! merged by [`auth::merge`] for youtube.com only). The session refresh ([`YtClient::rotate`]) follows
//! redirects by hand so no hop's `Set-Cookie` is lost (ureq drops the `Cookie` header and the
//! intermediate answers when it follows them itself).

use super::auth;
use super::parse;
use super::stream::ClientDef;
use super::{Page, Result, YtError};
use crate::secure_store::SecretStore;
use serde_json::{json, Value};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

/// The YouTube Music web client version sent with metadata calls (December 2026).
pub const WEB_REMIX_VERSION: &str = "1.20261201.01.00";
/// A current desktop browser; metadata calls look like the web app's own.
pub const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
/// Redirects the session refresh follows at most.
pub const MAX_HOPS: u32 = 5;

/// Where the calls go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// `https://music.youtube.com` (metadata).
    pub music: String,
    /// `https://www.youtube.com` (`player`).
    pub www: String,
    /// `https://accounts.youtube.com` (`RotateCookies`, the session refresh).
    pub accounts: String,
}

impl Endpoints {
    pub fn live() -> Self {
        Self {
            music: "https://music.youtube.com".into(),
            www: "https://www.youtube.com".into(),
            accounts: "https://accounts.youtube.com".into(),
        }
    }

    /// One base for everything (mockplex).
    pub fn single(base: &str) -> Self {
        let base = base.trim_end_matches('/').to_string();
        Self {
            music: base.clone(),
            www: base.clone(),
            accounts: base,
        }
    }
}

/// What one `RotateCookies` call did. Holds names only, never values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rotation {
    /// The final hop's status; `None` when YouTube could not be reached.
    pub status: Option<u16>,
    /// Requests made (1 without redirects).
    pub hops: u32,
    /// Cookie names that changed on the way.
    pub rotated: Vec<String>,
    /// Google's "rotate again in N seconds" (`identity.hfcr`), as answered.
    pub hfcr: Option<u64>,
    /// The network error, redacted.
    pub error: Option<String>,
    /// A redirect left youtube.com (no cookie was sent there).
    pub left_youtube: bool,
}

impl Rotation {
    pub fn ok(&self) -> bool {
        self.status.is_some_and(|s| (200..300).contains(&s))
    }

    /// Google refused the session (403): typically another browser session rotated it.
    pub fn rejected(&self) -> bool {
        self.status == Some(403)
    }

    /// One line for the log: `RotateCookies 200 (1 hop), rotated 3PSIDTS, SIDCC; hfcr 600 s`.
    pub fn describe(&self) -> String {
        let mut s = match (self.status, &self.error) {
            (Some(code), _) => {
                let what = match code {
                    200..=299 => "",
                    401 => " (no session in the cookie)",
                    403 => " (session rejected)",
                    _ => " (unexpected)",
                };
                format!("RotateCookies {code}{what}")
            }
            (None, Some(e)) => format!("RotateCookies unreachable ({e})"),
            (None, None) => "RotateCookies not sent".into(),
        };
        let hops = if self.hops == 1 { "1 hop".to_string() } else { format!("{} hops", self.hops) };
        s.push_str(&format!(" ({hops}{}), rotated {}", if self.left_youtube { ", left youtube.com" } else { "" }, auth::log_names(&self.rotated)));
        match self.hfcr {
            Some(h) if usable_hfcr(h).is_some() => s.push_str(&format!("; hfcr {h} s")),
            Some(h) => s.push_str(&format!("; hfcr {h} s ignored")),
            None => {}
        }
        s
    }
}

/// Google's rotation period when it is a sensible one (60 s to 10 min), else `None`.
pub fn usable_hfcr(secs: u64) -> Option<Duration> {
    (60..=600).contains(&secs).then(|| Duration::from_secs(secs))
}

/// `identity.hfcr` from a RotateCookies answer (`)]}'` + `[["identity.hfcr",600],…]`).
pub fn parse_hfcr(body: &str) -> Option<u64> {
    let rest = &body[body.find("\"identity.hfcr\"")? + "\"identity.hfcr\"".len()..];
    let digits: String = rest.trim_start_matches([',', ' ']).chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// A redirect target against the URL it came from (absolute, or a path on the same origin).
pub fn join_location(base: &str, location: &str) -> String {
    if location.starts_with("http://") || location.starts_with("https://") {
        return location.to_string();
    }
    let origin_end = base.find("://").map(|i| i + 3).and_then(|s| base[s..].find('/').map(|j| s + j)).unwrap_or(base.len());
    let origin = &base[..origin_end];
    if location.starts_with('/') {
        format!("{origin}{location}")
    } else {
        let dir = base.rfind('/').filter(|&i| i >= origin_end).map(|i| &base[..=i]).unwrap_or(origin);
        let sep = if dir.ends_with('/') { "" } else { "/" };
        format!("{dir}{sep}{location}")
    }
}

/// The host of a URL (lower case, without port).
fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    host.split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// The error for a non-2xx answer: 401 means signed out only when the cookie was sent.
pub fn status_error(status: u16, carried_cookie: bool) -> YtError {
    match status {
        401 if carried_cookie => YtError::SignedOut,
        s => YtError::Http(s),
    }
}

/// An answer, read whole.
struct Answer {
    status: u16,
    body: Vec<u8>,
    location: Option<String>,
    changed: Vec<String>,
}

pub struct YtClient {
    agent: ureq::Agent,
    pub endpoints: Endpoints,
    cookie: RwLock<Option<String>>,
    /// Visitor id for anonymous calls (the stream clients).
    visitor: Mutex<Option<String>>,
    /// Visitor id learned from a signed-in answer; the only one sent with the cookie.
    visitor_signed: Mutex<Option<String>>,
    /// Bumped whenever a `Set-Cookie` changed the cookie (the service then saves it).
    generation: AtomicU64,
    /// Bumped whenever the cookie is replaced from outside (a paste, a sign-out): a save of an
    /// older jar is dropped. Changed only under `save_lock`.
    epoch: AtomicU64,
    /// Held while the cookie is written to the secure store or replaced from outside.
    save_lock: Mutex<()>,
    /// Why the last signed-in call counted as signed out (for the log).
    signed_out_why: Mutex<Option<String>>,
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
            visitor_signed: Mutex::new(None),
            generation: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            save_lock: Mutex::new(()),
            signed_out_why: Mutex::new(None),
        }
    }

    /// How many times responses have changed the cookie so far.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// How many times the cookie was replaced from outside (paste, sign-out).
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// The cookie with the epoch it belongs to, read together.
    pub fn snapshot(&self) -> (u64, Option<String>) {
        let _g = self.save_lock.lock();
        (self.epoch(), self.cookie())
    }

    /// Why the last signed-in call counted as signed out.
    pub fn signed_out_why(&self) -> String {
        self.signed_out_why.lock().ok().and_then(|w| w.clone()).unwrap_or_else(|| "signed-out answer".into())
    }

    fn signed_out(&self, why: impl Into<String>) -> YtError {
        if let Ok(mut w) = self.signed_out_why.lock() {
            *w = Some(why.into());
        }
        YtError::SignedOut
    }

    /// Is this URL one of ours (youtube.com, or the mock's base)? Only those get the cookie.
    fn ours(&self, url: &str) -> bool {
        let e = &self.endpoints;
        if [&e.music, &e.www, &e.accounts].iter().any(|b| url.starts_with(b.as_str())) {
            return true;
        }
        let h = host_of(url);
        h == "youtube.com" || h.ends_with(".youtube.com")
    }

    /// Merge a response's `Set-Cookie` headers into the cookie (signed in only). The names that
    /// changed.
    fn absorb(&self, set_cookies: &[String], host_ok: bool) -> Vec<String> {
        if set_cookies.is_empty() {
            return Vec::new();
        }
        let refs: Vec<&str> = set_cookies.iter().map(String::as_str).collect();
        let Ok(mut c) = self.cookie.write() else { return Vec::new() };
        let Some(m) = c.as_deref().and_then(|cur| auth::merge(cur, &refs, host_ok)) else {
            return Vec::new();
        };
        *c = Some(m.cookie);
        self.generation.fetch_add(1, Ordering::Relaxed);
        log::debug!("youtube: session cookie rotated: {}", auth::log_names(&m.changed));
        m.changed
    }

    /// Refresh the session the way a browser tab does: `POST accounts.youtube.com/RotateCookies`
    /// (Google answers with fresh `__Secure-*PSIDTS` cookies). Redirects are followed by hand:
    /// every hop on youtube.com gets the current (already merged) cookie, and every hop's
    /// `Set-Cookie` is kept.
    pub fn rotate(&self) -> Rotation {
        let mut r = Rotation::default();
        if self.cookie().is_none() {
            return r;
        }
        let mut url = format!("{}/RotateCookies", self.endpoints.accounts);
        let mut post = true;
        while r.hops < MAX_HOPS {
            r.hops += 1;
            let carry = self.ours(&url);
            r.left_youtube |= !carry;
            let mut headers = vec![
                ("Origin", "https://www.youtube.com".to_string()),
                ("Referer", "https://www.youtube.com/".to_string()),
                ("User-Agent", BROWSER_UA.to_string()),
            ];
            if post {
                headers.push(("Content-Type", "application/json".to_string()));
            }
            if carry {
                if let Some(c) = self.cookie() {
                    headers.push(("Cookie", c));
                }
            }
            let body: &[u8] = br#"[000,"-0000000000000000000"]"#;
            match self.exchange(&url, post.then_some(body), &headers, false) {
                Err(e) => {
                    r.status = None;
                    r.error = Some(e.to_string());
                    break;
                }
                Ok(a) => {
                    r.status = Some(a.status);
                    for n in a.changed {
                        if !r.rotated.contains(&n) {
                            r.rotated.push(n);
                        }
                    }
                    match (a.status, a.location) {
                        (300..=399, Some(loc)) => {
                            // 301/302/303 turn into GET, like a browser; 307/308 keep the POST.
                            post &= matches!(a.status, 307 | 308);
                            url = join_location(&url, &loc);
                        }
                        _ => {
                            r.hfcr = parse_hfcr(&String::from_utf8_lossy(&a.body));
                            break;
                        }
                    }
                }
            }
        }
        r
    }

    /// Rotate the session, then check it still signs in. `Ok(name)` when it does.
    pub fn refresh(&self) -> Result<String> {
        let rot = self.rotate();
        log::debug!("youtube: {}", rot.describe());
        self.account_name()
    }

    /// Replace the cookie (a new sign-in, or `None` to sign out). Any save of the old jar that
    /// is still under way is dropped.
    pub fn set_cookie(&self, cookie: Option<String>) {
        let _g = self.save_lock.lock();
        self.replace(cookie);
    }

    fn replace(&self, cookie: Option<String>) {
        if let Ok(mut c) = self.cookie.write() {
            *c = cookie;
        }
        if let Ok(mut v) = self.visitor_signed.lock() {
            *v = None;
        }
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Take a new sign-in: store it and use it, as one step against the worker's own saves (so
    /// the worker can never write its older jar over it).
    pub fn adopt(&self, cookie: String, store: &dyn SecretStore) -> std::result::Result<(), String> {
        let _g = self.save_lock.lock();
        let r = store.set(&cookie);
        self.replace(Some(cookie));
        r
    }

    /// Sign out: forget the cookie and delete it from the store, as one step.
    pub fn sign_out(&self, store: &dyn SecretStore) -> std::result::Result<(), String> {
        let _g = self.save_lock.lock();
        self.replace(None);
        store.delete()
    }

    /// Save `cookie`, read at `epoch`, unless the cookie was replaced since. `Ok(false)` when the
    /// save was dropped as stale.
    pub fn save_if_current(&self, store: &dyn SecretStore, epoch: u64, cookie: &str) -> std::result::Result<bool, String> {
        let _g = self.save_lock.lock();
        if self.epoch() != epoch {
            return Ok(false);
        }
        store.set(cookie).map(|_| true)
    }

    pub fn cookie(&self) -> Option<String> {
        self.cookie.read().ok()?.clone()
    }

    pub fn signed_in(&self) -> bool {
        self.cookie().is_some()
    }

    /// One request without following redirects (`follow` = false) or with ureq's own handling.
    /// `Set-Cookie` is merged when the request carried the cookie.
    fn exchange(&self, url: &str, body: Option<&[u8]>, headers: &[(&str, String)], follow: bool) -> Result<Answer> {
        let carried = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie"));
        let map_err = |e: ureq::Error| match e {
            ureq::Error::Timeout(_) => YtError::Network("timed out".into()),
            other => YtError::Network(auth::redact(&other.to_string(), self.cookie().as_deref())),
        };
        let resp = match body {
            Some(b) => {
                let mut req = self.agent.post(url);
                if !follow {
                    req = req.config().max_redirects(0).build();
                }
                for (k, v) in headers {
                    req = req.header(*k, v.as_str());
                }
                req.send(b).map_err(map_err)?
            }
            None => {
                let mut req = self.agent.get(url);
                if !follow {
                    req = req.config().max_redirects(0).build();
                }
                for (k, v) in headers {
                    req = req.header(*k, v.as_str());
                }
                req.call().map_err(map_err)?
            }
        };
        let status = resp.status().as_u16();
        let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
        let set: Vec<String> = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_string))
            .collect();
        // Only an answer to the signed-in session may change it: anonymous calls (the stream
        // clients) get visitor cookies that don't belong in the jar.
        let changed = if carried { self.absorb(&set, self.ours(url)) } else { Vec::new() };
        let mut bytes = Vec::new();
        resp.into_body()
            .into_with_config()
            .limit(32 * 1024 * 1024)
            .reader()
            .read_to_end(&mut bytes)
            .map_err(|e| YtError::Network(e.to_string()))?;
        Ok(Answer { status, body: bytes, location, changed })
    }

    fn post(&self, url: &str, headers: &[(&str, String)], body: &Value) -> Result<Value> {
        let mut all = vec![
            ("Content-Type", "application/json".to_string()),
            ("Accept", "application/json".to_string()),
        ];
        all.extend(headers.iter().cloned());
        let carried = all.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie"));
        let a = self.exchange(url, Some(body.to_string().as_bytes()), &all, true)?;
        match a.status {
            200..=299 => serde_json::from_slice(&a.body).map_err(|e| YtError::Parse(e.to_string())),
            s => match status_error(s, carried) {
                YtError::SignedOut => Err(self.signed_out(format!("HTTP {s} with the cookie"))),
                e => Err(e),
            },
        }
    }

    fn remember_visitor(&self, v: &Value, signed: bool) {
        let slot = if signed { &self.visitor_signed } else { &self.visitor };
        if let (Some(vd), Ok(mut slot)) = (parse::visitor_data(v), slot.lock()) {
            if slot.is_none() {
                *slot = Some(vd);
            }
        }
    }

    /// A metadata call as the YouTube Music web app, signed in when there is a cookie.
    pub fn music(&self, endpoint: &str, body: Value, query: &str) -> Result<Value> {
        self.music_as(endpoint, body, query, true)
    }

    /// A metadata call; `signed` = false leaves the cookie out (an anonymous call).
    fn music_as(&self, endpoint: &str, mut body: Value, query: &str, signed: bool) -> Result<Value> {
        body["context"] = json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": WEB_REMIX_VERSION, "hl": "en" }, "user": {} });
        let mut headers = vec![
            ("Origin", auth::ORIGIN.to_string()),
            ("Referer", format!("{}/", auth::ORIGIN)),
            ("User-Agent", BROWSER_UA.to_string()),
            ("X-YouTube-Client-Name", "67".to_string()),
            ("X-YouTube-Client-Version", WEB_REMIX_VERSION.to_string()),
        ];
        let cookie = if signed { self.cookie() } else { None };
        // A signed-in call sends only a visitor id from a signed-in answer, never an anonymous one.
        let visitor = if cookie.is_some() { &self.visitor_signed } else { &self.visitor };
        if let Some(vd) = visitor.lock().ok().and_then(|v| v.clone()) {
            headers.push(("X-Goog-Visitor-Id", vd));
        }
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
        let logged_in = parse::logged_in(&v);
        if cookie.is_some() && logged_in == Some(false) {
            return Err(self.signed_out(format!("{endpoint}: logged_in=0")));
        }
        self.remember_visitor(&v, cookie.is_some());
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
        parse::account_name(&v).ok_or_else(|| self.signed_out("account_menu: no account name"))
    }

    /// A visitor id for the stream clients: without one the player API answers "Sign in to
    /// confirm you're not a bot". Fetched anonymously (the player calls carry no cookie).
    pub fn visitor(&self) -> Result<String> {
        if let Some(v) = self.visitor.lock().ok().and_then(|v| v.clone()) {
            return Ok(v);
        }
        let v = self.music_as("visitor_id", json!({}), "", false)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hfcr_is_read_from_googles_answer() {
        assert_eq!(parse_hfcr(")]}'\n\n[[\"identity.hfcr\",600],[\"di\",7]]"), Some(600));
        assert_eq!(parse_hfcr(")]}'[[\"identity.hfcr\",2147483647],[\"di\",10]]"), Some(2_147_483_647));
        assert_eq!(parse_hfcr("<html>"), None);
        assert_eq!(usable_hfcr(600), Some(Duration::from_secs(600)));
        assert_eq!(usable_hfcr(2_147_483_647), None);
        assert_eq!(usable_hfcr(5), None);
    }

    #[test]
    fn redirect_targets() {
        let b = "https://accounts.youtube.com/RotateCookies";
        assert_eq!(join_location(b, "/x?y=1"), "https://accounts.youtube.com/x?y=1");
        assert_eq!(join_location(b, "https://accounts.google.com/z"), "https://accounts.google.com/z");
        assert_eq!(join_location("http://127.0.0.1:9/a/b", "c"), "http://127.0.0.1:9/a/c");
        assert_eq!(join_location("http://127.0.0.1:9", "c"), "http://127.0.0.1:9/c");
        assert_eq!(host_of("https://Music.YouTube.com:443/x"), "music.youtube.com");
    }

    #[test]
    fn only_youtube_hosts_get_the_cookie() {
        let c = YtClient::new(Endpoints::live(), None);
        assert!(c.ours("https://accounts.youtube.com/RotateCookies"));
        assert!(c.ours("https://www.youtube.com/x"));
        assert!(!c.ours("https://accounts.google.com/RotateCookies"));
        assert!(!c.ours("https://youtube.com.evil.example/"));
    }

    #[test]
    fn a_401_is_signed_out_only_with_the_cookie() {
        assert_eq!(status_error(401, true), YtError::SignedOut);
        assert_eq!(status_error(401, false), YtError::Http(401));
        assert_eq!(status_error(503, true), YtError::Http(503));
    }

    #[test]
    fn rotation_lines_show_names_only() {
        let r = Rotation { status: Some(200), hops: 2, rotated: vec!["__Secure-3PSIDTS".into(), "SIDCC".into()], hfcr: Some(600), ..Default::default() };
        assert_eq!(r.describe(), "RotateCookies 200 (2 hops), rotated 3PSIDTS, SIDCC; hfcr 600 s");
        let r = Rotation { status: Some(403), hops: 1, hfcr: Some(2_147_483_647), ..Default::default() };
        assert_eq!(r.describe(), "RotateCookies 403 (session rejected) (1 hop), rotated nothing; hfcr 2147483647 s ignored");
        assert!(r.rejected() && !r.ok());
    }
}
