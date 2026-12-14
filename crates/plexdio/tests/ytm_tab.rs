//! The YouTube Music tab in the headless app, against mockplex (Plex mock and InnerTube mock on
//! one port): hidden and silent while off, each sub-tab filled from the mock, signed-out
//! prompts, a YouTube album that opens and plays, and a queue mixing a Plex album with a
//! YouTube song that plays in order.

use mockplex::{ytm as mock_ytm, MockConfig, MockServer};
use plexdio::audio::engine::PlayState;
use plexdio::config::Config;
use plexdio::secure_store::{MemoryStore, SecretStore};
use plexdio::ui::app::{LaunchOptions, PlexdioApp, Screen};
use plexdio::ui::layout::LayoutMode;
use plexdio::ui::runner::UiApp;
use plexdio::ui::views::common::{Route, UiAction, YtTab};
use plexdio::ui::views::youtube::{self as yview, PageState};
use plexdio::ytm::catalog::raw_id;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The tests share PLEXDIO_HOME (process-wide); run them one at a time.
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

    /// Wait for a page of the tab to arrive.
    fn page(&mut self, key: &str) -> plexdio::ytm::catalog::PageView {
        let k = key.to_string();
        self.until(&format!("page {key}"), 15, move |a| {
            matches!(
                a.ytm.pages.get(&k),
                Some(PageState::Ready(_) | PageState::Failed(_))
            )
        });
        match self.app.ytm.pages.get(key) {
            Some(PageState::Ready(v)) => v.clone(),
            other => panic!("page {key}: {other:?}"),
        }
    }
}

/// Signed in to the mock Plex with its Music library open; YouTube at the same mock.
fn open(config: Config, tag: &str, mock: &MockServer) -> Harness {
    // Test scaffolding: a per-process folder for this test's PLEXDIO_HOME, deleted first.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let home = std::env::temp_dir().join(format!("plexdio-ytmtab-{tag}-{}", std::process::id()));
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

fn mock() -> MockServer {
    MockServer::start(MockConfig {
        verbose: false,
        ..MockConfig::default()
    })
    .unwrap()
}

fn youtube_requests(mock: &MockServer) -> usize {
    mock.requests()
        .iter()
        .filter(|r| r.path.starts_with("/youtubei/") || r.path.starts_with("/ytm/"))
        .count()
}

/// YouTube Music on, signed in (or not) with the mock's cookie.
fn turn_on(h: &mut Harness, signed_in: bool) {
    let store = Arc::new(MemoryStore::default());
    if signed_in {
        store.set(mock_ytm::COOKIE).unwrap();
    }
    h.app.ytm.store = store;
    h.app.set_ytm_enabled(true);
    if signed_in {
        h.until("the sign-in check", 15, |a| {
            matches!(a.ytm.status, plexdio::ui::app::ytm::YtStatus::SignedIn(_))
        });
    }
}

#[test]
fn the_tab_is_hidden_and_silent_while_off() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "off", &mock);
    let has_tab = |a: &PlexdioApp, touch: bool| {
        a.nav_entries(touch)
            .iter()
            .any(|(r, _, _)| matches!(r, Route::YouTube(_)))
    };
    assert!(
        !has_tab(&h.app, false) && !has_tab(&h.app, true),
        "no YouTube entry in the sidebar or the touch bar"
    );
    h.app.navigate(Route::YouTube(YtTab::Home));
    assert_eq!(
        h.app.route,
        Route::Home,
        "the YouTube tab can't be opened while off"
    );
    h.app.act(UiAction::YtSearch("static".into()));
    h.run_for(1.0);
    assert_eq!(h.app.route, Route::Home);
    assert!(h.app.ytm.pages.is_empty());
    assert_eq!(
        youtube_requests(&mock),
        0,
        "nothing reached YouTube while off"
    );

    // Turning it off while on the tab (or one of its pages) goes back to Home.
    turn_on(&mut h, false);
    assert!(
        has_tab(&h.app, false) && has_tab(&h.app, true),
        "the entry shows once it is on"
    );
    h.app.navigate(Route::YouTube(YtTab::Home));
    let view = h.page(yview::HOME);
    let album = view
        .sections
        .iter()
        .flat_map(|s| s.entries.iter())
        .find_map(|e| match e {
            plexdio::ytm::catalog::Entry::Album(id) => Some(*id),
            _ => None,
        });
    h.app
        .navigate(Route::Album(album.expect("an album on Home")));
    h.app.set_ytm_enabled(false);
    assert_eq!(h.app.route, Route::Home);
    assert!(!has_tab(&h.app, false) && !has_tab(&h.app, true));
    assert!(
        h.app
            .history
            .iter()
            .all(|r| !matches!(r, Route::YouTube(_)) && !matches!(r, Route::Album(i) if *i < 0)),
        "{:?}",
        h.app.history
    );
    let before = youtube_requests(&mock);
    h.run_for(0.5);
    let late: Vec<String> = mock
        .requests()
        .iter()
        .filter(|r| r.path.starts_with("/youtubei/") || r.path.starts_with("/ytm/"))
        .skip(before)
        .map(|r| r.path.clone())
        .collect();
    assert!(
        late.is_empty(),
        "YouTube requests after turning it off: {late:?}"
    );
}

#[test]
fn every_sub_tab_fills_from_the_mock() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "tabs", &mock);
    turn_on(&mut h, true);

    h.app.navigate(Route::YouTube(YtTab::Home));
    let home = h.page(yview::HOME);
    let titles: Vec<&str> = home.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Quick picks", "Albums for you", "Featured playlists"]
    );

    h.app.navigate(Route::YouTube(YtTab::Songs));
    h.page(yview::LIKED_SONGS);
    // All liked songs, the continuation included.
    h.until("every liked song", 10, |a| {
        a.library
            .as_ref()
            .unwrap()
            .playlist(raw_id("VLLM"))
            .is_some_and(|p| p.items.len() == mock_ytm::LIKED.len())
    });

    let count = |h: &mut Harness, tab: YtTab| {
        h.app.navigate(Route::YouTube(tab));
        let v = h.page(yview::tab_key(tab));
        v.sections.iter().map(|s| s.entries.len()).sum::<usize>()
    };
    assert_eq!(count(&mut h, YtTab::Albums), mock_ytm::ALBUMS.len());
    assert_eq!(count(&mut h, YtTab::Artists), mock_ytm::ARTISTS.len());
    assert_eq!(count(&mut h, YtTab::Playlists), mock_ytm::PLAYLISTS.len());

    // Search shows its results in the tab.
    h.app.act(UiAction::YtSearch("static".into()));
    let found = h.page(&yview::search_key("static"));
    assert_eq!(found.sections[0].title, "Songs");
    assert_eq!(h.app.ytm.query.as_deref(), Some("static"));
    h.app.act(UiAction::YtSearch(String::new()));
    assert!(h.app.ytm.query.is_none());

    // Album pages through the ordinary detail route, loaded on demand.
    let lib = h.app.library.as_ref().unwrap();
    let artist = raw_id("UCmockNeonHarbour0000001");
    assert!(lib.artist(artist).is_some(), "linked artists can be opened");
    h.app.navigate(Route::Artist(artist));
    h.page("UCmockNeonHarbour0000001");
    let lib = h.app.library.as_ref().unwrap();
    assert_eq!(lib.artist_track_ids(artist).len(), 4);
    assert_eq!(
        lib.ext.artist_albums[&artist],
        vec![raw_id("MPREb_mockTidalLights")]
    );
    h.run_for(0.3);
}

#[test]
fn signed_out_library_tabs_ask_to_sign_in() {
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "signedout", &mock);
    turn_on(&mut h, false);
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.page(yview::HOME);
    for tab in [
        YtTab::Songs,
        YtTab::Albums,
        YtTab::Artists,
        YtTab::Playlists,
    ] {
        h.app.navigate(Route::YouTube(tab));
        h.run_for(0.3);
        assert!(
            !h.app.ytm.pages.contains_key(yview::tab_key(tab)),
            "{tab:?} was fetched while signed out"
        );
    }
    // The prompt's button opens the M4 sign-in.
    h.app.act(UiAction::YtSignIn);
    assert!(h.app.ytm.sign_in.is_some());
    // Search works without an account.
    h.app.act(UiAction::YtSearch("harbour".into()));
    assert!(h.page(&yview::search_key("harbour")).songs().len() >= 4);
}

#[test]
fn a_youtube_album_opens_and_plays() {
    let _g = serial();
    let mock = mock();
    let mut h = open(
        Config {
            autoplay: false,
            ..Config::default()
        },
        "album",
        &mock,
    );
    turn_on(&mut h, false);
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.page(yview::HOME);
    let album = raw_id("MPREb_mockTidalLights");
    h.app.navigate(Route::Album(album));
    // The first frame asks for the page and shows the loading state.
    h.frame();
    assert!(
        matches!(
            h.app.ytm.pages.get("MPREb_mockTidalLights"),
            Some(PageState::Loading)
        ),
        "{:?}",
        h.app.ytm.pages.get("MPREb_mockTidalLights")
    );
    h.page("MPREb_mockTidalLights");
    let ids = h.app.library.as_ref().unwrap().album_track_ids(album);
    assert_eq!(ids.len(), 4);
    // What the album page's play button does.
    h.app.act(UiAction::Play(ids.clone(), 0));
    h.until("the first song", 20, |a| {
        a.playback.state == PlayState::Playing
            && a.playback.track.as_ref().is_some_and(|t| t.id == ids[0])
    });
    assert_eq!(
        h.app.playback.track.as_ref().unwrap().title,
        "Harbour Lights"
    );
    assert!(
        mock.with_ytm(|y| y.stream_calls.get("ytMockSong1").copied().unwrap_or(0)) >= 1,
        "streamed from the mock"
    );
}

#[test]
fn a_plex_album_and_a_youtube_song_play_in_order() {
    let _g = serial();
    let mock = mock();
    let mut h = open(
        Config {
            autoplay: false,
            crossfade_secs: 0.0,
            ..Config::default()
        },
        "mixed",
        &mock,
    );
    turn_on(&mut h, false);
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.page(yview::HOME);
    let lib = h.app.library.as_ref().unwrap();
    // "Continuum": the mock's shortest Plex album (two 3 s tracks).
    let plex_album = lib
        .albums
        .iter()
        .find(|a| &*a.title == "Continuum")
        .expect("Continuum")
        .id;
    let plex = lib.album_track_ids(plex_album);
    assert_eq!(plex.len(), 2);
    let yt = raw_id("ytMockSong5");
    assert!(lib.track(yt).is_some());
    h.app.act(UiAction::Play(plex.clone(), 0));
    h.app.act(UiAction::AddToQueue(vec![yt]));
    h.until("the queue", 10, |a| a.playback.queue.len() == 3);
    let queued: Vec<i64> = h.app.playback.queue.iter().map(|q| q.info.id).collect();
    assert_eq!(
        queued,
        [plex[0], plex[1], yt],
        "one queue, Plex then YouTube"
    );
    // Play through and note the order the songs came on.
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
    assert_eq!(order, [plex[0], plex[1], yt]);
    // The YouTube song was never reported to Plex.
    assert!(mock.requests_to("/:/timeline").iter().all(|r| r
        .query
        .get("ratingKey")
        .map(String::as_str)
        != Some(&yt.to_string())));
}

#[test]
fn youtube_rows_offer_only_the_queue_actions() {
    use plexdio::cache::offline::OfflineState;
    use plexdio::ui::views::common::{track_menu_entries, MenuEntry::*};
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "menu", &mock);
    turn_on(&mut h, false);
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.page(yview::HOME);
    let lib = h.app.library.as_ref().unwrap();
    let offline = OfflineState::default();
    let yt = raw_id("ytMockSong1");
    assert!(
        lib.track(yt).unwrap().album_id < 0,
        "the song has a (YouTube) album"
    );
    assert_eq!(
        track_menu_entries(lib, &offline, yt, None),
        [Play, PlayNext, AddToQueue, AddToPlaylist, TrackInfo]
    );
    // A Plex song keeps everything.
    let plex = lib.tracks[0].id;
    let all = track_menu_entries(lib, &offline, plex, None);
    for e in [
        Play,
        PlayNext,
        AddToQueue,
        AddToPlaylist,
        Radio,
        GoToAlbum,
        GoToArtist,
        Download,
        TrackInfo,
        Rate,
    ] {
        assert!(all.contains(&e), "{e:?} missing for a Plex song: {all:?}");
    }
}

#[test]
fn clearing_the_cache_wipes_youtube_pages_covers_and_catalog() {
    use plexdio::cache::images::{disk_name, ArtKey};
    use plexdio::ytm::catalog::CatalogDb;
    let _g = serial();
    let mock = mock();
    let mut h = open(Config::default(), "clear", &mock);
    turn_on(&mut h, false);
    h.app.navigate(Route::YouTube(YtTab::Home));
    h.page(yview::HOME);
    let thumbs = h.app.library.as_ref().unwrap().ext.thumbs();
    assert!(!thumbs.is_empty());
    // Covers on disk: `<hash of server|thumb>_<size>.jpg`.
    let prefixes: Vec<String> = thumbs
        .iter()
        .map(|t| {
            disk_name(
                mockplex::SERVER_ID,
                &ArtKey {
                    thumb: t.clone(),
                    size: 0,
                },
            )
            .trim_end_matches("0.jpg")
            .to_string()
        })
        .collect();
    let yt_files = || {
        std::fs::read_dir(plexdio::paths::image_cache_dir())
            .map(|rd| {
                rd.flatten()
                    .filter(|e| {
                        prefixes
                            .iter()
                            .any(|p| e.file_name().to_string_lossy().starts_with(p.as_str()))
                    })
                    .count()
            })
            .unwrap_or(0)
    };
    let end = Instant::now() + Duration::from_secs(15);
    while yt_files() == 0 {
        assert!(
            Instant::now() < end,
            "no YouTube cover reached the disk cache"
        );
        h.run_for(0.2);
    }
    let db_path = plexdio::paths::cache_dir().join("ytm.sqlite");
    assert!(
        CatalogDb::open(&db_path)
            .unwrap()
            .page(yview::HOME)
            .is_some(),
        "the page was cached"
    );

    // Clear is pressed in Settings. (On a YouTube page, the page shown would be fetched again
    // right away and cached anew, which is fine but not what this test is about.)
    h.app.navigate(Route::Settings);
    h.frame();
    h.app.clear_library_cache();
    assert!(h.app.ytm.pages.is_empty());
    assert!(h.app.library.as_ref().unwrap().ext.tracks.is_empty());
    assert_eq!(yt_files(), 0, "YouTube covers left on disk");
    let end = Instant::now() + Duration::from_secs(5);
    while CatalogDb::open(&db_path)
        .unwrap()
        .page(yview::HOME)
        .is_some()
    {
        assert!(Instant::now() < end, "ytm.sqlite still holds the page");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(CatalogDb::open(&db_path).unwrap().songs().is_empty());
}
