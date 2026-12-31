//! Playlists on this device, mixing Plex tracks and YouTube Music songs, in the headless app
//! against mockplex: order and sources are kept, edits never reach Plex and work offline, the
//! file survives everything that replaces the library, songs that can't be shown stay in it, and
//! damaged or newer files are not overwritten.

use mockplex::{MockConfig, MockServer};
use plexdio::audio::engine::PlayState;
use plexdio::cache::db::LibraryDb;
use plexdio::cache::offline::PinKind;
use plexdio::config::Config;
use plexdio::local_playlists::{is_local, Hidden};
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::{self, LayoutMode};
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::{LibTab, Route, UiAction, YtTab};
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
    size: egui::Vec2,
    /// Clicks and drags are a finger's: the pointer is gone as soon as it lifts, as egui-winit
    /// reports it.
    finger: bool,
    events: Vec<egui::Event>,
    /// Every text on screen in the last frame, and where.
    texts: Vec<(String, egui::Rect)>,
}

impl Harness {
    fn new(ctx: egui::Context, app: PlexdioApp) -> Self {
        Self { ctx, app, size: egui::vec2(1180.0, 760.0), finger: false, events: Vec::new(), texts: Vec::new() }
    }

    fn frame(&mut self) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.ui(ui));
        out.textures_delta.clear();
        fn collect(s: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => {
                    let r = t.visual_bounding_rect();
                    if clip.contains(r.center()) {
                        out.push((t.galley.text().to_string(), r));
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
                _ => {}
            }
        }
        self.texts.clear();
        for s in &out.shapes {
            collect(&s.shape, s.clip_rect, &mut self.texts);
        }
    }

    /// A few frames, for layouts, menus and dialogs to settle.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame();
            std::thread::sleep(Duration::from_millis(5));
        }
        // A character the fonts lack is drawn as an empty box.
        let font = egui::FontId::proportional(14.0);
        for (t, _) in &self.texts {
            let missing: String = t.chars().filter(|c| !self.ctx.fonts_mut(|f| f.has_glyph(&font, *c))).collect();
            assert!(missing.is_empty(), "no glyph for {missing:?} of “{t}”");
        }
    }

    fn sees(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t.contains(text))
    }

    /// Frames until `text` is on the screen (a page that loads over the network).
    fn until_seen(&mut self, text: &str) {
        let end = Instant::now() + Duration::from_secs(30);
        while !self.sees(text) {
            assert!(Instant::now() < end, "timed out waiting for “{text}”: {:?}", self.texts);
            self.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn count(&self, text: &str) -> usize {
        self.texts.iter().filter(|(t, _)| t == text).count()
    }

    /// Where `text` was drawn last (the topmost, when it is there more than once).
    fn at(&self, text: &str) -> egui::Pos2 {
        let hit = self.texts.iter().rev().find(|(t, _)| t == text);
        hit.unwrap_or_else(|| panic!("no “{text}” on screen: {:?}", self.texts.iter().map(|t| &t.0).collect::<Vec<_>>())).1.center()
    }

    fn button(&mut self, pos: egui::Pos2, button: egui::PointerButton, pressed: bool) {
        self.events.extend([egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() }]);
        if self.finger && !pressed {
            self.events.push(egui::Event::PointerGone);
        }
        self.frame();
    }

    fn click_at(&mut self, pos: egui::Pos2, button: egui::PointerButton) {
        self.events.push(egui::Event::PointerMoved(pos));
        self.frame();
        self.button(pos, button, true);
        self.button(pos, button, false);
        self.settle();
    }

    fn click(&mut self, text: &str) {
        self.click_at(self.at(text), egui::PointerButton::Primary);
    }

    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        self.button(from, egui::PointerButton::Primary, true);
        for i in 1..=8 {
            self.events.push(egui::Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
            self.frame();
        }
        self.button(to, egui::PointerButton::Primary, false);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.events.push(egui::Event::Text(text.into()));
        self.settle();
    }

    fn key(&mut self, key: egui::Key) {
        self.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
        self.settle();
    }

    /// Everything that can be clicked or dragged, and where.
    fn widgets(&self) -> Vec<egui::Rect> {
        self.ctx.viewport(|vp| {
            let w = &vp.prev_pass.widgets;
            w.layer_ids().flat_map(|l| w.get_layer(l)).filter(|r| r.sense.interactive()).map(|r| r.rect).collect()
        })
    }

    /// The "+" (Add to playlist) button of a playlist page: the last of the small ones after the
    /// big Play button (Shuffle, Add to queue, Add to playlist).
    fn click_page_plus(&mut self) {
        self.click_page_button(2);
    }

    /// The `n`th small button after a page's big Play button.
    fn click_page_button(&mut self, n: usize) {
        let rects = self.widgets();
        let play = rects.iter().find(|r| (r.width() - 46.0).abs() < 1.0 && (r.height() - 46.0).abs() < 1.0).expect("the Play button");
        let mut small: Vec<&egui::Rect> = rects.iter().filter(|r| (r.width() - 30.0).abs() < 1.0 && (r.center().y - play.center().y).abs() < 12.0 && r.left() > play.right()).collect();
        small.sort_by(|a, b| a.left().total_cmp(&b.left()));
        let button = small[n].center();
        self.click_at(button, egui::PointerButton::Primary);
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
    open_as(LayoutMode::Desktop, config, home, mock)
}

fn open_as(layout: LayoutMode, config: Config, home: &PathBuf, mock: &MockServer) -> Harness {
    std::env::set_var("PLEXDIO_HOME", home);
    let opts = LaunchOptions {
        plex_tv_url: Some(mock.url.clone()),
        no_browser: true,
        update_url: None,
        layout,
        ytm_url: Some(mock.url.clone()),
    };
    let ctx = egui::Context::default();
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let app = PlexdioApp::new(&ctx, config, opts, store);
    let mut h = Harness::new(ctx, app);
    if layout == LayoutMode::Touch {
        h.size = egui::vec2(412.0, 915.0);
        h.finger = true;
    }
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

/// Plex files asked for, whole or in part.
fn file_requests(mock: &MockServer) -> usize {
    mock.requests().iter().filter(|r| r.path.starts_with("/library/parts/")).count()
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

    // The queue is back after a restart, YouTube song included.
    h.app.on_exit();
    drop(h);
    let mut h = open(Config::load(), &home("play"), &mock);
    h.until("the saved queue", |a| !a.playback.queue.is_empty());
    assert_eq!(h.app.playback.queue.iter().map(|q| q.info.id).collect::<Vec<_>>(), ids);
}

#[test]
fn shuffle_play_next_and_add_to_queue_take_both_sources() {
    let _g = serial();
    let mock = mock();
    let mut h = start("queue", &mock);
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let id = h.create("Queue", &[p[0], y1, p[1], y2]);
    let queue = |h: &Harness| h.app.playback.queue.iter().map(|q| q.info.id).collect::<Vec<_>>();
    h.app.act(UiAction::Play(vec![p[2]], 0));
    h.until("the queue", |a| a.playback.queue.len() == 1);
    h.app.navigate(Route::Playlist(id));
    h.settle();

    // Add to queue: the whole playlist, in its order, behind what is there.
    h.click_page_button(1);
    h.until("the songs in the queue", |a| a.playback.queue.len() == 5);
    assert_eq!(queue(&h), [p[2], p[0], y1, p[1], y2]);

    // Play next, from a YouTube song's row.
    h.click_at(h.at("Undertow"), egui::PointerButton::Secondary);
    h.click("Play next");
    h.until("the song in the queue", |a| a.playback.queue.len() == 6);
    assert_eq!(queue(&h), [p[2], y2, p[0], y1, p[1], y2]);

    // Shuffle: a new queue of the same songs.
    h.click_page_button(0);
    h.until("the shuffled queue", |a| a.playback.queue.len() == 4);
    let (mut shuffled, mut songs) = (queue(&h), h.rows(id));
    shuffled.sort_unstable();
    songs.sort_unstable();
    assert_eq!(shuffled, songs);
    assert_eq!(h.rows(id), [p[0], y1, p[1], y2], "the playlist keeps its order");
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

/// Playlists on this device and YouTube Music don't come from the Plex library, so an empty one
/// doesn't take their pages away.
#[test]
fn an_empty_library_leaves_playlists_on_this_device_and_youtube() {
    let _g = serial();
    let mock = mock();
    let mut h = start("empty", &mock);
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let id = h.create("Road trip", &[p[0], y1, p[1]]);

    h.open_library("mock-server-0001", "Empty Music");
    assert!(h.app.library.as_ref().unwrap().is_empty());
    h.app.navigate(Route::Playlists);
    h.settle();
    assert!(h.count("Road trip") == 1 && h.count("On this device") == 1, "{:?}", h.texts);
    h.click("Road trip");
    assert_eq!(h.rows(id), [y1]);
    assert!(h.sees("Harbour Lights") && h.sees("2 songs are hidden: 2 are in another library on this server."), "{:?}", h.texts);

    // YouTube Music, and a playlist from it.
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.until("YouTube Home", |a| matches!(a.ytm.pages.get(yview::HOME), Some(PageState::Ready(_))));
    h.settle();
    assert!(h.sees("Quick picks") && !h.sees("This library is empty"), "{:?}", h.texts);
    h.click("Tidal Lights");
    h.until_seen("Undertow");
    h.create("Sea songs", &[y2]);

    // The Plex library's own pages still say why there is nothing.
    for route in [Route::Home, Route::Library(LibTab::Albums), Route::Playlist(PL)] {
        h.app.navigate(route);
        h.settle();
        assert!(h.sees("This library is empty"), "{:?}", h.texts);
    }
    h.open_library("mock-server-0001", "Music");
    assert_eq!(h.rows(id), [p[0], y1, p[1]]);
    assert_eq!(playlist_writes(&mock), 0);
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

/// The mock's YouTube playlist of three pages (four songs to a page), in order.
const LONG: &str = "VLPLmockLongWayRound";

fn long_songs() -> Vec<i64> {
    ["9", "1", "5", "8", "2", "6", "3", "7", "4"].iter().map(|n| raw_id(&format!("ytMockSong{n}"))).collect()
}

/// Open a YouTube playlist's page; its first page of songs is loaded then.
fn open_yt_playlist(h: &mut Harness, key: &str) -> i64 {
    let id = h.app.library.as_mut().unwrap().ext.id(key);
    h.app.navigate(Route::Playlist(id));
    h.until("the YouTube playlist", |a| matches!(a.ytm.pages.get(key), Some(PageState::Ready(_))));
    id
}

#[test]
fn a_whole_youtube_playlist_is_loaded_to_its_end_first() {
    let _g = serial();
    let mock = mock();
    let mut h = start("whole", &mock);
    let p = plex(&h);
    let id = h.create("All of it", &[p[0]]);
    let source = open_yt_playlist(&mut h, LONG);
    h.app.act(UiAction::AddYtPlaylist(Some(id), source));
    h.until("the whole playlist", |a| a.library.as_ref().unwrap().playlist(id).unwrap().items.len() > 1);
    let mut want = vec![p[0]];
    want.extend(long_songs());
    assert_eq!(h.rows(id), want, "all three pages, in order, none swapped for a Plex track");
    h.settle();
    assert!(h.sees("Added 9 songs to “All of it”.") && !h.sees("could be loaded"));

    // From the page's +, into a new playlist.
    h.click_page_plus();
    h.click("New playlist…");
    assert!(h.sees("With 9 tracks") && h.sees("Kept only on this device"));
    h.type_text("Copy");
    h.click("Create");
    assert_eq!(h.rows(local_id(&h, "Copy").unwrap()), long_songs());
    assert_eq!(playlist_writes(&mock), 0);

    // A playlist that fits on one page is not asked for more.
    let browses = |m: &MockServer| m.with_ytm(|y| y.calls.iter().filter(|c| *c == "browse").count());
    let before = browses(&mock);
    let short = open_yt_playlist(&mut h, "VLPLmockCoastalDrive");
    h.run_for(300);
    assert_eq!(browses(&mock), before + 1);
    h.app.act(UiAction::AddYtPlaylist(Some(id), short));
    h.settle();
    assert!(h.sees("These songs are already in the playlist."));
}

#[test]
fn songs_that_could_not_be_loaded_are_reported() {
    let _g = serial();
    let mock = mock();
    let mut h = start("partly", &mock);
    let id = h.create("Partly", &[]);
    mock.with_ytm(|y| y.fail_more_from = Some(4));
    let source = open_yt_playlist(&mut h, LONG);
    h.run_for(300);
    // Asked again for the add, and still failing.
    h.app.act(UiAction::AddYtPlaylist(Some(id), source));
    h.until("the songs there are", |a| !a.library.as_ref().unwrap().playlist(id).unwrap().items.is_empty());
    h.settle();
    assert_eq!(h.rows(id), long_songs()[..4]);
    assert!(h.sees("Added 4 songs to “Partly”. Only the first 4 songs of “The Long Way Round” could be loaded."));

    // One more page works now. The note is still there after the question about duplicates.
    mock.with_ytm(|y| y.fail_more_from = Some(8));
    h.app.act(UiAction::AddYtPlaylist(Some(id), source));
    h.until("the question", |a| a.library.as_ref().unwrap().playlist(source).unwrap().items.len() == 8);
    h.run_for(300);
    assert!(h.sees("4 of these 8 songs are already in the playlist."));
    h.click("Skip duplicates");
    assert_eq!(h.rows(id), long_songs()[..8]);
    assert!(h.sees("Added 4 songs to “Partly”. Only the first 8 songs of “The Long Way Round” could be loaded."));

    // YouTube Music is turned off while the rest is loading: nothing is added.
    h.app.act(UiAction::AddYtPlaylist(Some(id), source));
    h.app.set_ytm_enabled(false);
    h.run_for(300);
    assert!(!h.sees("Skip duplicates"));
    assert_eq!(stored("Partly").len(), 8);

    // It works again: the last song comes too.
    mock.with_ytm(|y| y.fail_more_from = None);
    h.app.set_ytm_enabled(true);
    let source = open_yt_playlist(&mut h, LONG);
    h.app.act(UiAction::AddYtPlaylist(Some(id), source));
    h.until("the end of the playlist", |a| a.library.as_ref().unwrap().playlist(source).unwrap().items.len() == 9);
    h.run_for(100);
    h.click("Skip duplicates");
    assert_eq!(h.rows(id), long_songs());
}

#[test]
fn a_whole_youtube_playlist_goes_to_plex_as_before() {
    let _g = serial();
    let mock = mock();
    let mut h = start("toplex", &mock);
    let source = open_yt_playlist(&mut h, LONG);
    h.app.act(UiAction::AddYtPlaylist(Some(PL), source));
    h.until("the matched track on the server", |a| a.library.as_ref().unwrap().playlist(PL).unwrap().items.contains(&NEON_RAIN));
    assert_eq!(h.app.overlay_entries(PL).len(), 8, "the others stay on this device");
}

#[test]
fn whole_plex_playlists_are_added_in_the_order_shown() {
    let _g = serial();
    let mock = mock();
    // The second playlist of the mock is a smart one here.
    let smart = 501;
    mock.with_library(|l| l.playlists.iter_mut().find(|p| p.id == smart as u64).unwrap().smart = true);
    let mut h = start("plexlists", &mock);
    let id = h.create("Merged", &[]);
    h.app.navigate(Route::Playlist(smart));
    h.settle();
    assert!(h.sees("Smart playlist · 2 tracks"));
    h.click_page_plus();
    h.click("Merged");
    let mut want = h.app.library.as_ref().unwrap().playlist(smart).unwrap().items.clone();
    assert_eq!(h.rows(id), want);

    // A Plex playlist with a YouTube song of this device in the middle.
    let p = plex(&h);
    let y = raw_id("ytMockSong3");
    h.app.act(UiAction::AddToPlaylist(PL, vec![y]));
    h.app.act(UiAction::MovePlaylistItem(PL, 5, 2));
    h.app.banner = None;
    h.app.navigate(Route::Playlist(PL));
    h.settle();
    h.click_page_plus();
    h.click("Merged");
    want.extend([p[0], p[1], y, p[2], p[3], p[4]]);
    assert_eq!(h.rows(id), want);
    assert_eq!(playlist_writes(&mock), 0);
}

#[test]
fn youtube_pages_load_again_after_a_library_switch() {
    let _g = serial();
    let mock = mock();
    let mut h = start("switch", &mock);
    let id = h.create("Waiting", &[]);
    let source = open_yt_playlist(&mut h, LONG);
    h.app.act(UiAction::AddYtPlaylist(Some(id), source));
    h.open_library("mock-server-0001", "Empty Music");
    h.open_library("mock-server-0001", "Music");
    h.until("the library", |a| a.library.as_ref().is_some_and(|l| l.playlist(PL).is_some()));
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.until_seen("Lighthouse Keeper");
    assert!(h.rows(id).is_empty(), "the add was dropped with the library it was asked in");
}

/// The playlist on this device called `title`.
fn local_id(h: &Harness, title: &str) -> Option<i64> {
    h.app.library.as_ref().unwrap().local.iter().find(|v| &*v.playlist.title == title).map(|v| v.playlist.id)
}

#[test]
fn new_playlist_asks_where_and_preselects_what_fits() {
    let _g = serial();
    let mock = mock();
    let mut h = start("dialog", &mock);
    let p = plex(&h);

    // The Playlists page: the server is preselected, as before.
    h.click("+  New playlist");
    assert!(h.sees("Saved on your Plex server"));
    h.click("On this device");
    assert!(h.sees("Kept only on this device"));
    h.type_text("From the page");
    h.click("Create");
    let id = local_id(&h, "From the page").expect("created on this device");
    assert_eq!(h.app.route, Route::Playlist(id), "opened");
    assert!(h.sees("This playlist is empty") && h.sees("Plex and YouTube Music songs can be mixed"));
    assert!(h.sees("On this device · 0 tracks"));

    // With a YouTube song: this device. Enter creates it.
    let y = raw_id("ytMockSong1");
    h.app.act(UiAction::NewPlaylist(vec![p[0], y]));
    h.settle();
    assert!(h.sees("With 2 tracks") && h.sees("Kept only on this device"));
    h.type_text("With YouTube");
    h.key(egui::Key::Enter);
    let id = local_id(&h, "With YouTube").expect("created on this device");
    assert_eq!(h.rows(id), [p[0], y]);
    assert_eq!(playlist_writes(&mock), 0);

    // Plex songs only: the server, and it goes there.
    h.app.act(UiAction::NewPlaylist(vec![p[0]]));
    h.settle();
    assert!(h.sees("Saved on your Plex server"));
    h.type_text("On Plex");
    h.click("Create");
    h.until("the server's playlist", |a| a.library.as_ref().unwrap().playlists.iter().any(|p| &*p.title == "On Plex"));
    assert_eq!(playlist_writes(&mock), 1);

    // Offline: the server is greyed out and says why.
    assert!(h.app.enter_offline("test"));
    h.until("the cached library", |a| a.library.as_ref().is_some_and(|l| !l.is_empty()));
    h.app.act(UiAction::NewPlaylist(vec![p[0]]));
    h.settle();
    assert!(h.sees("Kept only on this device") && h.sees("Your Plex server isn't connected."));
    h.click("Plex server");
    assert!(h.sees("Kept only on this device"), "the click did nothing");
    h.type_text("Offline");
    h.click("Create");
    assert!(local_id(&h, "Offline").is_some());
    assert_eq!(playlist_writes(&mock), 1);
}

#[test]
fn a_locked_file_leaves_the_server_as_the_only_place() {
    let _g = serial();
    let mock = mock();
    let _ = std::fs::remove_dir_all(home("locked"));
    std::fs::create_dir_all(home("locked").join("config")).unwrap();
    std::fs::write(home("locked").join("config/local_playlists.json"), r#"{"version": 2}"#).unwrap();
    let mut h = open(config(), &home("locked"), &mock);
    h.app.banner = None;
    h.app.navigate(Route::Playlists);
    h.settle();
    assert!(h.sees("saved by a newer version"), "the page says so for good");
    h.click("+  New playlist");
    h.click("On this device");
    assert!(h.sees("Saved on your Plex server"));
}

#[test]
fn add_to_playlist_menus_tell_the_two_apart() {
    let _g = serial();
    let mock = mock();
    let mut h = start("menu", &mock);
    let p = plex(&h);
    let id = h.create("Desk mix", &[raw_id("ytMockSong1")]);
    h.app.navigate(Route::Playlist(PL));
    h.settle();
    let title = |h: &Harness, id: i64| h.app.library.as_ref().unwrap().track(id).unwrap().title.to_string();

    // A row's right-click menu.
    let row = h.at(&title(&h, p[1]));
    h.click_at(row, egui::PointerButton::Secondary);
    h.click("Add to playlist");
    h.settle();
    assert!(h.count("On this device") == 1 && h.count("Plex server") == 1);
    assert!(h.at("On this device").y < h.at("Desk mix").y && h.at("Desk mix").y < h.at("Plex server").y);
    h.click("Desk mix");
    assert_eq!(h.rows(id), [raw_id("ytMockSong1"), p[1]]);

    // The page's +: the whole playlist, in its order. One song is in it already.
    h.click_page_plus();
    h.click("Desk mix");
    assert!(h.sees("1 of these 5 songs are already in the playlist."));
    h.click("Skip duplicates");
    assert_eq!(h.rows(id), [raw_id("ytMockSong1"), p[1], p[0], p[2], p[3], p[4]]);
    assert!(h.sees("Added 4 songs to “Desk mix”."));
    h.click_page_plus();
    h.click("Desk mix");
    h.click("Add anyway");
    assert_eq!(h.rows(id).len(), 11);
    assert_eq!(playlist_writes(&mock), 0);
}

#[test]
fn badges_rename_drag_and_delete() {
    let _g = serial();
    let mock = mock();
    let mut h = start("pages", &mock);
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let id = h.create("Zebra crossing", &[p[0], y1, p[1], y2]);
    let title = |h: &Harness, id: i64| h.app.library.as_ref().unwrap().track(id).unwrap().title.to_string();

    h.app.navigate(Route::Playlists);
    h.settle();
    assert_eq!((h.count("On this device"), h.count("Zebra crossing")), (1, 1));
    h.app.navigate(Route::Search);
    h.app.search.query = "zebra".into();
    h.settle();
    assert!(h.sees("Playlist · On this device"), "the top result");
    assert_eq!(h.count("On this device"), 1, "the card");
    h.key(egui::Key::ArrowDown);
    h.key(egui::Key::Enter);
    assert_eq!(h.app.route, Route::Playlist(id));
    h.settle();
    assert!(h.sees("On this device · 4 tracks"));
    assert_eq!(h.count("YouTube"), 2, "YouTube rows are labelled");

    // Drag the last row (YouTube) onto the first (Plex).
    let (from, to) = (h.at(&title(&h, y2)), h.at(&title(&h, p[0])));
    h.drag(from, to);
    assert_eq!(h.rows(id), [y2, p[0], y1, p[1]]);

    h.app.act(UiAction::RenamePlaylist(id));
    h.settle();
    h.events.push(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
    h.settle();
    h.type_text("Aardvark");
    h.click("Rename");
    assert_eq!(local_id(&h, "Aardvark"), Some(id), "the same playlist");
    assert_eq!(stored("Aardvark").len(), 4);

    // Hidden songs are explained; with nothing left to show the page still says so.
    h.app.set_ytm_enabled(false);
    h.settle();
    assert!(h.sees("2 songs are hidden: 2 need YouTube Music, which is off."));
    let only_yt = {
        h.app.act(UiAction::RemoveFromPlaylist(id, vec![0, 1]));
        h.settle();
        h.sees("They are still in the playlist")
    };
    assert!(only_yt);

    h.app.act(UiAction::DeletePlaylist(id));
    h.settle();
    assert!(h.sees("“Aardvark” will be deleted from this device."));
    h.click("Delete");
    assert_eq!(local_id(&h, "Aardvark"), None);
    assert_ne!(h.app.route, Route::Playlist(id));
    assert_eq!(playlist_writes(&mock), 0);
}

/// The mock server's downloads on disk, as track ids.
fn downloads() -> Vec<i64> {
    let dir = plexdio::cache::offline::offline_dir("mock-server-0001");
    let mut ids: Vec<i64> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str()?.split_once('.').filter(|(_, ext)| !ext.ends_with("part"))?.0.parse().ok()).collect())
        .unwrap_or_default();
    ids.sort_unstable();
    ids
}

#[test]
fn a_download_takes_the_plex_songs_and_follows_edits() {
    let _g = serial();
    let mock = mock();
    let mut h = start("download", &mock);
    let p = plex(&h);
    let sorted = |ids: &[i64]| {
        let mut v = ids.to_vec();
        v.sort_unstable();
        v
    };
    let id = h.create("Offline mix", &[p[0], raw_id("ytMockSong1"), p[1], raw_id(MATCHED)]);
    let pin = (PinKind::Playlist, id);
    h.app.act(UiAction::SetOffline(vec![pin], true));
    h.until("the downloads", |_| downloads() == sorted(&p[..2]));

    // More songs, a removed one, and one from another source: the folder follows.
    h.app.act(UiAction::AddToPlaylist(id, vec![raw_id("ytMockSong2"), p[2]]));
    h.until("the added song", |_| downloads() == sorted(&p[..3]));
    h.app.act(UiAction::RemoveFromPlaylist(id, vec![0]));
    h.until("the removal", |_| downloads() == sorted(&p[1..3]));
    // An edit of a playlist that is not downloaded changes nothing.
    let other = h.create("Streamed", &[p[3]]);
    h.app.act(UiAction::AddToPlaylist(other, vec![p[4]]));
    h.run_for(300);
    assert_eq!(downloads(), sorted(&p[1..3]));

    // A file that can't be used (a newer or a damaged one) must not cost the downloads.
    drop(h);
    let good = std::fs::read(file()).unwrap();
    for bad in ["{\"version\": 9}", "{ \"version\": 1, \"playl"] {
        std::fs::write(file(), bad).unwrap();
        let mut h = open(Config::load(), &home("download"), &mock);
        h.run_for(300);
        assert!(h.app.library.as_ref().unwrap().local.is_empty());
        assert_eq!(downloads(), sorted(&p[1..3]), "with {bad}");
    }
    std::fs::write(file(), good).unwrap();
    let mut h = open(Config::load(), &home("download"), &mock);
    assert_eq!(h.rows(id), [raw_id("ytMockSong1"), p[1], raw_id(MATCHED), raw_id("ytMockSong2"), p[2]]);
    h.run_for(300);
    assert_eq!(downloads(), sorted(&p[1..3]), "after a restart");

    // Only Plex files were fetched. (YouTube's Home may still have been loading its artwork.)
    let audio = |r: &mockplex::LoggedRequest| r.path.starts_with("/ytm/videoplayback") || r.path.starts_with("/youtubei/v1/player");
    assert!(!mock.requests().iter().any(audio), "YouTube songs are not downloaded");

    // Deleting the playlist deletes its downloads.
    h.app.act(UiAction::DeletePlaylist(id));
    h.settle();
    h.click("Delete");
    h.until("the downloads to go", |_| downloads().is_empty());
    let db = LibraryDb::open(&plexdio::cache::db::db_path("mock-server-0001", mockplex::MUSIC_SECTION)).unwrap();
    assert_eq!(db.pins().unwrap(), []);
}

/// A phone on its side is lower than a song's ⋮ sheet: the sheet starts with its first entries in
/// view and scrolls to the others, so a playlist can still be picked.
#[test]
fn a_song_sheet_higher_than_the_screen_scrolls() {
    let _g = serial();
    let mock = mock();
    let _ = std::fs::remove_dir_all(home("low"));
    let mut h = open_as(LayoutMode::Touch, config(), &home("low"), &mock);
    let id = h.create("Pocket mix", &[]);
    h.app.banner = None;
    // egui scrolls by drag once it has seen a finger.
    let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(0), phase, pos: egui::pos2(1.0, 1.0), force: None };
    h.events.extend([touch(egui::TouchPhase::Start), touch(egui::TouchPhase::End)]);

    let song = plex(&h)[0];
    let title = h.app.library.as_ref().unwrap().track(song).unwrap().title.to_string();
    h.app.navigate(Route::Search);
    h.app.search.query = title.clone();
    let mut picked = 0;
    for size in [egui::vec2(800.0, 360.0), egui::vec2(915.0, 412.0), egui::vec2(960.0, 540.0), egui::vec2(412.0, 915.0)] {
        h.size = size;
        h.settle();
        // The song's row is below the top result.
        while h.count(&title) < 2 || h.at(&title).y > size.y - 40.0 {
            let from = egui::pos2(size.x * 0.5, size.y * 0.7);
            h.drag(from, from - egui::vec2(0.0, 60.0));
        }
        h.run_for(300);
        let more = egui::pos2(size.x - 40.0, h.at(&title).y + 10.0);
        h.click_at(more, egui::PointerButton::Primary);
        assert!(h.count("Play") == 1 && h.count("Play next") == 1, "{size:?}: the sheet starts at its top: {:?}", h.texts);
        let small = layout::audit_targets(&h.ctx);
        assert!(small.is_empty(), "{size:?}: {small:?}");

        // Up to the last entry and back.
        let fits = h.sees("Track info…");
        assert_eq!(fits, size.y > 900.0, "{size:?}");
        if !fits {
            let from = h.at("Add to queue");
            h.drag(from, from - egui::vec2(0.0, 500.0));
            h.run_for(300);
            assert!(h.sees("Track info…") && h.sees("Rate"), "{size:?}: scrolled to the end: {:?}", h.texts);
            assert!(h.app.playback.track.is_none(), "a drag picks nothing");
            let from = h.at("Track info…");
            h.drag(from, from + egui::vec2(0.0, 500.0));
            h.run_for(300);
        }
        h.click("Add to playlist");
        assert_eq!(h.texts.iter().filter(|(t, _)| t.starts_with("Made later")).count(), picked, "{size:?}: every playlist is in the menu");
        h.click("Pocket mix");
        picked += 1;
        if picked > 1 {
            h.click("Add anyway");
        }
        assert_eq!(h.rows(id).len(), picked, "{size:?}");
        assert!(!h.sees("Add to queue"), "{size:?}: the sheet closed");
        h.create(&format!("Made later {picked}"), &[]);
        h.app.banner = None;
    }
    assert_eq!(h.rows(id), [song; 4]);
}

#[test]
fn a_mixed_playlist_by_touch() {
    let _g = serial();
    let mock = mock();
    let _ = std::fs::remove_dir_all(home("touch"));
    let mut h = open_as(LayoutMode::Touch, config(), &home("touch"), &mock);
    h.app.set_ytm_enabled(true);
    h.load_youtube();
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let title = |h: &Harness, id: i64| h.app.library.as_ref().unwrap().track(id).unwrap().title.to_string();
    let mut small = Vec::new();
    let mut audit = |h: &Harness, what: &str| small.extend(layout::audit_targets(&h.ctx).iter().map(|s| format!("{what} ({}x{}): {:?}", h.size.x, h.size.y, s.rect)));

    // Made from the Playlists page.
    h.app.navigate(Route::Playlists);
    h.settle();
    h.click("+  New playlist");
    audit(&h, "new playlist dialog");
    h.click("On this device");
    h.type_text("Pocket mix");
    h.click("Create");
    let id = local_id(&h, "Pocket mix").expect("created on this device");
    h.settle();
    assert!(h.sees("This playlist is empty") && h.sees("“Add to playlist” in a song's ••• menu"));
    audit(&h, "empty playlist");

    // A song's ⋮ sheet on another page: Add to playlist, then the playlist.
    h.app.act(UiAction::AddToPlaylist(id, vec![p[0], y1, p[1]]));
    h.app.navigate(Route::Playlist(PL));
    h.settle();
    let more = |h: &Harness, id: i64| egui::pos2(h.size.x - 40.0, h.at(&title(h, id)).y + 10.0);
    h.click_at(more(&h, p[2]), egui::PointerButton::Primary);
    audit(&h, "song sheet");
    h.click("Add to playlist");
    assert!(h.count("On this device") == 1 && h.count("Plex server") == 1);
    audit(&h, "add to playlist");
    h.click("Pocket mix");
    assert_eq!(h.rows(id), [p[0], y1, p[1], p[2]]);
    h.app.act(UiAction::AddToPlaylist(id, vec![p[0], y2]));
    h.settle();
    assert!(h.sees("1 of these 2 songs are already in the playlist."));
    audit(&h, "duplicates dialog");
    h.click("Skip duplicates");
    assert_eq!(h.rows(id), [p[0], y1, p[1], p[2], y2]);

    // Both ways round, normal and in Edit mode.
    h.app.banner = None;
    for size in [egui::vec2(915.0, 412.0), egui::vec2(412.0, 915.0)] {
        h.size = size;
        h.app.navigate(Route::Playlists);
        h.settle();
        assert!(h.count("On this device") == 1);
        audit(&h, "playlists");
        h.app.navigate(Route::Playlist(id));
        h.settle();
        assert!(h.sees("On this device · 5 tracks"));
        audit(&h, "playlist on this device");
        h.click("Edit");
        audit(&h, "edit mode");
        if size.y > size.x {
            break;
        }
        h.click("Done");
    }
    assert_eq!(h.count("YouTube"), 2, "YouTube rows are labelled");

    // Drag a YouTube song by its handle onto the Plex one above it, then remove that one.
    let (from, to) = (more(&h, y1), more(&h, p[0]));
    h.drag(from, to);
    assert_eq!(h.rows(id), [y1, p[0], p[1], p[2], y2]);
    let y = h.at(&title(&h, p[0])).y + 10.0;
    let cross = h.widgets().into_iter().filter(|r| r.contains(egui::pos2(r.center().x, y)) && (r.width() - 48.0).abs() < 1.0).min_by(|a, b| a.left().total_cmp(&b.left())).expect("the remove button");
    h.click_at(cross.center(), egui::PointerButton::Primary);
    assert_eq!(h.rows(id), [y1, p[1], p[2], y2]);
    assert_eq!(stored("Pocket mix"), ["ytMockSong1".into(), p[1].to_string(), p[2].to_string(), "ytMockSong2".into()]);
    h.click("Done");

    // YouTube off: the hidden songs are explained here too.
    h.app.set_ytm_enabled(false);
    h.settle();
    assert!(h.sees("2 songs are hidden: 2 need YouTube Music, which is off."));
    audit(&h, "hidden songs");
    assert_eq!(playlist_writes(&mock), 0);
    small.dedup();
    assert!(small.is_empty(), "touch targets under 48 dp:\n{}", small.join("\n"));
}

/// The finished downloads a library (section) of the mock server knows of.
fn recorded(section: &str) -> Vec<i64> {
    let db = LibraryDb::open(&plexdio::cache::db::db_path("mock-server-0001", section)).unwrap();
    let mut ids: Vec<i64> = db.offline_files().unwrap().into_keys().collect();
    ids.sort_unstable();
    ids
}

/// The songs the app counts as downloaded (what the Library's "Downloaded" filter shows).
fn counted(h: &mut Harness) -> Vec<i64> {
    h.app.navigate(Route::Library(LibTab::Tracks));
    h.run_for(50);
    let mut ids: Vec<i64> = h.app.browse.downloaded.iter().copied().collect();
    ids.sort_unstable();
    ids
}

/// The libraries of a server share one download folder: opening one must leave the others' files.
#[test]
fn downloads_survive_opening_another_library_of_the_server() {
    let _g = serial();
    let mock = mock();
    let mut h = start("shared-folder", &mock);
    let p = plex(&h);
    let mut songs = vec![p[0], p[1]];
    songs.sort_unstable();
    let id = h.create("Both sources", &[p[0], raw_id("ytMockSong1"), p[1]]);
    h.app.act(UiAction::SetOffline(vec![(PinKind::Playlist, id)], true));
    h.until("the downloads", |_| downloads() == songs && recorded(mockplex::MUSIC_SECTION) == songs);
    let requests = file_requests(&mock);

    h.open_library("mock-server-0001", "Empty Music");
    h.run_for(1000);
    assert_eq!(downloads(), songs, "the files, with another library open");
    assert!(counted(&mut h).is_empty(), "they are not this library's");

    h.open_library("mock-server-0001", "Music");
    h.until("the first library", |a| a.library.as_ref().is_some_and(|l| l.playlist(PL).is_some()));
    h.run_for(500);
    assert_eq!(counted(&mut h), songs, "back in their library");
    assert!(h.app.enter_offline("test"));
    h.until("the cached library", |a| a.library.is_some());
    assert_eq!(counted(&mut h), songs, "offline");
    assert_eq!(h.rows(id), [p[0], raw_id("ytMockSong1"), p[1]]);
    assert_eq!(downloads(), songs);
    assert_eq!(file_requests(&mock), requests, "nothing was downloaded again");
}

#[test]
fn removing_all_downloads_leaves_those_of_other_libraries() {
    let _g = serial();
    let mock = mock();
    let mut h = start("remove-all", &mock);
    let p = plex(&h);
    let mut songs = vec![p[0], p[1]];
    songs.sort_unstable();
    let id = h.create("Both sources", &[p[0], raw_id("ytMockSong1"), p[1]]);
    h.app.act(UiAction::SetOffline(vec![(PinKind::Playlist, id)], true));
    h.until("the downloads", |_| recorded(mockplex::MUSIC_SECTION) == songs);

    // Another library has a finished download, and one on the way for a pinned album.
    let other = plexdio::cache::db::db_path("mock-server-0001", mockplex::EMPTY_SECTION);
    let db = LibraryDb::open(&other).unwrap();
    db.set_offline_file(90_001, "90001.flac", 1, 1).unwrap();
    db.set_pin((PinKind::Album, 7), true, 1).unwrap();
    db.conn.execute("INSERT INTO tracks(id, album_id, title) VALUES (90002, 7, 'T')", []).unwrap();
    drop(db);
    let dir = plexdio::cache::offline::offline_dir("mock-server-0001");
    let part = dir.join("90002.flac.part");
    std::fs::write(dir.join("90001.flac"), b"x").unwrap();
    std::fs::write(&part, b"x").unwrap();
    let all = [&songs[..], &[90_001]].concat();
    assert_eq!(downloads(), all);

    let remove_all = |h: &mut Harness| {
        h.size = egui::vec2(1600.0, 2400.0);
        h.app.navigate(Route::Settings);
        h.run_for(50);
        h.click("Remove all");
        h.click("Delete");
    };
    remove_all(&mut h);
    h.run_for(500);
    assert!(h.sees("Nothing downloaded yet. Use the download button on an album, playlist or mix."));
    assert_eq!(downloads(), [90_001]);
    assert!(part.is_file());
    assert!(recorded(mockplex::MUSIC_SECTION).is_empty());
    let pins = |section: &str| LibraryDb::open(&plexdio::cache::db::db_path("mock-server-0001", section)).unwrap().pins().unwrap();
    assert_eq!(pins(mockplex::MUSIC_SECTION), []);
    assert_eq!(pins(mockplex::EMPTY_SECTION), [(PinKind::Album, 7)]);
    assert_eq!(recorded(mockplex::EMPTY_SECTION), [90_001]);

    // While the other library can't be read, nothing is deleted or forgotten.
    let pin = (PinKind::Playlist, id);
    h.app.act(UiAction::SetOffline(vec![pin], true));
    h.until("the downloads", |_| recorded(mockplex::MUSIC_SECTION) == songs);
    std::fs::write(&other, "damaged ".repeat(500)).unwrap();
    remove_all(&mut h);
    h.run_for(500);
    assert_eq!(downloads(), all);
    assert!(part.is_file());
    assert_eq!(recorded(mockplex::MUSIC_SECTION), songs);
    assert_eq!(pins(mockplex::MUSIC_SECTION), [pin]);
    assert!(h.app.banner.as_ref().is_some_and(|(text, error)| *error && text.starts_with("Nothing was removed")), "{:?}", h.app.banner);
}

/// The pin is in the first library's database, which is not open when the playlist goes.
#[test]
fn downloads_of_a_playlist_deleted_from_another_library_go_on_return() {
    let _g = serial();
    let mock = mock();
    let mut h = start("deleted-elsewhere", &mock);
    let p = plex(&h);
    let mut songs = vec![p[0], p[1]];
    songs.sort_unstable();
    let id = h.create("Both sources", &[p[0], raw_id("ytMockSong1"), p[1]]);
    h.app.act(UiAction::SetOffline(vec![(PinKind::Playlist, id)], true));
    h.until("the downloads", |_| recorded(mockplex::MUSIC_SECTION) == songs);

    h.open_library("mock-server-0001", "Empty Music");
    h.app.act(UiAction::DeletePlaylist(id));
    h.settle();
    h.click("Delete");
    assert!(h.app.library.as_ref().unwrap().local.is_empty(), "the playlist is deleted");
    h.run_for(500);
    assert_eq!(downloads(), songs, "their library decides about them");

    h.app.banner = None;
    h.open_library("mock-server-0001", "Music");
    h.until("the clean-up", |_| downloads().is_empty() && recorded(mockplex::MUSIC_SECTION).is_empty());
    h.run_for(500);
    assert!(counted(&mut h).is_empty());
    assert!(h.app.banner.is_none(), "{:?}", h.app.banner);

    // The pin that is left covers nothing and is in nobody's way.
    let next = h.create("Next", &[p[2]]);
    h.app.act(UiAction::SetOffline(vec![(PinKind::Playlist, next)], true));
    h.until("the next download", |_| downloads() == [p[2]] && recorded(mockplex::MUSIC_SECTION) == [p[2]]);
    h.app.act(UiAction::SetOffline(vec![(PinKind::Playlist, next)], false));
    h.until("the removal", |_| downloads().is_empty());
}

/// The ways into the New playlist dialog that `new_playlist_asks_where_and_preselects_what_fits`
/// leaves out: a selection of several songs, and a mix made from a YouTube song.
#[test]
fn a_selection_and_a_mix_reach_the_new_playlist_dialog() {
    let _g = serial();
    let mock = mock();
    let mut h = start("waysin", &mock);
    let p = plex(&h);
    let title = |h: &Harness, id: i64| h.app.library.as_ref().unwrap().track(id).unwrap().title.to_string();
    let select_all = |h: &mut Harness| {
        h.events.push(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.settle();
    };

    // Plex songs only: the server is preselected, this device can be chosen.
    h.app.navigate(Route::Playlist(PL));
    h.settle();
    select_all(&mut h);
    let row = h.at(&title(&h, p[1]));
    h.click_at(row, egui::PointerButton::Secondary);
    assert!(h.sees("5 tracks selected"));
    h.click("Add to playlist");
    h.click("New playlist…");
    assert!(h.sees("With 5 tracks") && h.sees("Saved on your Plex server"));
    h.click("On this device");
    h.type_text("Selected");
    h.click("Create");
    let id = local_id(&h, "Selected").expect("created on this device");
    assert_eq!(h.rows(id), p);

    // With a YouTube song among them: this device.
    h.app.act(UiAction::AddToPlaylist(id, vec![raw_id("ytMockSong1")]));
    h.app.navigate(Route::Playlist(id));
    h.settle();
    select_all(&mut h);
    let row = h.at(&title(&h, p[1]));
    h.click_at(row, egui::PointerButton::Secondary);
    h.click("Add to playlist");
    h.click("New playlist…");
    assert!(h.sees("With 6 tracks") && h.sees("Kept only on this device"));
    h.type_text("Selected, mixed");
    h.click("Create");
    assert_eq!(h.rows(local_id(&h, "Selected, mixed").unwrap()), h.rows(id));

    // YouTube Music's Home offers a mix of what is playing.
    h.app.act(UiAction::Play(vec![raw_id("ytMockSong2")], 0));
    h.until("playback", |a| a.playback.track.is_some());
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.size.y = 3000.0;
    let end = Instant::now() + Duration::from_secs(20);
    while !h.sees("Save mix as playlist") {
        assert!(Instant::now() < end, "no mix");
        h.run_for(50);
    }
    let count: usize = h.texts.iter().find_map(|(t, _)| t.strip_prefix("Play mix (")?.strip_suffix(')')?.parse().ok()).expect("the size of the mix");
    h.click("Save mix as playlist");
    assert!(h.sees(&format!("With {count} tracks")) && h.sees("Kept only on this device"));
    h.type_text("My mix");
    h.click("Create");
    let mix = h.rows(local_id(&h, "My mix").expect("created on this device"));
    assert_eq!(mix.len(), count);
    assert!(mix.iter().all(|id| *id < 0), "YouTube songs stay YouTube songs");
    assert_eq!(playlist_writes(&mock), 0);
}

/// The + of an album and a mix page adds all its songs to a playlist on this device, from either
/// source, and asks about the ones it has.
#[test]
fn whole_album_and_mix_pages_are_added() {
    let _g = serial();
    let mock = mock();
    let mut h = start("pages", &mock);
    let id = h.create("Pages", &[]);
    let lib = h.app.library.as_ref().unwrap();
    let album = lib.albums.iter().map(|a| a.id).find(|a| *a > 0 && lib.album_track_ids(*a).len() > 1).unwrap();
    let songs = lib.album_track_ids(album);
    h.app.navigate(Route::Album(album));
    h.settle();
    // Shuffle, Start radio, Add to queue, Add to playlist.
    h.click_page_button(3);
    h.click("Pages");
    assert_eq!(h.rows(id), songs);

    // A "Made for you" mix.
    let mix = h.app.mixes.list.iter().find(|m| m.ids.len() > 1).expect("a mix").clone();
    h.app.navigate(Route::Mix(mix.key.clone()));
    h.settle();
    h.click_page_plus();
    h.click("Pages");
    if h.sees("already in the playlist") {
        h.click("Add anyway");
    }
    let mut want = [songs, mix.ids.clone()].concat();
    assert_eq!(h.rows(id), want);

    // A YouTube album.
    let y = raw_id("ytMockSong1");
    let album = h.app.library.as_ref().unwrap().track(y).unwrap().album_id;
    h.app.navigate(Route::Album(album));
    h.until("the album", |a| !a.library.as_ref().unwrap().album_track_ids(album).is_empty());
    h.run_for(300);
    let songs = h.app.library.as_ref().unwrap().album_track_ids(album);
    assert!(songs.contains(&y) && songs.iter().all(|s| *s < 0), "{songs:?}");
    h.click_page_plus();
    h.click("Pages");
    want.extend(&songs);
    assert_eq!(h.rows(id), want);

    // Again: YouTube songs are known as duplicates, like Plex ones. With nothing new there is
    // nothing to skip to.
    h.click_page_plus();
    h.click("Pages");
    assert!(h.sees("These songs are already in the playlist.") && !h.sees("Skip duplicates"));
    h.click("Cancel");
    assert_eq!(h.rows(id), want);
    let new = raw_id("ytMockSong6");
    assert!(!want.contains(&new));
    h.app.act(UiAction::AddToPlaylist(id, vec![y, new]));
    h.settle();
    assert!(h.sees("1 of these 2 songs are already in the playlist."));
    h.click("Skip duplicates");
    want.push(new);
    assert_eq!(h.rows(id), want);
    assert_eq!(playlist_writes(&mock), 0);
}

/// Pick the mock's "Kitchen" player in the cast menu. Returns where the menu's button is.
fn cast_to_kitchen(h: &mut Harness) -> egui::Pos2 {
    // The player bar's right end: volume, mute, visualiser, cast.
    h.settle();
    let mut bar: Vec<egui::Rect> = h.widgets().into_iter().filter(|r| r.top() > h.size.y - 110.0 && (r.width() - 18.0).abs() < 1.0).collect();
    bar.sort_by(|a, b| b.right().total_cmp(&a.right()));
    let button = bar[2].center();
    h.click_at(button, egui::PointerButton::Primary);
    assert!(h.sees("Play on"), "{:?}", h.texts);
    let end = Instant::now() + Duration::from_secs(10);
    while !h.sees("Kitchen") {
        assert!(Instant::now() < end, "no players");
        h.run_for(20);
    }
    // The menu grows upwards with the list.
    h.settle();
    let kitchen = h.texts.iter().find(|(t, _)| t.starts_with("Kitchen")).unwrap().0.clone();
    h.click(&kitchen);
    h.click("Play there");
    button
}

/// Other players get their songs from the Plex server, which doesn't know the YouTube ones.
#[test]
fn casting_a_mixed_playlist_plays_its_plex_songs() {
    let _g = serial();
    let mock = mock();
    let mut h = start("cast", &mock);
    let p = plex(&h);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let id = h.create("Both sources", &[y1, p[0], y2, p[1]]);
    let ids = h.rows(id);
    h.app.act(UiAction::Play(ids.clone(), 1));
    h.until("playback", |a| a.playback.state == PlayState::Playing);

    let cast_button = cast_to_kitchen(&mut h);
    let player = |m: &MockServer| m.state.lock().unwrap().players.values().find(|p| p.name == "Kitchen").cloned().unwrap();
    let queues = |m: &MockServer| -> Vec<String> { m.requests_to("/playQueues").iter().map(|r| r.query["uri"].rsplit('/').next().unwrap().to_string()).collect() };
    let plex_only = format!("{},{}", p[0], p[1]);
    let playing = |m: &MockServer, id: i64| {
        let k = player(m);
        k.state == "playing" && k.queue.get(k.index) == Some(&(id as u64))
    };
    h.until("the player", |_| playing(&mock, p[0]));
    assert_eq!(queues(&mock), std::slice::from_ref(&plex_only), "no YouTube id is sent to the server");
    // The queue shown is still the whole one.
    h.until("the player's state", |a| a.playback.track.as_ref().is_some_and(|t| t.id == p[0]));
    assert_eq!(h.app.playback.queue.iter().map(|q| q.info.id).collect::<Vec<_>>(), ids);

    // Started at a YouTube song: the next Plex song.
    h.app.act(UiAction::Play(ids.clone(), 2));
    h.until("the next Plex song", |_| playing(&mock, p[1]));
    assert_eq!(queues(&mock).last(), Some(&plex_only));
    // Back on this computer, the YouTube songs are there again.
    h.until("the player's state", |a| a.playback.track.as_ref().is_some_and(|t| t.id == p[1]));
    h.click_at(cast_button, egui::PointerButton::Primary);
    h.click("This computer");
    h.until("playback here", |a| a.playback.state == PlayState::Playing && a.playback.sink != "Kitchen");
    assert_eq!(h.app.playback.queue.iter().map(|q| q.info.id).collect::<Vec<_>>(), ids);
}

#[test]
fn casting_only_youtube_songs_says_why_it_does_not_play() {
    let _g = serial();
    let mock = mock();
    let mut h = start("cast-yt", &mock);
    let (y1, y2) = (raw_id("ytMockSong1"), raw_id("ytMockSong2"));
    let first = plex(&h)[0];
    h.app.act(UiAction::Play(vec![first], 0));
    h.until("playback", |a| a.playback.state == PlayState::Playing);
    cast_to_kitchen(&mut h);
    h.until("the player", |a| a.playback.sink == "Kitchen");
    let sent = mock.requests_to("/playQueues").len();
    h.app.act(UiAction::Play(vec![y1, y2], 0));
    h.until("the message", |a| a.banner.as_ref().is_some_and(|(t, error)| *error && t.contains("YouTube songs can't play on other devices")));
    assert_eq!(mock.requests_to("/playQueues").len(), sent);
}
