//! Silent play (Settings → Playback): with it on, playing a song sends the Plex server no
//! `/:/timeline` and no `/:/scrobble`, so nothing reaches its history, play counts or Now
//! Playing. With it off, the same song is reported. Headless app against the in-process mock.

use mockplex::{MockConfig, MockServer};
use plexdio::config::Config;
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::LayoutMode;
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::UiAction;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Harness {
    ctx: egui::Context,
    app: PlexdioApp,
}

impl Harness {
    fn frame(&mut self) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 760.0))),
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.ui(ui));
        out.textures_delta.clear();
    }

    /// Run frames until `done` holds, or fail after `secs`.
    fn until(&mut self, what: &str, secs: u64, done: impl Fn(&PlexdioApp) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done(&self.app) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Run frames for `secs` (the reporter sends from its own thread).
    fn run_for(&mut self, secs: f64) {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            self.frame();
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

/// Signed in with the mock's Music library open, `config` as the saved settings.
fn signed_in(config: Config, tag: &str) -> (Harness, MockServer) {
    let home = std::env::temp_dir().join(format!("plexdio-silent-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PLEXDIO_HOME", &home);
    let mock = MockServer::start(MockConfig { verbose: false, ..MockConfig::default() }).unwrap();
    let opts = LaunchOptions { plex_tv_url: Some(mock.url.clone()), no_browser: true, update_url: None, layout: LayoutMode::Desktop, ytm_url: None };
    let ctx = egui::Context::default();
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let app = PlexdioApp::new(&ctx, config, opts, store);
    let mut h = Harness { ctx, app };
    h.frame();
    h.app.start_login();
    h.until("the server list", 20, |a| a.screen == Screen::ServerSelect && a.servers.iter().any(|s| matches!(s.sections, Some(Ok(_)))));
    let (server, section) = h
        .app
        .servers
        .iter()
        .find_map(|s| match &s.sections {
            Some(Ok(secs)) => secs.iter().find(|d| d.title.as_deref() == Some("Music")).map(|d| (s.res.client_identifier.clone(), d.clone())),
            _ => None,
        })
        .expect("the mock's Music library");
    h.app.open_library(&server, section);
    h.until("the library", 20, |a| a.screen == Screen::Main && a.library.as_ref().is_some_and(|l| !l.is_empty()));
    (h, mock)
}

/// The shortest track in the mock library, so a play passes the 90 % scrobble mark quickly.
fn shortest_track(h: &Harness) -> (i64, u64) {
    let lib = h.app.library.as_ref().unwrap();
    lib.tracks.iter().filter(|t| t.duration_ms > 0).min_by_key(|t| t.duration_ms).map(|t| (t.id, u64::from(t.duration_ms))).expect("a track")
}

fn reports(mock: &MockServer) -> (usize, usize) {
    (mock.requests_to("/:/timeline").len(), mock.requests_to("/:/scrobble").len())
}

#[test]
fn silent_play_reports_nothing_and_normal_play_does() {
    // Silent: a whole play (past the scrobble mark) and a stop leave no trace on the server.
    let (mut h, mock) = signed_in(Config { silent_play: true, autoplay: false, ..Config::default() }, "on");
    let (id, duration_ms) = shortest_track(&h);
    assert!(duration_ms <= 15_000, "a short fixture track ({duration_ms} ms)");
    h.app.act(UiAction::Play(vec![id], 0));
    h.until("playback", 20, |a| a.playback.track.as_ref().is_some_and(|t| t.id == id));
    h.until("the scrobble mark", 30, |a| a.playback.track.is_none() || a.playback.position_ms * 10 >= duration_ms * 9 || a.playback.state == plexdio::audio::engine::PlayState::Idle);
    h.run_for(1.5);
    assert_eq!(reports(&mock), (0, 0), "silent play sent timeline/scrobble requests");
    drop(h);

    // Normal: the same song is reported as playing straight away.
    let (mut h, mock) = signed_in(Config { autoplay: false, ..Config::default() }, "off");
    h.app.act(UiAction::Play(vec![id], 0));
    h.until("playback", 20, |a| a.playback.track.as_ref().is_some_and(|t| t.id == id));
    let end = Instant::now() + Duration::from_secs(10);
    while reports(&mock).0 == 0 {
        assert!(Instant::now() < end, "no timeline reached the server");
        h.run_for(0.2);
    }
    let tl = mock.requests_to("/:/timeline");
    assert_eq!(tl[0].query.get("ratingKey").map(String::as_str), Some(id.to_string().as_str()), "{:?}", tl[0]);
}
