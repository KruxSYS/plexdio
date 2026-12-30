//! The touch layout, rendered headlessly against the in-process mock server at phone sizes
//! (412×915 portrait, 915×412 landscape): every interactive widget on every main screen must be
//! at least 48 dp (`layout::audit_targets`), and track rows at least 56 dp tall.

use mockplex::{MockConfig, MockServer};
use plexdio::config::Config;
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::{self, LayoutMode};
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::{LibTab, Route, UiAction};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The tests set `PLEXDIO_HOME`, which the whole process shares: one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

struct Harness {
    ctx: egui::Context,
    app: PlexdioApp,
    size: egui::Vec2,
    events: Vec<egui::Event>,
}

impl Harness {
    fn frame(&mut self) {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(1.0);
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.ui(ui));
        // Nothing is rendered here: drop the texture updates on purpose.
        out.textures_delta.clear();
    }

    /// Run frames until `done` holds (with a short sleep for worker threads), or fail.
    fn until(&mut self, what: &str, done: impl Fn(&PlexdioApp) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(&self.app) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// A few frames so layouts that measure themselves (setting rows, wrapped rows) settle.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn tap(&mut self, pos: egui::Pos2) {
        self.events.push(egui::Event::PointerMoved(pos));
        self.frame();
        self.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        self.frame();
        self.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        self.frame();
        self.events.push(egui::Event::PointerGone);
        self.settle();
    }

    /// Drag the page up by `dy` like a finger (lists scroll by drag in the touch layout).
    fn drag_scroll(&mut self, dy: f32) {
        let start = egui::pos2(self.size.x * 0.5, self.size.y * 0.6);
        let press = |pressed| egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.events.push(egui::Event::PointerMoved(start));
        self.events.push(press(true));
        self.frame();
        for i in 1..=6 {
            self.events.push(egui::Event::PointerMoved(start - egui::vec2(0.0, dy * i as f32 / 6.0)));
            self.frame();
        }
        let end = start - egui::vec2(0.0, dy);
        self.events.push(egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        self.frame();
        self.events.push(egui::Event::PointerGone);
        self.settle();
    }

    /// A finger drag from `from` to `to` in `steps` moves, sent as touch events plus the pointer
    /// events egui-winit derives from them (so egui knows it has a touch screen).
    fn finger_drag(&mut self, from: egui::Pos2, to: egui::Pos2, steps: usize) {
        let touch = |phase, pos| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(0), phase, pos, force: None };
        let button = |pressed, pos| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.events.extend([touch(egui::TouchPhase::Start, from), egui::Event::PointerMoved(from), button(true, from)]);
        self.frame();
        for i in 1..=steps {
            let pos = from + (to - from) * (i as f32 / steps as f32);
            self.events.extend([touch(egui::TouchPhase::Move, pos), egui::Event::PointerMoved(pos)]);
            self.frame();
        }
        self.events.extend([touch(egui::TouchPhase::End, to), button(false, to), egui::Event::PointerGone]);
        self.frame();
    }

    fn widgets(&self) -> Vec<egui::Rect> {
        self.ctx.viewport(|vp| {
            let w = &vp.prev_pass.widgets;
            w.layer_ids().flat_map(|l| w.get_layer(l)).filter(|r| r.enabled && r.sense.interactive() && r.interact_rect.is_positive()).map(|r| r.rect).collect()
        })
    }

    /// Fail with the list of too-small targets on `screen`.
    fn audit(&self, screen: &str, failures: &mut Vec<String>) {
        let small = layout::audit_targets(&self.ctx);
        for s in &small {
            failures.push(format!("{screen} ({}x{}): {:.0}x{:.0} target at ({:.0},{:.0})", self.size.x, self.size.y, s.rect.width(), s.rect.height(), s.rect.left(), s.rect.top()));
        }
    }
}

#[test]
fn every_touch_target_is_at_least_48_dp() {
    let _g = serial();
    let home = std::env::temp_dir().join(format!("plexdio-touch-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PLEXDIO_HOME", &home);
    let mock = MockServer::start(MockConfig { verbose: false, ..MockConfig::default() }).unwrap();
    let opts = LaunchOptions { plex_tv_url: Some(mock.url.clone()), no_browser: true, update_url: None, layout: LayoutMode::Touch, ytm_url: None };
    let ctx = egui::Context::default();
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let app = PlexdioApp::new(&ctx, Config::default(), opts, store);
    let mut h = Harness { ctx, app, size: egui::vec2(412.0, 915.0), events: Vec::new() };
    let mut failures = Vec::new();

    // Sign-in screen, then sign in through the mock (it approves the PIN itself).
    h.settle();
    h.audit("login", &mut failures);
    h.app.start_login();
    h.until("the server list", |a| a.screen == Screen::ServerSelect && a.servers.iter().any(|s| matches!(s.sections, Some(Ok(_)))));
    h.settle();
    h.audit("servers", &mut failures);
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
    h.until("the library", |a| a.screen == Screen::Main && a.library.as_ref().is_some_and(|l| !l.is_empty()));

    let (album, artist, playlist, tracks) = {
        let lib = h.app.library.as_ref().unwrap();
        let album = lib.albums.iter().find(|a| a.title.as_ref() == "Café Électrique").map(|a| a.id).unwrap();
        let playlist = lib.playlists.iter().find(|p| !p.smart).map(|p| p.id).unwrap();
        (album, lib.artists[0].id, playlist, lib.album_track_ids(album))
    };
    // A playlist on this device (`local_playlists.rs` covers one with YouTube songs).
    let local = h.app.create_local_playlist("Pocket mix".into(), &tracks, false, None).expect("created");
    h.app.banner = None;
    // Something playing, so the mini player shows on every page.
    h.app.act(UiAction::Play(tracks.clone(), 0));
    h.until("playback", |a| a.playback.track.is_some());

    for size in [egui::vec2(412.0, 915.0), egui::vec2(915.0, 412.0)] {
        h.size = size;
        let pages = [
            ("home", Route::Home),
            ("library albums", Route::Library(LibTab::Albums)),
            ("library artists", Route::Library(LibTab::Artists)),
            ("library tracks", Route::Library(LibTab::Tracks)),
            ("library genres", Route::Library(LibTab::Genres)),
            ("playlists", Route::Playlists),
            ("album", Route::Album(album)),
            ("artist", Route::Artist(artist)),
            ("playlist", Route::Playlist(playlist)),
            ("playlist on this device", Route::Playlist(local)),
            ("search", Route::Search),
            ("settings", Route::Settings),
        ];
        for (name, route) in pages {
            h.app.history.clear();
            h.app.navigate(Route::Home);
            h.app.navigate(route.clone());
            if route == Route::Search {
                h.app.search.query = "ca".into();
            }
            h.settle();
            h.audit(name, &mut failures);
            // Long pages: audit what scrolls into view too.
            if matches!(name, "home" | "settings" | "artist") {
                for _ in 0..8 {
                    h.drag_scroll(size.y * 0.4);
                    h.audit(name, &mut failures);
                }
            }
            if name == "album" && size.y > size.x {
                // Track rows: full-width click targets, at least 56 dp tall.
                // (The mini player spans the whole width from x = 0; rows sit inside the page margin.)
                let rows: Vec<_> = h.widgets().into_iter().filter(|r| r.left() > 0.0 && r.width() > size.x * 0.6 && r.height() >= 56.0 && r.height() <= 72.0).collect();
                assert!(rows.len() >= 2, "album at {size:?}: expected track rows of 56..72 dp, found {rows:?}");
                assert!(rows.iter().all(|r| r.height() >= 56.0));
                // The ⋮ action sheet of a row: tap the rightmost 48 dp target in the first row.
                let row = rows.iter().min_by(|a, b| a.top().total_cmp(&b.top())).unwrap();
                let more = h
                    .widgets()
                    .into_iter()
                    .filter(|r| (r.width() - 48.0).abs() < 1.0 && r.center().y > row.top() && r.center().y < row.bottom())
                    .max_by(|a, b| a.left().total_cmp(&b.left()))
                    .expect("a ⋮ button in the row");
                h.tap(more.center());
                h.audit("album ⋮ sheet", &mut failures);
                h.events.push(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
                h.settle();
            }
            if name.starts_with("playlist ") || name == "playlist" {
                // Edit mode: remove buttons and drag handles.
                let edit = h.widgets().into_iter().filter(|r| r.height() >= 48.0 && r.width() >= 100.0 && r.width() < 200.0).min_by(|a, b| a.top().total_cmp(&b.top()));
                if let Some(edit) = edit {
                    h.tap(edit.center());
                    h.audit(&format!("{name} edit"), &mut failures);
                }
            }
        }
        // The mini player opens the Now Playing sheet; its Queue button opens the queue.
        h.app.history.clear();
        h.app.navigate(Route::Home);
        h.settle();
        let mini_y = if layout::use_rail(size.x, size.y) { size.y - layout::MINI_H / 2.0 } else { size.y - layout::NAV_H - layout::MINI_H / 2.0 };
        h.tap(egui::pos2(size.x * 0.45, mini_y));
        h.audit("now playing sheet", &mut failures);
    }
    drop(mock);
    let _ = std::fs::remove_dir_all(&home);
    failures.dedup();
    assert!(failures.is_empty(), "touch targets under 48 dp:\n{}", failures.join("\n"));
}

/// Signed in to the in-process mock with its Music library open, in the phone layout.
fn signed_in(size: egui::Vec2, tag: &str) -> (Harness, MockServer) {
    let home = std::env::temp_dir().join(format!("plexdio-touch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PLEXDIO_HOME", &home);
    let mock = MockServer::start(MockConfig { verbose: false, ..MockConfig::default() }).unwrap();
    let opts = LaunchOptions { plex_tv_url: Some(mock.url.clone()), no_browser: true, update_url: None, layout: LayoutMode::Touch, ytm_url: None };
    let ctx = egui::Context::default();
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let app = PlexdioApp::new(&ctx, Config::default(), opts, store);
    let mut h = Harness { ctx, app, size, events: Vec::new() };
    h.settle();
    h.app.start_login();
    h.until("the server list", |a| a.screen == Screen::ServerSelect && a.servers.iter().any(|s| matches!(s.sections, Some(Ok(_)))));
    h.settle();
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
    h.until("the library", |a| a.screen == Screen::Main && a.library.as_ref().is_some_and(|l| !l.is_empty()));
    (h, mock)
}

/// The cards in view of Home's `n`th row of cards (0 = Recently added), left to right: the
/// card-sized widgets grouped by their top. (Their ids change as the page scrolls, so tests
/// compare positions.)
fn row_cards(h: &Harness, n: usize) -> Vec<egui::Rect> {
    let cards: Vec<_> = h.widgets().into_iter().filter(|r| r.width() >= layout::MIN_CARD_W - 1.0 && r.width() <= layout::MIN_CARD_W + 40.0 && r.height() > r.width()).collect();
    let mut tops: Vec<f32> = cards.iter().map(|r| r.top()).collect();
    tops.sort_by(f32::total_cmp);
    tops.dedup_by(|a, b| (*a - *b).abs() < 1.0);
    let Some(top) = tops.get(n) else { return Vec::new() };
    let mut row: Vec<_> = cards.into_iter().filter(|r| (r.top() - top).abs() < 1.0).collect();
    row.sort_by(|a, b| a.left().total_cmp(&b.left()));
    row
}

fn first_row_cards(h: &Harness) -> Vec<egui::Rect> {
    row_cards(h, 0)
}

/// Frames until flings and rubber-banding have come to rest (the first row stops moving).
fn rest(h: &mut Harness) {
    let (mut last, mut still) = (Vec::new(), 0);
    for _ in 0..600 {
        h.frame();
        std::thread::sleep(Duration::from_millis(16));
        let now = first_row_cards(h);
        still = if now == last { still + 1 } else { 0 };
        // Rects snap to whole points, so a slow fling tail can look still for a while: also
        // wait until nothing animates (egui stops asking for repaints).
        if still >= 10 && !h.ctx.has_requested_repaint() {
            return;
        }
        last = now;
    }
}

/// Home is a column of sideways-scrolling rows. A finger that starts on a row and moves up
/// must scroll the page (it used to be stuck: the row took the drag), and one that moves
/// sideways must scroll that row and not the page.
#[test]
fn swipes_on_home_rows_scroll_the_right_way() {
    let _g = serial();
    let (mut h, _mock) = signed_in(egui::vec2(412.0, 915.0), "swipe");
    h.app.navigate(Route::Home);
    // egui scrolls by drag only once it has seen a touch device; on a phone that is long before
    // anyone swipes a row.
    let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(0), phase, pos: egui::pos2(1.0, 1.0), force: None };
    h.events.extend([touch(egui::TouchPhase::Start), touch(egui::TouchPhase::End)]);
    h.settle();
    let before = first_row_cards(&h);
    assert!(before.len() >= 2, "Home's first row of cards: {before:?}");
    let lefts = |cards: &[egui::Rect]| cards.iter().map(|r| r.left()).collect::<Vec<_>>();
    let on_card = before[0].center();

    // Up from a card: the page moves up, the row does not move sideways.
    h.finger_drag(on_card, on_card - egui::vec2(0.0, 200.0), 8);
    rest(&mut h);
    let after = first_row_cards(&h);
    let moved_up = before[0].top() - after[0].top();
    // The mock's Home is short (it scrolls about 70 pt); before the fix it did not move at all.
    assert!(moved_up > 30.0, "the page scrolled by {moved_up}: {before:?} -> {after:?}");
    assert_eq!(lefts(&after), lefts(&before), "the row did not move sideways");

    // Back down, then sideways on the same row: the row moves left, the page stays.
    h.finger_drag(after[0].center(), after[0].center() + egui::vec2(0.0, 300.0), 8);
    rest(&mut h);
    let start = first_row_cards(&h);
    assert_eq!(start, before, "back at the top");
    h.finger_drag(start[1].center(), start[1].center() - egui::vec2(150.0, 0.0), 8);
    let lifted = first_row_cards(&h);
    rest(&mut h);
    let swiped = first_row_cards(&h);
    // A quick swipe flings: the row keeps going after the finger lifts (it used to stop dead).
    assert_ne!(lefts(&swiped), lefts(&lifted), "the row coasted after the finger lifted: {lifted:?} -> {swiped:?}");
    assert!((swiped[0].top() - start[0].top()).abs() < 1.0, "the page stayed: {start:?} -> {swiped:?}");
    // Cards sit 164 pt apart; the first one in view is now a different, shifted one.
    let shift = (swiped[0].left() - start[0].left()).abs();
    assert!(shift > 10.0, "the row scrolled: {start:?} -> {swiped:?}");

    // Sideways on the second row (Made for you) scrolls that row, not the first one above it.
    let first_now = first_row_cards(&h);
    let second = row_cards(&h, 1);
    assert!(second.len() >= 2, "Home's second row of cards: {second:?}");
    h.finger_drag(second[1].center(), second[1].center() - egui::vec2(150.0, 0.0), 8);
    rest(&mut h);
    let first_after = first_row_cards(&h);
    assert_eq!(first_after, first_now, "the first row stayed");
    let second_now = row_cards(&h, 1);
    assert!((second_now[0].top() - second[0].top()).abs() < 1.0, "the page stayed: {second:?} -> {second_now:?}");
    assert!((second_now[0].left() - second[0].left()).abs() > 10.0, "the second row scrolled: {second:?} -> {second_now:?}");
}

