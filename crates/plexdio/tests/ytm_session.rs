//! The YouTube Music sign-in against mockplex's session model: `__Secure-3PSIDTS` values that
//! stop signing in after a TTL unless rotated, superseded values that are rejected after a grace
//! period ("the browser rotated it elsewhere"), a RotateCookies that answers through a redirect,
//! and a wall clock that jumps (sleep). Timings are shortened through `service::Options`.

use mockplex::{ytm, MockConfig, MockServer};
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ytm::client::{Endpoints, YtClient};
use plexdio::ytm::service::{Clock, Options, Request, Response, Service, SystemClock};
use plexdio::ytm::YtError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const LIKED: &str = "FEmusic_liked_videos";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn mock(ttl: Duration, grace: Option<Duration>) -> MockServer {
    let m = MockServer::start(MockConfig::default()).unwrap();
    m.with_ytm(|y| {
        y.psidts_ttl = Some(ttl);
        y.psidts_grace = grace;
    });
    m
}

fn opts(every: Duration) -> Options {
    Options {
        refresh_every: every,
        wake_check: ms(50),
        backoff_first: ms(100),
        recheck_pause: ms(20),
        save_every: Duration::ZERO,
        clock: Arc::new(SystemClock),
    }
}

fn store_with(cookie: &str) -> Arc<MemoryStore> {
    let s = Arc::new(MemoryStore::default());
    s.set(cookie).unwrap();
    s
}

fn service(m: &MockServer, store: Arc<MemoryStore>, o: Options) -> (Service, Receiver<Response>) {
    let (tx, rx) = channel();
    let s = Service::start_with(Endpoints::single(&m.url), store, None, o, move |r| {
        let _ = tx.send(r);
    });
    (s, rx)
}

/// Responses until one matches `done` (included).
fn until(rx: &Receiver<Response>, done: impl Fn(&Response) -> bool) -> Vec<Response> {
    let mut out = Vec::new();
    loop {
        let r = rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("no answer; so far {out:?}"));
        let d = done(&r);
        out.push(r);
        if d {
            return out;
        }
    }
}

fn account(s: &Service, rx: &Receiver<Response>) -> Vec<Response> {
    s.request(Request::Account);
    until(rx, |r| matches!(r, Response::Account(_)))
}

fn page(s: &Service, rx: &Receiver<Response>) -> Vec<Response> {
    s.request(Request::Page(LIKED.into()));
    until(rx, |r| matches!(r, Response::Page { .. }))
}

/// The `__Secure-3PSIDTS` generation a cookie carries (0: the pasted one).
fn generation(cookie: &str) -> usize {
    cookie
        .split(';')
        .find_map(|kv| kv.trim().strip_prefix("__Secure-3PSIDTS="))
        .map_or(0, |v| v.trim_start_matches(ytm::ROTATED_PREFIX).parse().unwrap())
}

fn calls(m: &MockServer) -> Vec<String> {
    m.with_ytm(|y| y.calls.clone())
}

fn no_expiry(out: &[Response]) {
    assert!(
        out.iter().all(|r| !r.signed_out() && !matches!(r, Response::Lost { .. })),
        "the sign-in was declared lost: {out:?}"
    );
}

#[test]
fn a_session_kept_alive_by_the_refresh_loop_survives_several_ttls() {
    let ttl = ms(500);
    let m = mock(ttl, None);
    let store = store_with(ytm::COOKIE);
    let (s, rx) = service(&m, store.clone(), opts(ms(150)));
    let mut out = account(&s, &rx);
    assert!(matches!(out.last(), Some(Response::Account(Ok(n))) if n == ytm::ACCOUNT_NAME), "{out:?}");
    // Six TTLs, mostly idle, with a signed-in page now and then.
    let start = Instant::now();
    while start.elapsed() < ttl * 6 {
        std::thread::sleep(ms(600));
        let got = page(&s, &rx);
        assert!(matches!(got.last(), Some(Response::Page { result: Ok(_), .. })), "{got:?}");
        out.extend(got);
    }
    s.shutdown();
    out.extend(rx.try_iter());
    no_expiry(&out);
    let calls = calls(&m);
    let rotations = calls.iter().filter(|c| c.as_str() == "rotate").count();
    assert!(rotations >= 12, "only {rotations} rotations in 6 TTLs: {calls:?}");
    assert!(!calls.iter().any(|c| c.ends_with("signed-out") || c.ends_with("rejected")), "{calls:?}");
    // The store holds the newest value.
    assert_eq!(generation(&store.get().unwrap()), m.with_ytm(|y| y.newest()));
}

#[test]
fn a_session_left_past_its_ttl_recovers_through_one_refresh_without_the_banner() {
    let m = mock(ms(400), None);
    // The interval is long: nothing refreshes on its own before the stale call.
    let (s, rx) = service(&m, store_with(ytm::COOKIE), opts(Duration::from_secs(60)));
    let mut out = account(&s, &rx);
    let mark = calls(&m).len();
    std::thread::sleep(ms(700));
    out.extend(page(&s, &rx));
    s.shutdown();
    out.extend(rx.try_iter());
    no_expiry(&out);
    assert!(matches!(out.iter().rev().find(|r| matches!(r, Response::Page { .. })), Some(Response::Page { result: Ok(_), .. })));
    let after = &calls(&m)[mark..];
    assert_eq!(after, ["browse signed-out", "rotate", "account signed-in", "browse signed-in"], "{after:?}");
}

#[test]
fn a_rotated_cookie_survives_an_app_restart() {
    let m = mock(ms(400), Some(ms(100)));
    let store = store_with(ytm::COOKIE);
    let (s, rx) = service(&m, store.clone(), opts(ms(120)));
    no_expiry(&account(&s, &rx));
    std::thread::sleep(ms(800));
    s.shutdown();
    let saved = store.get().unwrap();
    let newest = m.with_ytm(|y| y.newest());
    assert!(newest >= 3, "too few rotations ({newest})");
    assert_eq!(generation(&saved), newest, "the last rotation was not saved");
    std::thread::sleep(ms(500));

    // The cookie as it was pasted is long superseded: Google (the mock) rejects it.
    let (old, rx_old) = service(&m, store_with(ytm::COOKIE), opts(ms(120)));
    let out = account(&old, &rx_old);
    old.shutdown();
    assert!(out.contains(&Response::Lost { rotated_elsewhere: true }), "{out:?}");
    assert!(matches!(out.last(), Some(Response::Account(Err(YtError::SignedOut)))));

    // A new Service reading the saved cookie is still signed in.
    let (s2, rx2) = service(&m, store.clone(), opts(ms(120)));
    let mut out = account(&s2, &rx2);
    assert!(matches!(out.last(), Some(Response::Account(Ok(_)))), "{out:?}");
    out.extend(page(&s2, &rx2));
    s2.shutdown();
    no_expiry(&out);
}

/// The wall clock moved on its own (the computer slept); `Instant` didn't.
struct SleepyClock(AtomicU64);

impl Clock for SleepyClock {
    fn wall(&self) -> SystemTime {
        SystemTime::now() + Duration::from_secs(self.0.load(Ordering::SeqCst))
    }
    fn mono(&self) -> Instant {
        Instant::now()
    }
}

#[test]
fn a_wall_clock_gap_triggers_a_refresh() {
    let m = mock(Duration::from_secs(60), None);
    // Idle: the worker notices the jump on its next look at the clock.
    let clock = Arc::new(SleepyClock(AtomicU64::new(0)));
    let o = Options { clock: clock.clone(), ..opts(Duration::from_secs(60)) };
    let (s, rx) = service(&m, store_with(ytm::COOKIE), o);
    no_expiry(&account(&s, &rx));
    let mark = calls(&m).len();
    std::thread::sleep(ms(300));
    assert_eq!(calls(&m).len(), mark, "refreshed without a reason");
    clock.0.store(5 * 60, Ordering::SeqCst);
    let start = Instant::now();
    while !calls(&m)[mark..].iter().any(|c| c == "rotate") {
        assert!(start.elapsed() < Duration::from_secs(5), "no refresh after the wall clock jumped");
        std::thread::sleep(ms(20));
    }
    s.shutdown();

    // Busy: the first signed-in call after the jump is preceded by a refresh.
    let clock = Arc::new(SleepyClock(AtomicU64::new(0)));
    let o = Options { clock: clock.clone(), wake_check: Duration::from_secs(30), ..opts(Duration::from_secs(60)) };
    let (s, rx) = service(&m, store_with(ytm::COOKIE), o);
    // (A fresh paste: the mock's newest value is not this one, but within grace = TTL.)
    no_expiry(&account(&s, &rx));
    let mark = calls(&m).len();
    clock.0.store(3 * 3600, Ordering::SeqCst);
    let out = page(&s, &rx);
    s.shutdown();
    no_expiry(&out);
    assert_eq!(&calls(&m)[mark..], ["rotate", "account signed-in", "browse signed-in"]);
}

#[test]
fn rotation_through_a_redirect_keeps_every_hops_cookies() {
    let m = mock(Duration::from_secs(60), None);
    m.with_ytm(|y| y.rotate_redirect = true);
    let c = YtClient::new(Endpoints::single(&m.url), Some(ytm::COOKIE.into()));
    let r = c.rotate();
    assert!(r.ok(), "{r:?}");
    assert_eq!(r.hops, 2);
    assert_eq!(r.rotated, ["__Secure-3PSIDTS", "SIDCC"]);
    assert_eq!(r.hfcr, Some(600));
    assert_eq!(generation(&c.cookie().unwrap()), 1);
    assert_eq!(calls(&m), ["rotate", "rotate-hop2"]);
    assert!(!r.describe().contains("__Secure-"), "{}", r.describe());
}

#[test]
fn a_session_rotated_elsewhere_ends_only_after_two_rounds_with_the_hint() {
    let m = mock(Duration::from_secs(60), Some(Duration::ZERO));
    let (s, rx) = service(&m, store_with(ytm::COOKIE), opts(Duration::from_secs(60)));
    no_expiry(&account(&s, &rx));
    let mark = calls(&m).len();
    m.ytm_rotate_elsewhere();
    std::thread::sleep(ms(20));
    let out = page(&s, &rx);
    s.shutdown();
    assert!(out.contains(&Response::Lost { rotated_elsewhere: true }), "{out:?}");
    assert!(out.last().unwrap().signed_out());
    assert_eq!(
        &calls(&m)[mark..],
        ["browse signed-out", "rotate rejected", "account signed-out", "rotate rejected", "account signed-out"]
    );
}

#[test]
fn failed_rotations_never_sign_out_while_the_session_works() {
    // RotateCookies is unreachable; the session itself keeps working (no TTL).
    let m = MockServer::start(MockConfig::default()).unwrap();
    let mut e = Endpoints::single(&m.url);
    e.accounts = "http://127.0.0.1:9".into();
    let (tx, rx) = channel();
    let s = Service::start_with(e, store_with(ytm::COOKIE), None, opts(ms(400)), move |r| {
        let _ = tx.send(r);
    });
    let mut out = account(&s, &rx);
    assert!(matches!(out.last(), Some(Response::Account(Ok(_)))), "{out:?}");
    std::thread::sleep(ms(1200));
    out.extend(page(&s, &rx));
    s.shutdown();
    out.extend(rx.try_iter());
    no_expiry(&out);
    // Backoff (100, 200, 400, 400 ms…): a handful of account checks, not one per wake-up.
    let checks = calls(&m).iter().filter(|c| c.starts_with("account")).count();
    assert!(checks <= 8, "{checks} refresh rounds in 1.2 s");
}

#[test]
fn a_new_paste_beats_the_workers_rotated_cookie() {
    let m = mock(Duration::from_secs(60), None);
    let store = store_with(ytm::COOKIE);
    let (s, rx) = service(&m, store.clone(), opts(ms(150)));
    no_expiry(&account(&s, &rx));
    let (old_epoch, old) = s.client.snapshot();
    let pasted = format!("{}; PASTED=1", ytm::COOKIE);
    s.client.adopt(pasted, &*store).unwrap();
    // A save of the worker's older jar that was under way is dropped.
    assert_eq!(s.client.save_if_current(&*store, old_epoch, old.as_deref().unwrap()), Ok(false));
    assert!(store.get().unwrap().contains("PASTED=1"));
    // The new cookie is refreshed (and saved) from then on, never replaced by the old one.
    std::thread::sleep(ms(500));
    s.shutdown();
    let now = store.get().unwrap();
    assert!(now.contains("PASTED=1"), "the old jar overwrote the paste");
    assert!(generation(&now) >= 2, "the pasted cookie was not refreshed");
}
