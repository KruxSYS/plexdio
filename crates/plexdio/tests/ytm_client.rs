//! The YouTube Music client and stream resolver against mockplex's InnerTube mock, plus one
//! `#[ignore]`d check against the real service (anonymous; run with `--ignored`).

use mockplex::{ytm as mock, MockConfig, MockServer};
use plexdio::ytm::client::{Endpoints, YtClient};
use plexdio::ytm::stream::{self, CLIENTS};
use plexdio::ytm::{Item, Kind, YtError};

fn client(server: &MockServer, signed_in: bool) -> YtClient {
    YtClient::new(Endpoints::single(&server.url), signed_in.then(|| mock::COOKIE.to_string()))
}

#[test]
fn signed_in_library_and_account() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let c = client(&server, true);
    assert_eq!(c.account_name().unwrap(), mock::ACCOUNT_NAME);
    let albums = c.browse("FEmusic_liked_albums").unwrap();
    let titles: Vec<_> = albums.cards().map(|c| (c.kind, c.title.as_str())).collect();
    assert_eq!(titles, vec![(Kind::Album, "Tidal Lights"), (Kind::Album, "Paper Satellites")]);
    let artists = c.browse("FEmusic_library_corpus_track_artists").unwrap();
    assert_eq!(artists.cards().filter(|c| c.kind == Kind::Artist).count(), 3);
    // The "New playlist" tile links nowhere and is dropped.
    let lists = c.browse("FEmusic_liked_playlists").unwrap();
    assert_eq!(lists.cards().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["Coastal Drive", "Late Night Static"]);
    // Every signed-in call carried the cookie and the hash (the mock checks both).
    assert!(server.requests().iter().filter(|r| r.path.starts_with("/youtubei/")).count() >= 4);
}

#[test]
fn liked_songs_follow_continuations() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let c = client(&server, true);
    let first = c.browse("FEmusic_liked_videos").unwrap();
    assert_eq!(first.songs().count(), mock::PAGE);
    let token = first.continuation.clone().unwrap();
    let next = c.continuation(&token).unwrap();
    assert_eq!(next.songs().count(), mock::LIKED.len() - mock::PAGE);
    assert!(next.continuation.is_none());
}

#[test]
fn expired_cookie_is_reported_not_swallowed() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    server.with_ytm(|y| y.expired = true);
    let c = client(&server, true);
    assert_eq!(c.account_name(), Err(YtError::SignedOut));
    assert_eq!(c.browse("FEmusic_liked_videos"), Err(YtError::SignedOut));
    // Signed out on purpose is fine: home and search still work.
    let anon = client(&server, false);
    assert!(anon.browse("FEmusic_home").unwrap().songs().count() > 0);
    assert_eq!(anon.account_name(), Err(YtError::NeedsSignIn));
}

#[test]
fn pages_parse_from_the_mock() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let c = client(&server, false);
    let album = c.browse("MPREb_mockTidalLights").unwrap();
    let h = album.header.clone().unwrap();
    assert_eq!((h.title.as_str(), h.year, h.artist.unwrap().name.as_str()), ("Tidal Lights", Some(2024), "Neon Harbour"));
    assert_eq!(album.songs().map(|s| s.title.as_str()).collect::<Vec<_>>(), vec!["Harbour Lights", "Undertow", "Saltwater Radio", "Lighthouse Keeper"]);
    let artist = c.browse("UCmockNeonHarbour0000001").unwrap();
    assert_eq!(artist.header.unwrap().title, "Neon Harbour");
    let found = c.search("static", None).unwrap();
    let kinds: Vec<_> = found.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(kinds, vec!["Songs", "Albums", "Artists"]);
    assert!(matches!(&found.sections[0].items[0], Item::Song(s) if s.title == "Paper Satellites" && s.duration_ms == 8000));
}

#[test]
fn resolver_uses_the_first_working_client() {
    let mut cfg = MockConfig::default();
    cfg.ytm.dead_clients.insert(CLIENTS[0].name.into());
    let server = MockServer::start(cfg).unwrap();
    let c = client(&server, true);
    let r = stream::resolve(&c, "ytMockSong1").unwrap();
    assert_eq!(r.via, CLIENTS[1].key);
    assert!(r.url.contains("/ytm/videoplayback/ytMockSong1") && r.url.contains("itag=140"));
    assert!(r.length.unwrap() > 1000);
    // Two clients asked, and the visitor id was fetched once and reused.
    assert_eq!(server.with_ytm(|y| y.player_calls["ytMockSong1"]), 2);
    assert_eq!(server.requests_to("/youtubei/v1/visitor_id").len(), 1);
}

#[test]
fn unplayable_songs_fail_with_a_reason() {
    let mut cfg = MockConfig::default();
    cfg.ytm.bad_videos.insert("ytMockSong2".into());
    cfg.ytm.no_140.insert("ytMockSong3".into());
    let server = MockServer::start(cfg).unwrap();
    let c = client(&server, false);
    if stream::ytdlp::path().is_some() {
        eprintln!("yt-dlp on PATH: skipping (it would be tried as the fallback)");
        return;
    }
    match stream::resolve(&c, "ytMockSong2") {
        Err(YtError::Unplayable(msg)) => assert!(msg.contains("unavailable"), "{msg}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(stream::resolve(&c, "ytMockSong3"), Err(YtError::Unplayable(m)) if m.contains("AAC")));
}

/// Real YouTube, signed out: search, then resolve and fetch the first 64 KiB of a song.
#[test]
#[ignore = "needs the internet; run with --ignored"]
fn live_search_and_resolve() {
    let c = YtClient::new(Endpoints::live(), None);
    let page = c.search("daft punk harder better faster stronger", None).unwrap();
    let song = page.songs().next().expect("a song").clone();
    eprintln!("first song: {} – {} ({} ms)", song.title, song.artist_line(), song.duration_ms);
    let r = stream::resolve(&c, &song.video_id).unwrap();
    eprintln!("resolved via {}", r.via);
    let agent = plexdio::ytm::client::agent(std::time::Duration::from_secs(20));
    let resp = agent.get(&r.url).header("User-Agent", r.user_agent).header("Range", "bytes=0-65535").call().unwrap();
    assert_eq!(resp.status().as_u16(), 206);
}
