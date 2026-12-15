//! The YouTube Music setting in the headless app, against mockplex (which serves both the Plex
//! mock and the InnerTube mock on one port):
//! - off (the default): not one request to YouTube, no worker;
//! - on/off at runtime without a restart; Home loads without an account;
//! - no request ever carries a cookie (there is no YouTube account any more);
//! - a cookie saved by 0.4.x is removed at start-up, and never reaches the log.

use mockplex::{ytm as mock_ytm, MockConfig, MockServer};
use plexdio::config::Config;
use plexdio::secure_store::{MemoryStore, SecretStore};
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
                "timed out waiting for {what}"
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
    open_with(config, tag, mock, || {})
}

/// [`open`], running `before` once PLEXDIO_HOME points at the fresh folder, before the app starts.
fn open_with(config: Config, tag: &str, mock: &MockServer, before: impl FnOnce()) -> Harness {
    // Test scaffolding: a per-process folder for this test's PLEXDIO_HOME, deleted first.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let home = std::env::temp_dir().join(format!("plexdio-ytm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PLEXDIO_HOME", &home);
    before();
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
    assert_eq!(
        youtube_requests(&mock),
        0,
        "a request reached YouTube while the feature is off"
    );
    assert_no_secrets();
}

#[test]
fn turning_it_on_loads_home_without_an_account_and_off_stops_everything() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "toggle", &mock);
    h.app.navigate(Route::Settings);
    h.app.set_ytm_enabled(true);
    assert!(h.app.config.ytm_enabled);
    h.app.navigate(Route::YouTube(plexdio::ui::views::common::YtTab::Home));
    h.until("YouTube Music's Home", 15, |a| {
        matches!(a.ytm.pages.get(plexdio::ui::views::youtube::HOME), Some(plexdio::ui::views::youtube::PageState::Ready(v)) if !v.sections.is_empty())
    });
    assert!(youtube_requests(&mock) > 0);
    // The setting was saved.
    assert!(Config::load().ytm_enabled);

    h.app.set_ytm_enabled(false);
    assert!(h.app.ytm.service.is_none());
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
fn no_request_carries_a_cookie() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "anon", &mock);
    h.app.set_ytm_enabled(true);
    h.app.navigate(Route::YouTube(plexdio::ui::views::common::YtTab::Home));
    h.until("YouTube Music's Home", 15, |a| {
        matches!(a.ytm.pages.get(plexdio::ui::views::youtube::HOME), Some(plexdio::ui::views::youtube::PageState::Ready(_)))
    });
    h.app.act(plexdio::ui::views::common::UiAction::YtSearch("neon".into()));
    h.until("the search", 15, |a| {
        matches!(a.ytm.pages.get("search:neon"), Some(plexdio::ui::views::youtube::PageState::Ready(_)))
    });
    let calls = mock.with_ytm(|y| y.calls.clone());
    assert!(calls.iter().any(|c| c == "search"), "{calls:?}");
    assert!(calls.iter().all(|c| !c.contains("signed")), "a call carried a cookie: {calls:?}");
    assert_no_secrets();
}

#[test]
fn a_sign_in_saved_by_an_earlier_version_is_removed() {
    let _g = serial();
    let mock = mock();
    let file = || plexdio::paths::config_dir().join(format!("{}.secret", plexdio::ui::app::ytm::STORE_NAME));
    let mut h = open_with(Config::default(), "old", &mock, || {
        // What 0.4.x left: the cookie in this platform's secure store (a 0600 file here).
        plexdio::secure_store::default_store(plexdio::ui::app::ytm::STORE_NAME)
            .set(mock_ytm::COOKIE)
            .unwrap();
        assert!(file().exists());
    });
    assert!(!file().exists(), "the old cookie is still stored");
    assert!(plexdio::secure_store::default_store(plexdio::ui::app::ytm::STORE_NAME).get().is_none());
    assert!(LOGGED.lock().unwrap().iter().any(|l| l.contains("removed the YouTube Music sign-in saved by an earlier version")));
    // Nothing to do on the next start.
    assert!(!plexdio::ui::app::ytm::forget_old_sign_in());
    h.run_for(0.2);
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
    let client = plexdio::ytm::client::YtClient::new(plexdio::ytm::client::Endpoints::single(&mock.url));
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
    h.app.set_ytm_enabled(true);
    h.app.select_tab(Route::YouTube(YtTab::Home));
    h.app.navigate(Route::Album(album));
    h.app.select_tab(Route::Home);
    h.app.select_tab(Route::YouTube(YtTab::Home));
    assert_eq!(h.app.route, Route::Album(album));
    h.app.select_tab(Route::Settings);
    h.app.set_ytm_enabled(false);
    h.app.select_tab(Route::Home);
    assert_eq!(h.app.tab, 0);
    assert_no_secrets();
}
