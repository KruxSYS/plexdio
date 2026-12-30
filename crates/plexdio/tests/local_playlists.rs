//! Playlists on this device, mixing Plex tracks and YouTube Music songs, in the headless app
//! against mockplex: order and sources are kept, edits never reach Plex and work offline, the
//! file survives everything that replaces the library, songs that can't be shown stay in it, and
//! damaged or newer files are not overwritten.

use mockplex::{MockConfig, MockServer};
use plexdio::audio::engine::PlayState;
use plexdio::config::Config;
use plexdio::local_playlists::{is_local, Hidden};
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::LayoutMode;
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::{Route, UiAction, YtTab};
use plexdio::ui::views::youtube::{self as yview, PageState};
use plexdio::ytm::catalog::raw_id;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// "Evening Mix" in the mock: five Plex tracks.
const PL: i64 = 500;
/// Plex has this YouTube song too (as [`NEON_RAIN`]).
const MATCHED: &str = "ytMockSong8";
const NEON_RAIN: i64 = 10_002;

fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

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

    fn until(&mut self, what: &str, done: impl Fn(&PlexdioApp) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        while !done(&self.app) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn run_for(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The songs the playlist page shows.
    fn rows(&self, pl: i64) -> Vec<i64> {
        self.app.library.as_ref().unwrap().playlist(pl).expect("the playlist").items.clone()
    }

    fn hidden(&self, pl: i64) -> Hidden {
        self.app.library.as_ref().unwrap().local_view(pl).expect("a playlist on this device").hidden
    }

    fn create(&mut self, title: &str, ids: &[i64]) -> i64 {
        self.app.create_local_playlist(title.into(), ids, false, None).expect("created")
    }

    /// Open a library of a listed server.
    fn open_library(&mut self, server: &str, title: &str) {
        self.app.select_server(server);
        let id = server.to_string();
        self.until("the server's libraries", |a| a.servers.iter().any(|s| s.res.client_identifier == id && matches!(s.sections, Some(Ok(_)))));
        let section = self
            .app
            .servers
            .iter()
            .filter(|s| s.res.client_identifier == server)
            .find_map(|s| s.sections.as_ref()?.as_ref().ok()?.iter().find(|d| d.title.as_deref() == Some(title)).cloned())
            .expect("the library");
        self.app.open_library(server, section);
        self.until("the library", |a| a.screen == Screen::Main && a.library.is_some() && !a.sync.running);
    }

    fn load_youtube(&mut self) {
        self.app.navigate(Route::YouTube(YtTab::Home));
        self.until("YouTube Home", |a| matches!(a.ytm.pages.get(yview::HOME), Some(PageState::Ready(_))));
        self.app.navigate(Route::Playlists);
        self.frame();
    }
}

fn home(tag: &str) -> PathBuf {
    // Test scaffolding: a per-process folder for this test's PLEXDIO_HOME, deleted first.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    std::env::temp_dir().join(format!("plexdio-local-{tag}-{}", std::process::id()))
}

/// The app on `home`, signed in with the Music library open.
fn open(config: Config, home: &PathBuf, mock: &MockServer) -> Harness {
    std::env::set_var("PLEXDIO_HOME", home);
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
    sign_in(&mut h, mock);
    h
}

fn sign_in(h: &mut Harness, mock: &MockServer) {
    let server = mock.state.lock().unwrap().config.server_id.clone();
    h.frame();
    h.app.start_login();
    // A restart with a remembered server goes straight to its library.
    h.until("the server list or the library", |a| {
        (a.screen == Screen::ServerSelect && a.servers.iter().any(|s| s.res.client_identifier == server && matches!(s.sections, Some(Ok(_)))))
            || (a.screen == Screen::Main && a.library.is_some())
    });
    if h.app.screen != Screen::Main {
        h.open_library(&server, "Music");
    }
    h.until("the library", |a| !a.sync.running && a.library.as_ref().is_some_and(|l| !l.is_empty() && l.playlist(PL).is_some()));
}

fn config() -> Config {
    Config { autoplay: false, crossfade_secs: 0.0, ..Config::default() }
}

/// A fresh app with YouTube Music on and its songs loaded.
fn start(tag: &str, mock: &MockServer) -> Harness {
    let _ = std::fs::remove_dir_all(home(tag));
    let mut h = open(config(), &home(tag), mock);
    h.app.set_ytm_enabled(true);
    h.load_youtube();
    h
}

fn mock() -> MockServer {
    mock_server("mock-server-0001")
}

fn mock_server(id: &str) -> MockServer {
    MockServer::start(MockConfig { verbose: false, server_id: id.into(), ..MockConfig::default() }).unwrap()
}

/// Playlist edits that reached the server.
fn playlist_writes(mock: &MockServer) -> usize {
    mock.requests().iter().filter(|r| r.path.starts_with("/playlists") && r.method != "GET").count()
}

fn youtube_requests(mock: &MockServer) -> usize {
    mock.requests().iter().filter(|r| r.path.starts_with("/youtubei/") || r.path.starts_with("/ytm/")).count()
}

fn file() -> PathBuf {
    plexdio::paths::config_dir().join("local_playlists.json")
}

/// The songs of the file's playlist called `title`: rating keys and video ids, in order.
fn stored(title: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(file()).unwrap()).unwrap();
    let p = v["playlists"].as_array().unwrap().iter().find(|p| p["title"] == title).unwrap_or_else(|| panic!("no “{title}” in {v}"));
    p["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| match e["source"].as_str() {
            Some("plex") => e["key"].to_string(),
            Some("youtube") => e["video_id"].as_str().unwrap().to_string(),
            other => panic!("source {other:?}"),
        })
        .collect()
}

/// The first Plex tracks of the mock's "Evening Mix".
fn plex(h: &Harness) -> Vec<i64> {
    h.app.library.as_ref().unwrap().playlist(PL).unwrap().items.clone()
}

#[test]
fn both_sources_in_one_order_and_a_youtube_song_stays_one() {
    let _g = serial();
    let mock = mock();
    let mut h = start("order", &mock);
    let p = plex(&h);
    let (matched, y1) = (raw_id(MATCHED), raw_id("ytMockSong1"));
    let id = h.create("Mixed", &[p[0], matched, p[1]]);
    assert!(is_local(id));
    h.app.act(UiAction::AddToPlaylist(id, vec![y1, p[2]]));
    assert_eq!(h.rows(id), [p[0], matched, p[1], y1, p[2]]);
    assert_eq!(stored("Mixed"), [p[0].to_string(), MATCHED.into(), p[1].to_string(), "ytMockSong1".into(), p[2].to_string()]);
    assert!(!h.rows(id).contains(&NEON_RAIN), "not swapped for the Plex track");

    // The same songs again: asks first.
    h.app.act(UiAction::AddToPlaylist(id, vec![matched, p[3]]));
    h.run_for(50);
    assert_eq!(h.rows(id).len(), 5);
    // The Plex track of a YouTube song in the list is a different song.
    h.app.act(UiAction::AddToPlaylist(id, vec![NEON_RAIN]));
    assert_eq!(h.rows(id).last(), Some(&NEON_RAIN));

    // The page shows them all, with their total length.
    h.app.navigate(Route::Playlist(id));
    h.run_for(100);
    let lib = h.app.library.as_ref().unwrap();
    let total: u64 = h.rows(id).iter().map(|t| lib.track(*t).unwrap().duration_ms as u64).sum();
    let shown = lib.playlist(id).unwrap();
    assert_eq!((shown.leaf_count, shown.duration_ms), (6, total));
    assert_eq!(playlist_writes(&mock), 0);
}

#[test]
fn edits_apply_at_once_also_offline_and_never_reach_plex() {
    let _g = serial();
    let mock = mock();
    let mut h = start("edit", &mock);
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let id = h.create("Edit me", &[p[0], y1, p[1], y2]);
    let other = h.create("Edit me", &[]);
    assert_ne!(id, other, "two playlists may share a title");

    for offline in [false, true] {
        if offline {
            mock.set_server_down(true);
            assert!(h.app.enter_offline("test"));
            h.until("the cached library", |a| a.library.as_ref().is_some_and(|l| !l.is_empty()));
            assert!(h.app.pms.is_none());
        }
        assert_eq!(h.rows(id), [p[0], y1, p[1], y2], "offline: {offline}");
        // Across sources, both ways.
        h.app.act(UiAction::MovePlaylistItem(id, 3, 0));
        assert_eq!(h.rows(id), [y2, p[0], y1, p[1]]);
        h.app.act(UiAction::MovePlaylistItem(id, 1, 3));
        assert_eq!(h.rows(id), [y2, y1, p[1], p[0]]);
        assert_eq!(stored("Edit me").len(), 4);
        h.app.act(UiAction::RemoveFromPlaylist(id, vec![0, 2]));
        assert_eq!(h.rows(id), [y1, p[0]]);
        h.app.act(UiAction::AddToPlaylist(id, vec![p[1], y2]));
        h.app.act(UiAction::MovePlaylistItem(id, 1, 0));
        assert_eq!(h.rows(id), [p[0], y1, p[1], y2]);
        h.run_for(50);
    }
    // A new one while offline, too.
    let new = h.create("Made offline", &[p[4]]);
    assert_eq!(h.rows(new), [p[4]]);
    assert_eq!(stored("Made offline"), [p[4].to_string()]);
    assert_eq!(playlist_writes(&mock), 0, "nothing was sent to Plex");
}

#[test]
fn plays_through_plex_youtube_and_plex() {
    let _g = serial();
    let mock = mock();
    let mut h = start("play", &mock);
    let p = plex(&h);
    let id = h.create("Play", &[p[0], raw_id("ytMockSong3"), p[1]]);
    let ids = h.rows(id);
    // What the page's Play button does.
    h.app.act(UiAction::Play(ids.clone(), 0));
    h.until("the queue", |a| a.playback.queue.len() == 3);
    assert_eq!(h.app.playback.queue.iter().map(|q| q.info.id).collect::<Vec<_>>(), ids);
    let mut order: Vec<i64> = Vec::new();
    let end = Instant::now() + Duration::from_secs(60);
    while order.len() < 3 {
        assert!(Instant::now() < end, "only {order:?} played");
        h.frame();
        let playing = h.app.playback.state == PlayState::Playing;
        if let Some(t) = h.app.playback.track.as_ref().filter(|_| playing) {
            if order.last() != Some(&t.id) {
                order.push(t.id);
                // The songs are 8 s long: skip most of each.
                let near_end = t.duration_ms.saturating_sub(1500);
                h.app.engine.as_ref().unwrap().seek(near_end);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(order, ids);
}

#[test]
fn survives_resync_a_server_edit_clear_cache_sign_out_and_restart() {
    let _g = serial();
    let mock = mock();
    let mut h = start("survive", &mock);
    let p = plex(&h);
    let id = h.create("Keep me", &[p[0], raw_id("ytMockSong1"), p[1]]);
    let want = h.rows(id);

    h.app.start_sync(true);
    h.until("the re-sync", |a| !a.sync.running);
    h.run_for(200);
    assert_eq!(h.rows(id), want, "after a re-sync");

    // An edit of a server playlist replaces the server's playlists.
    h.app.act(UiAction::AddToPlaylist(PL, vec![h.app.library.as_ref().unwrap().tracks.iter().map(|t| t.id).find(|t| !p.contains(t)).unwrap()]));
    h.until("the server's answer", |a| a.library.as_ref().unwrap().playlist(PL).unwrap().item_ids.last().is_some_and(|i| i.is_some()));
    assert_eq!(playlist_writes(&mock), 1);
    assert_eq!(h.rows(id), want, "after a server playlist edit");

    h.app.clear_library_cache();
    h.until("the library again", |a| !a.sync.running && a.library.as_ref().is_some_and(|l| l.playlist(PL).is_some()));
    assert_eq!(h.rows(id), want, "after Clear cache");

    h.app.sign_out();
    h.frame();
    sign_in(&mut h, &mock);
    assert_eq!(h.rows(id), want, "after signing out and in");

    // A restart with the page's id: it is the same one.
    drop(h);
    let mut h = open(Config::load(), &home("survive"), &mock);
    h.run_for(100);
    assert_eq!(h.rows(id), want, "after a restart");
    assert_eq!(playlist_writes(&mock), 1);
}

#[test]
fn songs_of_another_server_or_library_are_hidden_not_lost() {
    let _g = serial();
    let (one, two) = (mock(), mock_server("mock-server-0002"));
    one.state.lock().unwrap().other_servers.push(("mock-server-0002".into(), two.url.clone()));
    let mut h = start("servers", &one);
    let p = plex(&h);
    let y = raw_id("ytMockSong1");
    let id = h.create("Both", &[p[0], y, p[1]]);

    // The second server has the same rating keys, but they are not the same songs.
    h.open_library("mock-server-0002", "Music");
    h.until("the second library", |a| a.library.as_ref().is_some_and(|l| l.playlist(PL).is_some()));
    assert_eq!(h.rows(id), [y]);
    assert_eq!(h.hidden(id), Hidden { other_server: 2, ..Default::default() });
    // A song from here goes to the end; the YouTube song and it can be swapped.
    h.app.act(UiAction::AddToPlaylist(id, vec![p[0]]));
    assert_eq!(h.rows(id), [y, p[0]], "the same key on another server is no duplicate");
    h.app.act(UiAction::MovePlaylistItem(id, 0, 1));
    h.app.navigate(Route::Playlist(id));
    h.run_for(100);

    // Another library of the first server.
    h.open_library("mock-server-0001", "Empty Music");
    assert_eq!(h.hidden(id), Hidden { other_server: 1, other_library: 2, ..Default::default() });
    h.open_library("mock-server-0001", "Music");
    h.until("the first library", |a| a.library.as_ref().is_some_and(|l| l.playlist(PL).is_some()));
    assert_eq!(h.rows(id), [p[0], p[1], y]);
    assert_eq!(h.hidden(id), Hidden { other_server: 1, ..Default::default() });
    assert_eq!(stored("Both"), [p[0].to_string(), p[0].to_string(), p[1].to_string(), "ytMockSong1".into()]);

    // A track deleted on the server.
    one.with_library(|l| l.tracks.retain(|t| t.id != p[1] as u64));
    h.app.start_sync(true);
    h.until("the sync", |a| !a.sync.running && a.library.as_ref().is_some_and(|l| l.track(p[1]).is_none()));
    assert_eq!(h.rows(id), [p[0], y]);
    assert_eq!(h.hidden(id), Hidden { other_server: 1, gone: 1, ..Default::default() });
    assert_eq!(stored("Both").len(), 4);
}

#[test]
fn youtube_off_hides_its_songs_without_a_request() {
    let _g = serial();
    let mock = mock();
    let mut h = start("off", &mock);
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let id = h.create("Off", &[p[0], y1, p[1], y2, p[2]]);
    h.app.navigate(Route::Playlist(id));
    h.run_for(200);
    let saved = std::fs::read(file()).unwrap();

    h.app.set_ytm_enabled(false);
    // Let a request that was under way finish.
    h.run_for(200);
    let before = youtube_requests(&mock);
    assert_eq!(h.app.route, Route::Playlist(id), "the page stays open");
    assert_eq!(h.rows(id), [p[0], p[1], p[2]]);
    assert_eq!(h.hidden(id), Hidden { youtube_off: 2, ..Default::default() });
    assert_eq!(std::fs::read(file()).unwrap(), saved, "the file is untouched");
    // The last song to the top: hidden songs keep their places.
    h.app.act(UiAction::MovePlaylistItem(id, 2, 0));
    assert_eq!(h.rows(id), [p[2], p[0], p[1]]);
    for r in [Route::Playlists, Route::Home, Route::Playlist(id)] {
        h.app.navigate(r);
        h.run_for(150);
    }
    // What plays skips them.
    h.app.act(UiAction::Play(h.rows(id), 0));
    h.until("the queue", |a| a.playback.queue.len() == 3);
    let k = |i: usize| p[i].to_string();
    assert_eq!(stored("Off"), [k(2), "ytMockSong1".into(), k(0), "ytMockSong2".into(), k(1)]);

    // Also from a start with YouTube Music off.
    drop(h);
    let mut h = open(Config::load(), &home("off"), &mock);
    h.app.navigate(Route::Playlist(id));
    h.run_for(200);
    assert_eq!(h.rows(id), [p[2], p[0], p[1]]);
    assert_eq!(youtube_requests(&mock), before, "nothing reached YouTube while off");

    h.app.set_ytm_enabled(true);
    assert_eq!(h.rows(id), [p[2], y1, p[0], y2, p[1]]);
    assert_eq!(h.hidden(id).total(), 0);
}

#[test]
fn a_damaged_file_is_kept_and_reported() {
    let _g = serial();
    let mock = mock();
    let _ = std::fs::remove_dir_all(home("bad"));
    std::fs::create_dir_all(home("bad").join("config")).unwrap();
    std::fs::write(home("bad").join("config/local_playlists.json"), "{ \"version\": 1, \"playl").unwrap();
    let mut h = open(config(), &home("bad"), &mock);
    let (text, error) = h.app.banner.clone().expect("a message");
    assert!(error && text.contains("local_playlists.json.bad"), "{text}");
    assert_eq!(std::fs::read_to_string(file().with_extension("json.bad")).unwrap(), "{ \"version\": 1, \"playl");
    h.create("New start", &[]);
    assert!(stored("New start").is_empty());
}

#[test]
fn a_newer_file_and_a_failed_save_lose_nothing() {
    let _g = serial();
    let mock = mock();
    let _ = std::fs::remove_dir_all(home("newer"));
    std::fs::create_dir_all(home("newer").join("config")).unwrap();
    let newer = r#"{"version": 7, "playlists": {"a": 1}}"#;
    std::fs::write(home("newer").join("config/local_playlists.json"), newer).unwrap();
    let mut h = open(config(), &home("newer"), &mock);
    assert!(h.app.banner.as_ref().is_some_and(|(t, _)| t.contains("newer version")), "{:?}", h.app.banner);
    assert_eq!(h.app.create_local_playlist("No".into(), &[], false, None), None);
    h.app.navigate(Route::Playlists);
    h.run_for(50);
    assert_eq!(std::fs::read_to_string(file()).unwrap(), newer);
    drop(h);

    let mut h = start("failed", &mock);
    let p = plex(&h);
    let id = h.create("Solid", &[p[0], p[1]]);
    let good = std::fs::read(file()).unwrap();
    // A folder where the temp file goes.
    let tmp = file().with_extension("json.tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    for edit in [UiAction::AddToPlaylist(id, vec![p[2]]), UiAction::RemoveFromPlaylist(id, vec![0]), UiAction::MovePlaylistItem(id, 0, 1)] {
        h.app.banner = None;
        h.app.act(edit);
        assert!(h.app.banner.as_ref().is_some_and(|(t, e)| *e && t.contains("Could not save")), "{:?}", h.app.banner);
        assert_eq!(h.rows(id), [p[0], p[1]], "the page shows what is saved");
        assert_eq!(std::fs::read(file()).unwrap(), good);
    }
    std::fs::remove_dir(&tmp).unwrap();
    h.app.act(UiAction::AddToPlaylist(id, vec![p[2]]));
    assert_eq!(stored("Solid").len(), 3);
}
