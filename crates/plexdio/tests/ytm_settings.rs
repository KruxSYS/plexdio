//! YouTube Music setting and sign-in in the headless app, against mockplex (which serves both
//! the Plex mock and the InnerTube mock on one port):
//! - off (the default): not one request to YouTube, no worker;
//! - on/off at runtime without a restart;
//! - a stored sign-in shows the account; an expired one shows the banner and "Expired";
//! - the paste sign-in stores the cookie in the secure store; sign-out deletes it;
//! - neither the cookie nor its SAPISIDHASH ever reaches the log.

use mockplex::{ytm as mock_ytm, MockConfig, MockServer};
use plexdio::config::Config;
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::ytm::{YtStatus, EXPIRED_TEXT};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::LayoutMode;
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::Route;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Everything logged by this test binary.
struct Capture;

static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl log::Log for Capture {
    /// Everything the app's own logger would write, at trace level.
    fn enabled(&self, m: &log::Metadata) -> bool {
        !plexdio::logging::is_noise(m)
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        if let Ok(mut l) = LOGGED.lock() {
            l.push(format!("{} {}: {}", r.level(), r.target(), r.args()));
        }
    }
    fn flush(&self) {}
}

/// The tests share PLEXDIO_HOME (process-wide); run them one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    static LOGGER: OnceLock<()> = OnceLock::new();
    LOGGER.get_or_init(|| {
        let _ = log::set_boxed_logger(Box::new(Capture));
        log::set_max_level(log::LevelFilter::Trace);
    });
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// No secret in anything logged so far.
fn assert_no_secrets() {
    let logged = LOGGED.lock().unwrap();
    assert!(!logged.is_empty(), "the capture works");
    for line in logged.iter() {
        for secret in [
            "mock-sapisid",
            "mock-sid",
            "mock-hsid",
            "LOGIN_INFO=mock",
            "SAPISIDHASH",
        ] {
            assert!(!line.contains(secret), "a secret reached the log: {line}");
        }
    }
}

struct Harness {
    ctx: egui::Context,
    app: PlexdioApp,
}

impl Harness {
    fn frame(&mut self) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1180.0, 760.0),
            )),
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.ui(ui));
        out.textures_delta.clear();
    }

    fn until(&mut self, what: &str, secs: u64, done: impl Fn(&PlexdioApp) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done(&self.app) {
            assert!(
                Instant::now() < end,
                "timed out waiting for {what} (status {:?})",
                self.app.ytm.status
            );
            self.frame();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn run_for(&mut self, secs: f64) {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            self.frame();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Signed in to the mock Plex with its Music library open; YouTube pointed at the same mock.
fn open(config: Config, tag: &str, mock: &MockServer) -> Harness {
    // Test scaffolding: a per-process folder for this test's PLEXDIO_HOME, deleted first.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let home = std::env::temp_dir().join(format!("plexdio-ytm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PLEXDIO_HOME", &home);
    let opts = LaunchOptions {
        plex_tv_url: Some(mock.url.clone()),
        no_browser: true,
        update_url: None,
        layout: LayoutMode::Desktop,
        ytm_url: Some(mock.url.clone()),
    };
    let ctx = egui::Context::default();
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let app = PlexdioApp::new(&ctx, config, opts, store);
    let mut h = Harness { ctx, app };
    h.frame();
    h.app.start_login();
    h.until("the server list", 20, |a| {
        a.screen == Screen::ServerSelect
            && a.servers.iter().any(|s| matches!(s.sections, Some(Ok(_))))
    });
    let (server, section) = h
        .app
        .servers
        .iter()
        .find_map(|s| match &s.sections {
            Some(Ok(secs)) => secs
                .iter()
                .find(|d| d.title.as_deref() == Some("Music"))
                .map(|d| (s.res.client_identifier.clone(), d.clone())),
            _ => None,
        })
        .expect("the mock's Music library");
    h.app.open_library(&server, section);
    h.until("the library", 20, |a| {
        a.screen == Screen::Main && a.library.as_ref().is_some_and(|l| !l.is_empty())
    });
    h
}

fn youtube_requests(mock: &MockServer) -> usize {
    mock.requests()
        .iter()
        .filter(|r| r.path.starts_with("/youtubei/") || r.path.starts_with("/ytm/"))
        .count()
}

fn mock() -> MockServer {
    MockServer::start(MockConfig {
        verbose: false,
        ..MockConfig::default()
    })
    .unwrap()
}

#[test]
fn off_by_default_means_no_youtube_at_all() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "off", &mock);
    assert!(!h.app.config.ytm_enabled);
    h.app.navigate(Route::Settings);
    h.run_for(1.5);
    h.app.navigate(Route::Home);
    h.run_for(0.5);
    assert!(h.app.ytm.service.is_none(), "no worker while off");
    assert!(h.app.ytm.pages.is_empty(), "no YouTube Music section on Home while off");
    assert_eq!(h.app.ytm.status, YtStatus::Off);
    assert_eq!(
        youtube_requests(&mock),
        0,
        "a request reached YouTube while the feature is off"
    );
    assert_no_secrets();
}

#[test]
fn turning_it_on_shows_the_account_and_off_stops_everything() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "toggle", &mock);
    let store = Arc::new(MemoryStore::default());
    store.set(mock_ytm::COOKIE).unwrap();
    h.app.ytm.store = store;
    h.app.navigate(Route::Settings);
    h.app.set_ytm_enabled(true);
    assert!(h.app.config.ytm_enabled);
    h.until("the account name", 15, |a| {
        a.ytm.status == YtStatus::SignedIn(mock_ytm::ACCOUNT_NAME.into())
    });
    assert!(youtube_requests(&mock) > 0);
    // The setting was saved.
    assert!(Config::load().ytm_enabled);

    h.app.set_ytm_enabled(false);
    assert!(h.app.ytm.service.is_none());
    assert_eq!(h.app.ytm.status, YtStatus::Off);
    let before = youtube_requests(&mock);
    h.run_for(1.0);
    assert_eq!(
        youtube_requests(&mock),
        before,
        "requests after turning it off"
    );
    assert!(!Config::load().ytm_enabled);
    assert_no_secrets();
}

#[test]
fn an_expired_sign_in_shows_the_banner_and_status() {
    let _g = serial();
    let mut cfg = MockConfig {
        verbose: false,
        ..MockConfig::default()
    };
    cfg.ytm.expired = true;
    let mock = MockServer::start(cfg).unwrap();
    let mut h = open(Config::default(), "expired", &mock);
    let store = Arc::new(MemoryStore::default());
    store.set(mock_ytm::COOKIE).unwrap();
    h.app.ytm.store = store;
    h.app.set_ytm_enabled(true);
    h.until("the expired status", 15, |a| {
        a.ytm.status == YtStatus::Expired
    });
    assert_eq!(
        h.app.banner.as_ref().map(|(t, e)| (t.as_str(), *e)),
        Some((EXPIRED_TEXT, true))
    );
    // "Sign in again" opens the paste dialog; a fresh cookie fixes it.
    h.app.ytm_open_sign_in(true);
    assert!(h.app.ytm.sign_in.is_some());
    mock.with_ytm(|y| y.expired = false);
    h.app.ytm_submit_cookie(mock_ytm::COOKIE);
    h.until("signed in again", 15, |a| {
        matches!(a.ytm.status, YtStatus::SignedIn(_))
    });
    assert!(h.app.banner.is_none(), "the expired banner went away");
    assert!(h.app.ytm.sign_in.is_none(), "the dialog closed");
    assert_no_secrets();
}

#[test]
fn paste_sign_in_stores_the_cookie_and_sign_out_deletes_it() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "paste", &mock);
    // The real store of this platform (a 0600 file under PLEXDIO_HOME here).
    h.app.ytm.store = Arc::from(plexdio::secure_store::default_store(
        plexdio::ui::app::ytm::STORE_NAME,
    ));
    let _ = h.app.ytm.store.delete();
    h.app.set_ytm_enabled(true);
    assert_eq!(h.app.ytm.status, YtStatus::SignedOut);
    h.app.ytm_open_sign_in(true);
    h.frame();

    // Not a signed-in cookie: refused before asking YouTube.
    h.app.ytm_submit_cookie("VISITOR_INFO1_LIVE=abc; YSC=def");
    assert!(h
        .app
        .ytm
        .sign_in
        .as_ref()
        .unwrap()
        .error
        .as_deref()
        .unwrap()
        .contains("SAPISID"));
    // A stale cookie: YouTube answers signed out, the dialog says so.
    mock.with_ytm(|y| y.expired = true);
    h.app.ytm_submit_cookie(mock_ytm::COOKIE);
    h.until("the refusal", 15, |a| {
        a.ytm
            .sign_in
            .as_ref()
            .is_some_and(|d| !d.busy && d.error.is_some())
    });
    assert!(
        h.app.ytm.store.get().is_none(),
        "a refused cookie is not stored"
    );
    mock.with_ytm(|y| y.expired = false);

    // "Copy as cURL" from the browser.
    let curl = format!("curl 'https://music.youtube.com/youtubei/v1/browse?prettyPrint=false' -X POST -H 'Cookie: {}' --data-raw '{{}}'", mock_ytm::COOKIE);
    h.app.ytm_submit_cookie(&curl);
    h.until("signed in", 15, |a| {
        a.ytm.status == YtStatus::SignedIn(mock_ytm::ACCOUNT_NAME.into())
    });
    // The pasted cookie is stored; the worker refreshes a new sign-in at once and saves the
    // rotated copy over it (0.4.2), so it may already carry a renewed __Secure-3PSIDTS. Every pasted
    // cookie must still be there. Compared without printing values (cookie values stay out of logs).
    let stored = h.app.ytm.store.get().unwrap_or_default();
    let pasted_kept = mock_ytm::COOKIE.split("; ").all(|kv| stored.split("; ").any(|s| s == kv));
    assert!(pasted_kept, "the stored cookie lost part of the pasted one");
    let file =
        plexdio::paths::config_dir().join(format!("{}.secret", plexdio::ui::app::ytm::STORE_NAME));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600,
            "only the user can read it"
        );
    }
    // Library calls now carry the sign-in.
    let lib = h
        .app
        .ytm
        .service
        .as_ref()
        .unwrap()
        .client
        .browse("FEmusic_liked_videos")
        .unwrap();
    assert!(lib.songs().count() > 0);

    h.app.ytm_sign_out();
    assert_eq!(h.app.ytm.status, YtStatus::SignedOut);
    assert!(h.app.ytm.store.get().is_none());
    assert!(!file.exists(), "sign-out deletes the stored cookie");
    // The next app start sees no sign-in either.
    h.app.set_ytm_enabled(false);
    h.app.set_ytm_enabled(true);
    assert_eq!(h.app.ytm.status, YtStatus::SignedOut);
    h.run_for(0.5);
    assert_no_secrets();
}

#[test]
fn stream_quality_persists_and_picks_the_itag() {
    use plexdio::ytm::stream::{self, YtQuality};
    let _g = serial();
    let mock = mock();
    assert_eq!(Config::default().ytm_quality, YtQuality::High, "High by default");
    // Chosen in Settings and saved...
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let home = std::env::temp_dir().join(format!("plexdio-ytm-qsave-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PLEXDIO_HOME", &home);
    Config { ytm_quality: YtQuality::Low, ..Config::default() }.save().unwrap();
    // ...then a restart: the saved setting is loaded and applied before anything streams.
    let loaded = Config::load();
    assert_eq!(loaded.ytm_quality, YtQuality::Low);
    let _ = std::fs::remove_dir_all(&home);
    let mut h = open(loaded, "quality", &mock);
    assert_eq!(stream::quality(), YtQuality::Low);
    // The app saves it again with its other settings.
    h.app.navigate(Route::Settings);
    h.run_for(0.3);
    h.app.set_ytm_enabled(true);
    assert_eq!(Config::load().ytm_quality, YtQuality::Low);
    let client = plexdio::ytm::client::YtClient::new(
        plexdio::ytm::client::Endpoints::single(&mock.url),
        None,
    );
    let r = stream::resolve(&client, "ytMockSong1").unwrap();
    assert!(r.url.contains("itag=139"), "{}", r.url);
    assert!(LOGGED
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.contains("ytMockSong1 resolved via") && l.contains("itag 139, quality Low")));
    stream::set_quality(YtQuality::High);
    assert!(stream::resolve(&client, "ytMockSong1").unwrap().url.contains("itag=140"));
    drop(h);
    assert_no_secrets();
}

#[test]
fn tabs_keep_their_place_and_a_second_click_goes_back_to_the_root() {
    use plexdio::ui::views::common::{LibTab, YtTab};
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "tabs", &mock);
    let (album, artist) = {
        let lib = h.app.library.as_ref().unwrap();
        (lib.albums[0].id, lib.artists[0].id)
    };
    // Home → an album.
    h.app.select_tab(Route::Home);
    h.app.navigate(Route::Album(album));
    h.run_for(0.2);
    // Library → Artists sub-tab → an artist.
    h.app.select_tab(Route::Library(LibTab::Albums));
    assert_eq!(h.app.route, Route::Library(LibTab::Albums));
    assert!(h.app.history.is_empty(), "a tab never selected starts at its root");
    h.app.navigate(Route::Library(LibTab::Artists));
    h.app.navigate(Route::Artist(artist));
    h.run_for(0.2);
    // Back to Home: the album is still open, with its back history.
    h.app.select_tab(Route::Home);
    assert_eq!(h.app.route, Route::Album(album));
    assert_eq!(h.app.history, vec![Route::Home]);
    assert_eq!(h.app.tab, 0, "the album stays in the Home tab");
    // And Library is where it was left.
    h.app.select_tab(Route::Library(LibTab::Albums));
    assert_eq!(h.app.route, Route::Artist(artist));
    // Clicking the active tab again: its root, on the sub-tab last shown.
    h.app.select_tab(Route::Library(LibTab::Albums));
    assert_eq!(h.app.route, Route::Library(LibTab::Artists));
    assert!(h.app.history.is_empty());
    h.app.select_tab(Route::Home);
    h.app.select_tab(Route::Home);
    assert_eq!(h.app.route, Route::Home);
    // A link to another tab's root switches tabs (Settings from the update banner).
    h.app.navigate(Route::Settings);
    assert_eq!(h.app.tab, 4);
    // The YouTube tab keeps its place too, and turning YouTube Music off forgets it.
    let store = Arc::new(MemoryStore::default());
    store.set(mock_ytm::COOKIE).unwrap();
    h.app.ytm.store = store;
    h.app.set_ytm_enabled(true);
    h.app.select_tab(Route::YouTube(YtTab::Home));
    h.app.navigate(Route::YouTube(YtTab::Albums));
    h.app.select_tab(Route::Home);
    h.app.select_tab(Route::YouTube(YtTab::Home));
    assert_eq!(h.app.route, Route::YouTube(YtTab::Albums));
    h.app.select_tab(Route::Settings);
    h.app.set_ytm_enabled(false);
    h.app.select_tab(Route::Home);
    assert_eq!(h.app.tab, 0);
    assert_no_secrets();
}
