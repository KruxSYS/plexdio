//! The YouTube Music worker: one thread that runs InnerTube calls for the UI, in order, and hands
//! the results back through a callback. It exists only while the feature is on; dropping the
//! [`Service`] ends the thread (its request channel closes).
//!
//! It also keeps the sign-in alive: it rotates the session cookies the way a browser tab does
//! (every [`REFRESH_EVERY`], or Google's own `hfcr` if shorter), before the first signed-in call,
//! and after the computer slept (checked against the wall clock, not only `Instant`). It saves
//! every rotated cookie to the secure store itself. The sign-in counts as lost only after two
//! refresh rounds both end signed out; the reason is logged, never a cookie value.

use super::auth;
use super::catalog::CatalogDb;
use super::client::{usable_hfcr, Endpoints, Rotation, YtClient};
use super::{Page, Result, YtError};
use crate::secure_store::SecretStore;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// How often the session is rotated while the app runs. Google tells its own pages 600 s
/// (`identity.hfcr`); a shorter `hfcr` is followed (see [`usable_hfcr`]).
pub const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);
/// Overrides [`REFRESH_EVERY`] in seconds (tests and soak runs; at least [`MIN_ENV_REFRESH`]).
pub const REFRESH_ENV: &str = "PLEXDIO_YTM_REFRESH_SECS";
pub const MIN_ENV_REFRESH: Duration = Duration::from_secs(5);
/// The worker looks at the wall clock at least this often (to notice a sleep).
pub const WAKE_CHECK: Duration = Duration::from_secs(60);
/// After a failed rotation the next try waits this long, doubling up to the refresh interval.
pub const BACKOFF_FIRST: Duration = Duration::from_secs(60);
/// Pause between the two refresh rounds that decide a sign-in is lost.
pub const RECHECK_PAUSE: Duration = Duration::from_secs(5);
/// Cookies rotated by ordinary answers (SIDCC) are saved at most this often; a refresh saves at once.
pub const SAVE_EVERY: Duration = Duration::from_secs(30);

/// The refresh interval: [`REFRESH_EVERY`], or [`REFRESH_ENV`] when set.
pub fn refresh_interval() -> Duration {
    std::env::var(REFRESH_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| Duration::from_secs_f64(s).max(MIN_ENV_REFRESH))
        .unwrap_or(REFRESH_EVERY)
}

/// A cookie on its way to the secure store; `Debug` never shows it.
#[derive(Clone, PartialEq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// What the UI asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Check the sign-in and get the account name.
    Account,
    /// A page by browse id (`FEmusic_home`, `MPREb_…`, `UC…`, `VL…`, library lists).
    Page(String),
    /// The next part of a long page.
    More {
        key: String,
        token: String,
    },
    Search(String),
    /// Empty the page/song cache ("Clear" in Settings → Storage). No response.
    ClearCache,
}

/// What comes back.
#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    Account(Result<String>),
    Page { key: String, result: Result<Page> },
    More { key: String, result: Result<Page> },
    Search { query: String, result: Result<Page> },
    /// The cookie changed (Google rotated it) and was saved; Android keeps its WebView in step.
    Cookie(Secret),
    /// The sign-in was found lost (sent just before the signed-out answer). `rotated_elsewhere`:
    /// Google refused the session itself (RotateCookies 403), which usually means the browser
    /// session it was copied from was used again.
    Lost { rotated_elsewhere: bool },
}

impl Response {
    /// The call came back signed out although a cookie was sent.
    pub fn signed_out(&self) -> bool {
        let err = match self {
            Response::Account(r) => r.as_ref().err(),
            Response::Page { result, .. }
            | Response::More { result, .. }
            | Response::Search { result, .. } => result.as_ref().err(),
            Response::Cookie(_) | Response::Lost { .. } => None,
        };
        err == Some(&super::YtError::SignedOut)
    }
}

/// Wall clock and monotonic clock; tests move the wall clock to fake a sleep.
pub trait Clock: Send + Sync {
    fn wall(&self) -> SystemTime;
    fn mono(&self) -> Instant;
}

/// The real clocks.
pub struct SystemClock;

impl Clock for SystemClock {
    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
    fn mono(&self) -> Instant {
        Instant::now()
    }
}

/// Why a refresh runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// First signed-in use since the app (or the feature) started.
    StartUp,
    /// A new cookie was pasted.
    NewCookie,
    /// The interval passed.
    Interval,
    /// The wall clock moved further than the monotonic one (sleep, hibernate).
    WallGap(Duration),
    /// The wall clock went backwards.
    ClockBack,
    /// Again after a failed rotation (backoff).
    Retry,
    /// A signed-in call came back signed out.
    SignedOutAnswer,
    /// The UI asked to check the sign-in.
    Check,
}

impl std::fmt::Display for Due {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Due::StartUp => f.write_str("start-up"),
            Due::NewCookie => f.write_str("new sign-in"),
            Due::Interval => f.write_str("interval"),
            Due::WallGap(d) => write!(f, "wall clock jumped {} (sleep?)", ago(*d)),
            Due::ClockBack => f.write_str("wall clock went back"),
            Due::Retry => f.write_str("retry after a failed rotation"),
            Due::SignedOutAnswer => f.write_str("a call answered signed out"),
            Due::Check => f.write_str("sign-in check"),
        }
    }
}

/// "3h12m", "10m02s", "45s".
pub fn ago(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// When the session needs rotating. Pure: the worker feeds it the clocks.
#[derive(Debug, Clone)]
pub struct RefreshClock {
    /// The configured interval.
    pub base: Duration,
    /// The interval in force (`base`, or Google's shorter `hfcr`).
    pub every: Duration,
    backoff_first: Duration,
    /// Last successful rotation.
    last_ok: Option<(SystemTime, Instant)>,
    /// Last attempt that failed, with the wait before the next one.
    failed: Option<(SystemTime, Instant, Duration)>,
    forced: Option<Due>,
}

impl RefreshClock {
    pub fn new(every: Duration, backoff_first: Duration) -> Self {
        Self { base: every, every, backoff_first, last_ok: None, failed: None, forced: Some(Due::StartUp) }
    }

    /// Refresh at the next chance, whatever the timers say.
    pub fn force(&mut self, why: Due) {
        self.forced = Some(why);
    }

    /// Time since the last successful rotation, by the wall clock.
    pub fn since_ok(&self, wall: SystemTime) -> Option<Duration> {
        self.last_ok.map(|(w, _)| wall.duration_since(w).unwrap_or_default())
    }

    /// Is a refresh due, and why.
    pub fn due(&self, wall: SystemTime, mono: Instant) -> Option<Due> {
        if let Some(f) = self.forced {
            return Some(f);
        }
        if let Some((w, m, wait)) = self.failed {
            let by_mono = mono.saturating_duration_since(m) >= wait;
            let by_wall = wall.duration_since(w).map(|g| g >= wait).unwrap_or(true);
            return (by_mono || by_wall).then_some(Due::Retry);
        }
        let (w, m) = self.last_ok?;
        let mono_gap = mono.saturating_duration_since(m);
        match wall.duration_since(w) {
            Err(_) => Some(Due::ClockBack),
            Ok(_) if mono_gap >= self.every => Some(Due::Interval),
            Ok(g) if g >= self.every => Some(Due::WallGap(g)),
            Ok(_) => None,
        }
    }

    /// How long the worker may wait for a request before it must look again.
    pub fn wait(&self, mono: Instant, wake_check: Duration) -> Duration {
        if self.forced.is_some() {
            return Duration::ZERO;
        }
        let until = match (self.failed, self.last_ok) {
            (Some((_, m, wait)), _) => wait.saturating_sub(mono.saturating_duration_since(m)),
            (None, Some((_, m))) => self.every.saturating_sub(mono.saturating_duration_since(m)),
            (None, None) => wake_check,
        };
        until.min(wake_check)
    }

    /// A rotation worked; `hfcr` from Google's answer may shorten the interval.
    pub fn ok(&mut self, wall: SystemTime, mono: Instant, hfcr: Option<u64>) {
        self.last_ok = Some((wall, mono));
        self.failed = None;
        self.forced = None;
        self.every = hfcr.and_then(usable_hfcr).map_or(self.base, |h| h.min(self.base));
    }

    /// A rotation failed: wait, doubling, up to the interval.
    pub fn failed(&mut self, wall: SystemTime, mono: Instant) {
        let wait = match self.failed {
            Some((_, _, w)) => (w * 2).min(self.every.max(self.backoff_first)),
            None => self.backoff_first.min(self.every.max(self.backoff_first)),
        };
        self.failed = Some((wall, mono, wait));
        self.forced = None;
    }

    /// The wait before the next try after a failure (for the log).
    pub fn backoff(&self) -> Option<Duration> {
        self.failed.map(|(_, _, w)| w)
    }
}

/// Timings of the worker (tests shorten them).
#[derive(Clone)]
pub struct Options {
    pub refresh_every: Duration,
    pub wake_check: Duration,
    pub backoff_first: Duration,
    pub recheck_pause: Duration,
    pub save_every: Duration,
    pub clock: Arc<dyn Clock>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            refresh_every: refresh_interval(),
            wake_check: WAKE_CHECK,
            backoff_first: BACKOFF_FIRST,
            recheck_pause: RECHECK_PAUSE,
            save_every: SAVE_EVERY,
            clock: Arc::new(SystemClock),
        }
    }
}

/// How a refresh ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Refreshed {
    /// Signed in (the account name).
    Ok(String),
    /// Two rounds both ended signed out: the sign-in is gone.
    Lost { rotated_elsewhere: bool },
    /// YouTube could not be reached or answered oddly; nothing is decided.
    Failed(YtError),
}

/// The worker's state.
struct Worker<'a> {
    client: &'a YtClient,
    store: &'a dyn SecretStore,
    opts: &'a Options,
    clock: RefreshClock,
    epoch: u64,
    saved: Option<String>,
    saved_at: Instant,
    deliver: &'a dyn Fn(Response),
}

impl Worker<'_> {
    /// One round: rotate, then check the account.
    fn round(&mut self) -> (Rotation, Result<String>) {
        let rot = self.client.rotate();
        let account = self.client.account_name();
        let (w, m) = (self.opts.clock.wall(), self.opts.clock.mono());
        if rot.ok() {
            self.clock.ok(w, m, rot.hfcr);
        } else {
            self.clock.failed(w, m);
        }
        (rot, account)
    }

    fn log_round(&self, why: Due, since: Option<Duration>, rot: &Rotation, account: &Result<String>) {
        let since = since.map_or("no rotation yet".to_string(), |d| format!("{} since the last rotation", ago(d)));
        let account = match account {
            Ok(_) => "account ok".to_string(),
            Err(YtError::SignedOut) => format!("account signed out ({})", self.client.signed_out_why()),
            Err(e) => format!("account check failed ({e})"),
        };
        let next = match self.clock.backoff() {
            Some(b) => format!("; next try in {}", ago(b)),
            None => format!("; next in {}", ago(self.clock.every)),
        };
        let size = self.client.cookie().map(|c| auth::size_note(&c)).unwrap_or_default();
        log::info!("youtube: refresh ({why}): {}; {since}; {account}{next}; cookie {size}", rot.describe());
    }

    /// Refresh now. A signed-out round is checked once more after a pause; only two signed-out
    /// rounds mean the sign-in is lost.
    fn refresh(&mut self, why: Due) -> Refreshed {
        let since = self.clock.since_ok(self.opts.clock.wall());
        let (rot1, acc1) = self.round();
        self.log_round(why, since, &rot1, &acc1);
        let out = match acc1 {
            Ok(name) => Refreshed::Ok(name),
            Err(YtError::SignedOut) => {
                let why1 = self.client.signed_out_why();
                std::thread::sleep(self.opts.recheck_pause);
                let (rot2, acc2) = self.round();
                self.log_round(Due::SignedOutAnswer, since, &rot2, &acc2);
                match acc2 {
                    Ok(name) => Refreshed::Ok(name),
                    Err(YtError::SignedOut) => {
                        let rotated_elsewhere = rot1.rejected() || rot2.rejected();
                        let last = since.map_or("never rotated by this app".to_string(), |d| format!("last successful rotation {} ago", ago(d)));
                        log::info!(
                            "youtube: signed out because two refresh rounds {} apart both ended signed out ({why1}; then {}); RotateCookies {}, then {}{}; {last}",
                            ago(self.opts.recheck_pause),
                            self.client.signed_out_why(),
                            rot1.status.map_or("unreachable".into(), |s| s.to_string()),
                            rot2.status.map_or("unreachable".into(), |s| s.to_string()),
                            if rotated_elsewhere { " (Google rejected the session: probably used again in the browser it was copied from)" } else { "" },
                        );
                        Refreshed::Lost { rotated_elsewhere }
                    }
                    Err(e) => Refreshed::Failed(e),
                }
            }
            Err(e) => Refreshed::Failed(e),
        };
        self.save(true);
        out
    }

    /// Save the cookie if it changed (`now`: regardless of [`Options::save_every`]). A save of a
    /// jar older than a paste or sign-out is dropped.
    fn save(&mut self, now: bool) {
        let (epoch, cookie) = self.client.snapshot();
        let Some(cookie) = cookie else { return };
        if self.saved.as_deref() == Some(cookie.as_str()) {
            return;
        }
        if !now && self.saved_at.elapsed() < self.opts.save_every {
            return;
        }
        match self.client.save_if_current(self.store, epoch, &cookie) {
            Ok(true) => {
                log::debug!("youtube: rotated sign-in saved ({})", auth::size_note(&cookie));
                self.saved = Some(cookie.clone());
                self.saved_at = Instant::now();
                (self.deliver)(Response::Cookie(Secret(cookie)));
            }
            Ok(false) => log::info!("youtube: an older cookie was not saved (a new sign-in replaced it)"),
            Err(e) => log::warn!("could not save the rotated YouTube sign-in: {e}"),
        }
    }

    /// A new cookie from outside (paste, sign-out) since the last look.
    fn notice_new_cookie(&mut self) {
        let e = self.client.epoch();
        if e != self.epoch {
            self.epoch = e;
            // The new cookie is already in the store (the UI saved it with `adopt`).
            self.saved = self.client.cookie();
            self.clock = RefreshClock::new(self.opts.refresh_every, self.opts.backoff_first);
            self.clock.force(Due::NewCookie);
        }
    }

    /// Refresh first when a refresh is due (before a signed-in call). The answer for the UI
    /// when the sign-in turned out lost.
    fn refresh_if_due(&mut self) -> Option<Refreshed> {
        self.notice_new_cookie();
        if !self.client.signed_in() {
            return None;
        }
        let why = self.clock.due(self.opts.clock.wall(), self.opts.clock.mono())?;
        Some(self.refresh(why))
    }
}

/// Run one request; `None` for those without an answer.
fn handle(client: &YtClient, db: Option<&CatalogDb>, req: Request) -> Option<Response> {
    Some(match req {
        Request::Account => Response::Account(client.account_name()),
        Request::Page(key) => {
            let result = client.browse(&key);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_page(&key, p);
            }
            Response::Page { key, result }
        }
        Request::More { key, token } => {
            let result = client.continuation(&token);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_songs(p.songs());
            }
            Response::More { key, result }
        }
        Request::Search(query) => {
            let result = client.search(&query, None);
            Response::Search { query, result }
        }
        Request::ClearCache => {
            if let Some(db) = db {
                db.clear();
                log::info!("youtube page cache cleared");
            }
            return None;
        }
    })
}

/// Replace a request's result with an error.
fn with_error(resp: Response, e: YtError) -> Response {
    match resp {
        Response::Account(_) => Response::Account(Err(e)),
        Response::Page { key, .. } => Response::Page { key, result: Err(e) },
        Response::More { key, .. } => Response::More { key, result: Err(e) },
        Response::Search { query, .. } => Response::Search { query, result: Err(e) },
        other => other,
    }
}

pub struct Service {
    pub client: Arc<YtClient>,
    tx: Option<Sender<Request>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Service {
    /// Start the worker with the cookie saved in `store` (rotations are saved back there). `db`
    /// caches fetched pages and songs (`None` in tests that don't care).
    pub fn start(
        endpoints: Endpoints,
        store: Arc<dyn SecretStore>,
        db: Option<std::path::PathBuf>,
        deliver: impl Fn(Response) + Send + 'static,
    ) -> Self {
        Self::start_with(endpoints, store, db, Options::default(), deliver)
    }

    /// [`Service::start`] with other timings or clocks (tests).
    pub fn start_with(
        endpoints: Endpoints,
        store: Arc<dyn SecretStore>,
        db: Option<std::path::PathBuf>,
        opts: Options,
        deliver: impl Fn(Response) + Send + 'static,
    ) -> Self {
        let cookie = store.get();
        let client = Arc::new(YtClient::new(endpoints, cookie.clone()));
        let (tx, rx) = channel::<Request>();
        let worker_client = client.clone();
        let spawned = std::thread::Builder::new()
            .name("ytm".into())
            .spawn(move || {
                let db = db.and_then(|p| {
                    CatalogDb::open(&p)
                        .map_err(|e| log::warn!("youtube cache db: {e}"))
                        .ok()
                });
                if let Some(c) = &cookie {
                    log::info!(
                        "youtube: sign-in loaded from the secure store ({}); refresh every {}",
                        auth::size_note(c),
                        ago(opts.refresh_every)
                    );
                }
                let mut w = Worker {
                    client: &worker_client,
                    store: &*store,
                    opts: &opts,
                    clock: RefreshClock::new(opts.refresh_every, opts.backoff_first),
                    epoch: worker_client.epoch(),
                    saved: cookie,
                    saved_at: Instant::now(),
                    deliver: &deliver,
                };
                loop {
                    w.notice_new_cookie();
                    let wait = if w.client.signed_in() {
                        w.clock.wait(opts.clock.mono(), opts.wake_check)
                    } else {
                        opts.wake_check
                    };
                    let req = match rx.recv_timeout(wait) {
                        Ok(r) => r,
                        Err(RecvTimeoutError::Timeout) => {
                            // Idle: keep the session fresh. Only news goes to the UI: a name
                            // (it may clear an old banner), or a sign-in that is really gone.
                            match w.refresh_if_due() {
                                Some(Refreshed::Ok(name)) => deliver(Response::Account(Ok(name))),
                                Some(Refreshed::Lost { rotated_elsewhere }) => {
                                    deliver(Response::Lost { rotated_elsewhere });
                                    deliver(Response::Account(Err(YtError::SignedOut)));
                                }
                                _ => {}
                            }
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                    if req == Request::Account {
                        // Checking the sign-in refreshes the session.
                        w.notice_new_cookie();
                        let resp = if !w.client.signed_in() {
                            Response::Account(Err(YtError::NeedsSignIn))
                        } else {
                            let why = w.clock.due(opts.clock.wall(), opts.clock.mono()).unwrap_or(Due::Check);
                            match w.refresh(why) {
                                Refreshed::Ok(name) => Response::Account(Ok(name)),
                                Refreshed::Lost { rotated_elsewhere } => {
                                    deliver(Response::Lost { rotated_elsewhere });
                                    Response::Account(Err(YtError::SignedOut))
                                }
                                Refreshed::Failed(e) => Response::Account(Err(e)),
                            }
                        };
                        deliver(resp);
                        continue;
                    }
                    let signed = req != Request::ClearCache && w.client.signed_in();
                    let lost_before = if signed {
                        match w.refresh_if_due() {
                            Some(Refreshed::Lost { rotated_elsewhere }) => {
                                deliver(Response::Lost { rotated_elsewhere });
                                true
                            }
                            _ => false,
                        }
                    } else {
                        false
                    };
                    let Some(resp) = handle(w.client, db.as_ref(), req.clone()) else {
                        continue;
                    };
                    let resp = if resp.signed_out() && !lost_before {
                        // One signed-out answer is not an expiry: refresh (two rounds if need
                        // be), then retry once.
                        log::info!("youtube: a call answered signed out ({}); refreshing", w.client.signed_out_why());
                        match w.refresh(Due::SignedOutAnswer) {
                            Refreshed::Ok(_) => handle(w.client, db.as_ref(), req).unwrap_or(resp),
                            Refreshed::Lost { rotated_elsewhere } => {
                                deliver(Response::Lost { rotated_elsewhere });
                                resp
                            }
                            Refreshed::Failed(e) => with_error(resp, e),
                        }
                    } else {
                        resp
                    };
                    w.save(false);
                    if let Some(e) = match &resp {
                        Response::Page { result: Err(e), .. }
                        | Response::More { result: Err(e), .. }
                        | Response::Search { result: Err(e), .. } => Some(e),
                        _ => None,
                    } {
                        log::info!("youtube: {e}");
                    }
                    deliver(resp);
                }
                w.save(true);
                if let Some(db) = db {
                    db.trim();
                }
                log::debug!("youtube worker stopped");
            });
        let thread = match spawned {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("cannot start the YouTube Music worker: {e}");
                None
            }
        };
        Self { client, tx: Some(tx), thread }
    }

    pub fn request(&self, r: Request) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(r);
        }
    }

    /// Stop the worker and wait for it (it saves the cookie on the way out).
    pub fn shutdown(mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// The resolver the audio cache uses for YouTube songs.
    pub fn resolver(&self) -> Arc<dyn crate::audio::source::StreamResolver> {
        Arc::new(super::stream::Resolver(self.client.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure_store::MemoryStore;
    use mockplex::{ytm, MockConfig, MockServer};
    use std::sync::mpsc::Receiver;

    fn fast() -> Options {
        Options { recheck_pause: Duration::from_millis(10), ..Options::default() }
    }

    fn start(url: &str) -> (Service, Receiver<Response>) {
        let (tx, rx) = channel();
        let store = Arc::new(MemoryStore::default());
        store.set(ytm::COOKIE).unwrap();
        let s = Service::start_with(Endpoints::single(url), store, None, fast(), move |r| {
            let _ = tx.send(r);
        });
        (s, rx)
    }

    /// Ask for Home; every response up to its answer, then the rest after the worker stops.
    fn home(s: Service, rx: &Receiver<Response>) -> Vec<Response> {
        s.request(Request::Page("FEmusic_home".into()));
        let mut out = Vec::new();
        loop {
            let r = rx.recv_timeout(Duration::from_secs(20)).expect("no answer");
            let done = matches!(r, Response::Page { .. });
            out.push(r);
            if done {
                break;
            }
        }
        s.shutdown();
        while let Ok(r) = rx.recv_timeout(Duration::from_millis(200)) {
            out.push(r);
        }
        out
    }

    fn page(out: &[Response]) -> &Response {
        out.iter().find(|r| matches!(r, Response::Page { .. })).expect("no page")
    }

    #[test]
    fn one_signed_out_answer_is_not_an_expiry() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        // The start-up refresh's account check is the one that answers signed out.
        mock.with_ytm(|f| f.signed_out_once = 1);
        let (s, rx) = start(&mock.url);
        let out = home(s, &rx);
        assert!(out.iter().all(|r| !r.signed_out() && !matches!(r, Response::Lost { .. })), "{out:?}");
        assert!(matches!(page(&out), Response::Page { result: Ok(_), .. }));
        // The rotated session reaches the store, and SAPISID stays.
        let saved = out.iter().find_map(|r| match r {
            Response::Cookie(c) => Some(c.0.clone()),
            _ => None,
        });
        let saved = saved.expect("rotated cookie not saved");
        assert!(saved.contains(&format!("__Secure-3PSIDTS={}", ytm::ROTATED_PREFIX)));
        assert!(saved.contains("SAPISID=mock-sapisid"));
        assert!(!format!("{out:?}").contains(ytm::ROTATED_PREFIX), "Debug shows the cookie");
    }

    #[test]
    fn outages_and_network_errors_are_not_an_expiry() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        mock.with_ytm(|f| f.server_error = true);
        let (s, rx) = start(&mock.url);
        let out = home(s, &rx);
        assert!(matches!(page(&out), Response::Page { result: Err(YtError::Http(503)), .. }), "{out:?}");
        assert!(out.iter().all(|r| !r.signed_out()));
        // Nothing listens on port 9 (discard): a network error.
        let (s, rx) = start("http://127.0.0.1:9");
        let out = home(s, &rx);
        assert!(matches!(page(&out), Response::Page { result: Err(YtError::Network(_)), .. }), "{out:?}");
        assert!(out.iter().all(|r| !r.signed_out()));
    }

    #[test]
    fn a_session_that_stays_signed_out_expires() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        mock.with_ytm(|f| f.expired = true);
        let (s, rx) = start(&mock.url);
        let out = home(s, &rx);
        assert!(page(&out).signed_out(), "{out:?}");
        assert!(out.contains(&Response::Lost { rotated_elsewhere: false }), "{out:?}");
    }

    fn t0() -> (SystemTime, Instant) {
        (SystemTime::now(), Instant::now())
    }

    #[test]
    fn refresh_is_due_at_start_then_by_interval_or_wall_gap() {
        let (w, m) = t0();
        let every = Duration::from_secs(600);
        let mut c = RefreshClock::new(every, Duration::from_secs(60));
        assert_eq!(c.due(w, m), Some(Due::StartUp));
        assert_eq!(c.wait(m, WAKE_CHECK), Duration::ZERO);
        c.ok(w, m, Some(600));
        assert_eq!(c.due(w, m), None);
        assert_eq!(c.wait(m, WAKE_CHECK), WAKE_CHECK);
        let later = Duration::from_secs(601);
        assert_eq!(c.due(w + later, m + later), Some(Due::Interval));
        // Asleep: Instant barely moved, the wall clock did.
        assert_eq!(c.due(w + Duration::from_secs(3 * 3600), m + Duration::from_secs(30)), Some(Due::WallGap(Duration::from_secs(3 * 3600))));
        assert_eq!(c.due(w - Duration::from_secs(5), m), Some(Due::ClockBack));
        c.force(Due::NewCookie);
        assert_eq!(c.due(w, m), Some(Due::NewCookie));
    }

    #[test]
    fn failed_rotations_back_off_up_to_the_interval() {
        let (w, m) = t0();
        let mut c = RefreshClock::new(Duration::from_secs(600), Duration::from_secs(60));
        c.failed(w, m);
        assert_eq!(c.backoff(), Some(Duration::from_secs(60)));
        assert_eq!(c.due(w + Duration::from_secs(30), m + Duration::from_secs(30)), None);
        assert_eq!(c.due(w + Duration::from_secs(61), m + Duration::from_secs(61)), Some(Due::Retry));
        for want in [120, 240, 480, 600, 600] {
            c.failed(w, m);
            assert_eq!(c.backoff(), Some(Duration::from_secs(want)));
        }
        c.ok(w, m, None);
        assert_eq!(c.backoff(), None);
    }

    #[test]
    fn hfcr_shortens_but_never_lengthens_the_interval() {
        let (w, m) = t0();
        let mut c = RefreshClock::new(Duration::from_secs(600), Duration::from_secs(60));
        c.ok(w, m, Some(300));
        assert_eq!(c.every, Duration::from_secs(300));
        c.ok(w, m, Some(3600));
        assert_eq!(c.every, Duration::from_secs(600));
        c.ok(w, m, Some(2_147_483_647));
        assert_eq!(c.every, Duration::from_secs(600));
        c.ok(w, m, Some(10));
        assert_eq!(c.every, Duration::from_secs(600));
    }

    #[test]
    fn durations_read_well_in_the_log() {
        assert_eq!(ago(Duration::from_secs(602)), "10m02s");
        assert_eq!(ago(Duration::from_secs(3 * 3600 + 12 * 60)), "3h12m");
        assert_eq!(ago(Duration::from_secs(45)), "45s");
    }
}
