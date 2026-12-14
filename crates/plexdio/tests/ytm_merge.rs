//! YouTube Music songs in Plex playlists (M6), in the headless app against mockplex (Plex mock
//! and InnerTube mock on one port): a sure match goes to the server, anything else into the
//! local overlay; the overlay survives re-syncs and restarts; remove/move edit the overlay for
//! YouTube rows and the server for Plex rows (YouTube rows keep their place); the merged page
//! plays in order; off hides it all without touching the file; New playlist from YouTube songs.

use mockplex::{MockConfig, MockServer};
use plexdio::audio::engine::PlayState;
use plexdio::config::Config;
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::LayoutMode;
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::{Route, UiAction, YtTab};
use plexdio::ui::views::youtube::{self as yview, PageState};
use plexdio::ytm::catalog::raw_id;
use plexdio::ytm::overlay::{self, Row};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// "Evening Mix" in the mock: five Plex tracks.
const PL: i64 = 500;
/// Matches Plex "Aurora Lines – Neon Rain" (8 s) despite "(Remastered)".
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
            assert!(Instant::now() < end, "timed out waiting for {what}");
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

    /// The playlist page's rows and their track ids.
    fn rows(&self, pl: i64) -> (Vec<Row>, Vec<i64>) {
        let lib = self.app.library.as_ref().unwrap();
        let p = lib.playlist(pl).expect("the playlist");
        let entries = self.app.overlay_entries(pl);
        let rows = overlay::visible(lib, p, &entries);
        let ids = overlay::row_ids(p, &entries, &rows);
        (rows, ids)
    }

    /// The YouTube songs of the mock's Home, in the catalog.
    fn load_youtube(&mut self) {
        self.app.navigate(Route::YouTube(YtTab::Home));
        self.until("YouTube Home", 15, |a| {
            matches!(a.ytm.pages.get(yview::HOME), Some(PageState::Ready(_)))
        });
        self.app.navigate(Route::Playlist(PL));
        self.frame();
    }
}

fn home(tag: &str) -> PathBuf {
    // Test scaffolding: a per-process folder for this test's PLEXDIO_HOME, deleted first.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    std::env::temp_dir().join(format!("plexdio-ytmerge-{tag}-{}", std::process::id()))
}

/// The app with the mock's Music library open (`fresh`: a new PLEXDIO_HOME).
fn open(config: Config, home: &PathBuf, fresh: bool, mock: &MockServer) -> Harness {
    if fresh {
        let _ = std::fs::remove_dir_all(home);
    }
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
    h.frame();
    h.app.start_login();
    // A restart with a remembered server goes straight to its library.
    h.until("the server list or the library", 20, |a| {
        (a.screen == Screen::ServerSelect
            && a.servers.iter().any(|s| matches!(s.sections, Some(Ok(_)))))
            || (a.screen == Screen::Main && a.library.is_some())
    });
    if h.app.screen == Screen::Main {
        h.until("the library", 20, |a| {
            a.library
                .as_ref()
                .is_some_and(|l| !l.is_empty() && l.playlist(PL).is_some())
        });
        return h;
    }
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
        a.screen == Screen::Main
            && a.library
                .as_ref()
                .is_some_and(|l| !l.is_empty() && l.playlist(PL).is_some())
    });
    h
}

/// A fresh app with YouTube Music on (signed in with the mock cookie) and its songs loaded.
fn start(tag: &str, mock: &MockServer) -> Harness {
    let mut h = open(
        Config {
            autoplay: false,
            crossfade_secs: 0.0,
            ..Config::default()
        },
        &home(tag),
        true,
        mock,
    );
    let store = Arc::new(MemoryStore::default());
    store.set(mockplex::ytm::COOKIE).unwrap();
    h.app.ytm.store = store;
    h.app.set_ytm_enabled(true);
    h.until("the sign-in check", 15, |a| {
        matches!(a.ytm.status, plexdio::ui::app::ytm::YtStatus::SignedIn(_))
    });
    h.load_youtube();
    h
}

fn mock() -> MockServer {
    MockServer::start(MockConfig {
        verbose: false,
        ..MockConfig::default()
    })
    .unwrap()
}

fn server_items(mock: &MockServer, pl: u64) -> Vec<u64> {
    mock.state
        .lock()
        .unwrap()
        .library
        .playlists
        .iter()
        .find(|p| p.id == pl)
        .map(|p| p.items.clone())
        .unwrap_or_default()
}

/// Playlist edits that reached the server.
fn playlist_writes(mock: &MockServer) -> usize {
    mock.requests()
        .iter()
        .filter(|r| r.path.starts_with("/playlists") && r.method != "GET")
        .count()
}

fn youtube_requests(mock: &MockServer) -> usize {
    mock.requests()
        .iter()
        .filter(|r| r.path.starts_with("/youtubei/") || r.path.starts_with("/ytm/"))
        .count()
}

fn overlay_file() -> PathBuf {
    plexdio::paths::config_dir().join("playlist_overlay.json")
}

#[test]
fn a_matched_song_goes_to_the_server_not_the_overlay() {
    let _g = serial();
    let mock = mock();
    let mut h = start("matched", &mock);
    h.app
        .act(UiAction::AddToPlaylist(PL, vec![raw_id(MATCHED)]));
    let end = Instant::now() + Duration::from_secs(15);
    while !server_items(&mock, PL as u64).contains(&(NEON_RAIN as u64)) {
        assert!(
            Instant::now() < end,
            "the matched Plex track never reached the server"
        );
        h.run_for(0.1);
    }
    assert!(mock
        .requests()
        .iter()
        .any(|r| r.method == "PUT" && r.path == format!("/playlists/{PL}/items")));
    assert!(
        h.app.overlay_entries(PL).is_empty(),
        "no overlay entry for a matched song"
    );
    assert!(!std::fs::read_to_string(overlay_file())
        .unwrap_or_default()
        .contains(MATCHED));
}

#[test]
fn an_unmatched_song_stays_in_the_overlay_through_resync_and_restart() {
    let _g = serial();
    let mock = mock();
    let mut h = start("overlay", &mock);
    let yt = raw_id("ytMockSong1");
    h.app.act(UiAction::AddToPlaylist(PL, vec![yt]));
    let (rows, ids) = h.rows(PL);
    let at = ids
        .iter()
        .position(|i| *i == yt)
        .expect("shown on the page");
    assert_eq!(at, rows.len() - 1, "added at the end");
    assert!(matches!(rows[at], Row::Yt(_)));
    assert_eq!(playlist_writes(&mock), 0, "nothing sent to the server");
    // The Playlists page counts it with the Plex entries.
    assert_eq!(h.app.overlay_totals().get(&PL).copied(), Some((1, 8_000)));
    assert!(std::fs::read_to_string(overlay_file())
        .unwrap()
        .contains("ytMockSong1"));

    // A full re-sync of the library.
    h.app.clear_library_cache();
    h.until("the re-synced library", 20, |a| {
        a.library
            .as_ref()
            .is_some_and(|l| l.playlist(PL).is_some_and(|p| p.items.len() == 5))
    });
    h.run_for(0.5);
    assert_eq!(h.rows(PL).1, ids, "same rows after the re-sync");

    // Restart the app on the same profile.
    drop(h);
    let config = Config::load();
    assert!(config.ytm_enabled);
    let mut h = open(config, &home("overlay"), false, &mock);
    h.run_for(0.5);
    assert_eq!(h.rows(PL).1, ids, "same rows after a restart");

    // The anchor is removed on the server: the entry stays, after the Plex entry before it.
    let last = *server_items(&mock, PL as u64).last().unwrap();
    mock.with_library(|l| {
        let p = l.playlists.iter_mut().find(|p| p.id == PL as u64).unwrap();
        let i = p.items.iter().position(|t| *t == last).unwrap();
        p.items.remove(i);
        p.item_ids.remove(i);
    });
    h.app.start_sync(true);
    h.until("the shorter playlist", 20, |a| {
        a.library
            .as_ref()
            .is_some_and(|l| l.playlist(PL).is_some_and(|p| p.items.len() == 4))
    });
    let (rows, ids2) = h.rows(PL);
    assert_eq!(ids2.len(), 5, "four Plex rows and the YouTube one");
    assert_eq!(*ids2.last().unwrap(), yt);
    assert!(matches!(rows.last(), Some(Row::Yt(_))));
}

#[test]
fn youtube_rows_edit_the_overlay_and_plex_rows_the_server() {
    use Row::*;
    let _g = serial();
    let mock = mock();
    let mut h = start("edit", &mock);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    h.app.act(UiAction::AddToPlaylist(PL, vec![y1, y2]));
    let (rows, ids) = h.rows(PL);
    assert_eq!(ids.len(), 7);
    let plex: Vec<i64> = ids[..5].to_vec();

    // YouTube rows: overlay only.
    h.app.act(UiAction::MovePlaylistItem(PL, 6, 0)); // y2 to the top
    h.app.act(UiAction::MovePlaylistItem(PL, 6, 3)); // y1 between plex[1] and plex[2]
    h.run_for(0.3);
    let (_, ids) = h.rows(PL);
    assert_eq!(ids, [y2, plex[0], plex[1], y1, plex[2], plex[3], plex[4]]);
    h.app.act(UiAction::RemoveFromPlaylist(PL, vec![0])); // y2
    h.run_for(0.5);
    let (_, ids) = h.rows(PL);
    assert_eq!(ids, [plex[0], plex[1], y1, plex[2], plex[3], plex[4]]);
    assert_eq!(h.app.overlay_entries(PL).len(), 1);
    assert_eq!(
        playlist_writes(&mock),
        0,
        "YouTube rows never reach the server"
    );
    let _ = rows;

    // A Plex row moves on the server; the YouTube row stays where it was shown.
    h.app.act(UiAction::MovePlaylistItem(PL, 4, 0)); // plex[3] to the top
    let want: Vec<u64> = [plex[3], plex[0], plex[1], plex[2], plex[4]]
        .iter()
        .map(|i| *i as u64)
        .collect();
    let end = Instant::now() + Duration::from_secs(15);
    while server_items(&mock, PL as u64) != want {
        assert!(
            Instant::now() < end,
            "the move never reached the server: {:?}",
            server_items(&mock, PL as u64)
        );
        h.run_for(0.1);
    }
    h.until("the saved order", 10, |a| {
        a.library.as_ref().unwrap().playlist(PL).unwrap().items[0] == plex[3]
    });
    let (rows, ids) = h.rows(PL);
    assert_eq!(ids, [plex[3], plex[0], plex[1], y1, plex[2], plex[4]]);
    assert!(matches!(rows[3], Yt(_)));

    // A Plex row is removed on the server; the YouTube row still follows plex[1].
    let writes = playlist_writes(&mock);
    h.app.act(UiAction::RemoveFromPlaylist(PL, vec![1])); // plex[0]
    let end = Instant::now() + Duration::from_secs(15);
    while server_items(&mock, PL as u64).contains(&(plex[0] as u64)) {
        assert!(Instant::now() < end, "the removal never reached the server");
        h.run_for(0.1);
    }
    assert!(playlist_writes(&mock) > writes);
    h.until("the saved removal", 10, |a| {
        !a.library
            .as_ref()
            .unwrap()
            .playlist(PL)
            .unwrap()
            .items
            .contains(&plex[0])
    });
    let (_, ids) = h.rows(PL);
    assert_eq!(ids, [plex[3], plex[1], y1, plex[2], plex[4]]);
}

#[test]
fn the_merged_page_plays_in_the_order_shown() {
    let _g = serial();
    let mock = mock();
    let mut h = start("play", &mock);
    let yt = raw_id("ytMockSong3");
    h.app.act(UiAction::AddToPlaylist(PL, vec![yt]));
    h.app.act(UiAction::MovePlaylistItem(PL, 5, 1)); // [Plex, YT, Plex, …]
    let (_, ids) = h.rows(PL);
    assert_eq!(ids[1], yt);
    assert!(ids[0] > 0 && ids[2] > 0);
    // What the page's Play button does.
    h.app.act(UiAction::Play(ids.clone(), 0));
    h.until("the queue", 10, |a| a.playback.queue.len() == ids.len());
    let queued: Vec<i64> = h.app.playback.queue.iter().map(|q| q.info.id).collect();
    assert_eq!(queued, ids, "the queue is the page's order");
    // It plays through Plex → YouTube → Plex.
    let mut order: Vec<i64> = Vec::new();
    let end = Instant::now() + Duration::from_secs(60);
    while order.len() < 3 {
        assert!(Instant::now() < end, "only {order:?} played");
        h.frame();
        if let Some(t) = h
            .app
            .playback
            .track
            .as_ref()
            .filter(|_| h.app.playback.state == PlayState::Playing)
        {
            if order.last() != Some(&t.id) {
                order.push(t.id);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(order, ids[..3]);
}

#[test]
fn off_hides_the_overlay_and_youtube_playlists_and_keeps_the_file() {
    let _g = serial();
    let mock = mock();
    let mut h = start("off", &mock);
    h.app
        .act(UiAction::AddToPlaylist(PL, vec![raw_id("ytMockSong4")]));
    h.app.navigate(Route::Playlists);
    h.until("the YouTube playlists and Liked songs", 15, |a| {
        let l = a.ytm_library_playlists();
        l.contains(&raw_id("VLPLmockCoastalDrive")) && l.contains(&raw_id("VLLM"))
    });
    let file = std::fs::read(overlay_file()).unwrap();

    h.app.set_ytm_enabled(false);
    let before = youtube_requests(&mock);
    assert!(h.app.overlay_entries(PL).is_empty());
    assert!(h.app.ytm_library_playlists().is_empty());
    h.run_for(0.5);
    h.app.navigate(Route::Playlist(PL));
    h.run_for(0.5);
    let (rows, _) = h.rows(PL);
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|r| matches!(r, Row::Plex(_))));
    assert_eq!(
        std::fs::read(overlay_file()).unwrap(),
        file,
        "the file is untouched"
    );
    assert_eq!(
        youtube_requests(&mock),
        before,
        "nothing reached YouTube while off"
    );

    // On again: the entry is back.
    h.app.set_ytm_enabled(true);
    h.run_for(0.3);
    assert_eq!(h.rows(PL).0.len(), 6);
}

#[test]
fn a_new_playlist_from_youtube_songs_gets_its_overlay() {
    let _g = serial();
    let mock = mock();
    let mut h = start("create", &mock);
    let unmatched = raw_id("ytMockSong5");
    h.app
        .create_playlist("Mixed bag".into(), vec![raw_id(MATCHED), unmatched], false);
    let end = Instant::now() + Duration::from_secs(15);
    let created = loop {
        if let Some(p) = mock
            .state
            .lock()
            .unwrap()
            .library
            .playlists
            .iter()
            .find(|p| p.title == "Mixed bag")
        {
            break p.clone();
        }
        assert!(Instant::now() < end, "the playlist was never created");
        h.run_for(0.1);
    };
    assert_eq!(
        created.items,
        [NEON_RAIN as u64],
        "the matched song went in as the Plex track"
    );
    let id = created.id as i64;
    h.until("the new playlist", 10, |a| {
        a.library.as_ref().unwrap().playlist(id).is_some()
    });
    let entries = h.app.overlay_entries(id);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].song.video_id, "ytMockSong5");
    assert_eq!(h.rows(id).1, [NEON_RAIN, unmatched]);
}
