//! Mock YouTube Music (InnerTube) for Plexdio's opt-in YouTube Music tab.
//!
//! Answers the few InnerTube calls Plexdio makes (`/youtubei/v1/{browse,search,next,player,visitor_id}`
//! and `/youtubei/v1/account/account_menu`) with a small synthetic catalogue in the same response
//! shapes the real service sent in December 2026 (see the trimmed live samples in
//! `crates/plexdio/tests/fixtures/ytm/`). Point Plexdio at it with `--ytm-url http://HOST:PORT`:
//! that one base replaces both `music.youtube.com` and `www.youtube.com`.
//!
//! What it mirrors from the real service, because Plexdio depends on it:
//! - every response carries `responseContext.visitorData` and a `logged_in` flag;
//! - `/player` without an `X-Goog-Visitor-Id` header answers `LOGIN_REQUIRED` (the bot check);
//! - signed-in calls need the `SAPISID` cookie *and* an `Authorization: SAPISIDHASH <ts>_<sha1>`
//!   header; a stale cookie (see [`YtFaults::expired`]) is served as signed out, like YouTube does;
//! - stream URLs serve byte ranges (`Range: bytes=a-b`), which the app downloads in chunks.

use super::{art_jpeg, bytes_resp, json_resp, status, Resp, State};
use crate::library::audio_by_name;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// The cookie the mock accepts as signed in (any other `SAPISID` is "expired").
pub const COOKIE: &str = "SID=mock-sid; HSID=mock-hsid; SAPISID=mock-sapisid; __Secure-3PAPISID=mock-sapisid; LOGIN_INFO=mock";
pub const ACCOUNT_NAME: &str = "Mock Listener";
pub const VISITOR_DATA: &str = "CgtNb2NrVmlzaXRvcg%3D%3D";
/// Liked songs and playlists are served in pages of this many, with a continuation token.
pub const PAGE: usize = 4;

/// Failure injection for the YouTube Music mock.
#[derive(Debug, Clone, Default)]
pub struct YtFaults {
    /// The cookie is treated as signed out (Google rotated the session).
    pub expired: bool,
    /// Videos whose `/player` answers `ERROR` ("This video is unavailable").
    pub bad_videos: HashSet<String>,
    /// Videos without the AAC itag 140 (only Opus 251, which Plexdio can't decode).
    pub no_140: HashSet<String>,
    /// Client names (`VISIONOS`, `IOS_PRODUCER`, …) whose `/player` answers `UNPLAYABLE`.
    pub dead_clients: HashSet<String>,
    /// Stream requests answer 403 this many times (an expired stream URL), then work again.
    pub forbidden_streams: u32,
    /// `/player` calls per video id.
    pub player_calls: HashMap<String, u32>,
    /// Stream (videoplayback) requests per video id.
    pub stream_calls: HashMap<String, u32>,
    /// Videos listed without a length (like queue/radio/Home entries); `/player` still has one.
    pub no_length: HashSet<String>,
    /// Every InnerTube call answers 503 (a YouTube outage).
    pub server_error: bool,
    /// Playlist continuation pages that start at this song or later answer 503.
    pub fail_more_from: Option<usize>,
    /// The next this many signed-in checks answer signed out (a hiccup), then it works again.
    pub signed_out_once: u32,
    /// The InnerTube calls in order (`browse`, `search`, `account`, `player`, `visitor`), with
    /// ` signed-in`/` signed-out` added when the call carried a cookie. Plexdio makes no
    /// signed-in calls (it has no YouTube account), which tests check here.
    pub calls: Vec<String>,
}

pub struct Song {
    pub id: &'static str,
    pub title: &'static str,
    pub artist: usize,
    /// Index into [`ALBUMS`], or `None` for a single.
    pub album: Option<usize>,
    pub secs: u32,
}

pub struct Artist {
    pub id: &'static str,
    pub name: &'static str,
}

pub struct Album {
    pub id: &'static str,
    pub title: &'static str,
    pub artist: usize,
    pub year: u32,
}

pub struct List {
    pub id: &'static str,
    pub title: &'static str,
    pub songs: &'static [usize],
}

pub static ARTISTS: &[Artist] = &[
    Artist {
        id: "UCmockNeonHarbour0000001",
        name: "Neon Harbour",
    },
    Artist {
        id: "UCmockJuniperStatic00002",
        name: "Juniper Static",
    },
    // Also a Plex fixture artist: one of its songs matches a Plex track (playlist merge tests).
    Artist {
        id: "UCmockAuroraLines0000003",
        name: "Aurora Lines",
    },
];

pub static ALBUMS: &[Album] = &[
    Album {
        id: "MPREb_mockTidalLights",
        title: "Tidal Lights",
        artist: 0,
        year: 2024,
    },
    Album {
        id: "MPREb_mockPaperSatell",
        title: "Paper Satellites",
        artist: 1,
        year: 2025,
    },
];

/// A video no list shows (so no `lengthText` anywhere, like a radio or queue entry), which
/// `/player` and the stream still serve: the app must learn its length from the stream.
pub static NOLEN: Song = Song {
    id: "ytm-nolen",
    title: "No Length Given",
    artist: 1,
    album: None,
    secs: 8,
};

/// A fixture song by video id, including [`NOLEN`].
fn song_by_id(vid: &str) -> Option<&'static Song> {
    SONGS.iter().chain(std::iter::once(&NOLEN)).find(|s| s.id == vid)
}

/// All fixture songs are 8 s long (they all stream `t03.m4a`), except where noted.
pub static SONGS: &[Song] = &[
    Song {
        id: "ytMockSong1",
        title: "Harbour Lights",
        artist: 0,
        album: Some(0),
        secs: 8,
    },
    Song {
        id: "ytMockSong2",
        title: "Undertow",
        artist: 0,
        album: Some(0),
        secs: 8,
    },
    Song {
        id: "ytMockSong3",
        title: "Saltwater Radio",
        artist: 0,
        album: Some(0),
        secs: 8,
    },
    Song {
        id: "ytMockSong4",
        title: "Lighthouse Keeper",
        artist: 0,
        album: Some(0),
        secs: 8,
    },
    Song {
        id: "ytMockSong5",
        title: "Paper Satellites",
        artist: 1,
        album: Some(1),
        secs: 8,
    },
    Song {
        id: "ytMockSong6",
        title: "Static Bloom",
        artist: 1,
        album: Some(1),
        secs: 8,
    },
    Song {
        id: "ytMockSong7",
        title: "Orbit Café",
        artist: 1,
        album: Some(1),
        secs: 8,
    },
    // Matches Plex "Aurora Lines - Neon Rain" (8 s) despite the suffix.
    Song {
        id: "ytMockSong8",
        title: "Neon Rain (Remastered)",
        artist: 2,
        album: None,
        secs: 8,
    },
    // Same title as a Plex song but 3:30 long: must not match.
    Song {
        id: "ytMockSong9",
        title: "Low Orbit",
        artist: 2,
        album: None,
        secs: 210,
    },
];

pub static PLAYLISTS: &[List] = &[
    List {
        id: "VLPLmockCoastalDrive",
        title: "Coastal Drive",
        songs: &[0, 4, 2, 7],
    },
    List {
        id: "VLPLmockLateNight",
        title: "Late Night Static",
        songs: &[5, 6, 1],
    },
];

/// A playlist of three pages. Not on Home; search finds it by its title.
pub static LONG: List = List {
    id: "VLPLmockLongWayRound",
    title: "The Long Way Round",
    songs: &[8, 0, 4, 7, 1, 5, 2, 6, 3],
};

/// Liked songs ("LM"), served by `FEmusic_liked_videos` and `VLLM`.
pub static LIKED: &[usize] = &[0, 1, 4, 5, 6, 7];

// ---------------------------------------------------------------------------------------------

/// Handle a request under `/youtubei/` or `/ytm/`. `None` = not ours.
pub fn route(
    st: &mut State,
    path: &str,
    body: &[u8],
    headers: &HashMap<String, String>,
    range: Option<&str>,
) -> Option<Resp> {
    let base = st.base_url.clone();
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    match segs.as_slice() {
        ["ytm", "art", rest] => {
            let (seed, size) = rest.split_once('=').unwrap_or((rest, "w120-h120"));
            let px = size
                .split('-')
                .next()
                .and_then(|w| w.trim_start_matches('w').parse::<u32>().ok())
                .unwrap_or(120)
                .clamp(8, 1200);
            Some(bytes_resp(
                200,
                "image/jpeg",
                art_jpeg(&format!("ytm/{seed}"), px, px),
                vec![],
            ))
        }
        ["ytm", "videoplayback", vid] => Some(stream(st, vid, range)),
        ["youtubei", "v1", ..] if st.ytm.server_error => Some(status(503)),
        ["youtubei", "v1", rest @ ..] => {
            let req: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let mut signed_in = signed_in(st, headers);
            if signed_in && st.ytm.signed_out_once > 0 {
                st.ytm.signed_out_once -= 1;
                signed_in = false;
            }
            let name = match rest {
                ["account", "account_menu"] => "account",
                ["visitor_id"] => "visitor",
                [one] => one,
                _ => "other",
            };
            let with_cookie = headers.contains_key("cookie");
            st.ytm.calls.push(match (with_cookie, signed_in) {
                (false, _) => name.to_string(),
                (true, true) => format!("{name} signed-in"),
                (true, false) => format!("{name} signed-out"),
            });
            let no_length = st.ytm.no_length.clone();
            let more_from = req
                .get("continuation")
                .and_then(Value::as_str)
                .and_then(|t| list_token(t)?.1.into());
            if more_from.zip(st.ytm.fail_more_from).is_some_and(|(off, bad)| off >= bad) {
                return Some(status(503));
            }
            let resp = match rest {
                ["browse"] => browse(&base, &req, signed_in),
                ["search"] => search(&base, &req, signed_in),
                ["next"] => next(&base, &req),
                ["player"] => return Some(player(st, &base, &req, headers)),
                ["account", "account_menu"] => account_menu(signed_in),
                ["visitor_id"] => Some(json!({})),
                _ => return Some(status(404)),
            };
            Some(match resp {
                Some(mut v) => {
                    strip_lengths(&mut v, &no_length);
                    json_resp(200, &with_context(v, signed_in))
                }
                None => json_resp(
                    400,
                    &json!({ "error": { "code": 400, "message": "Request contains an invalid argument.", "status": "INVALID_ARGUMENT" } }),
                ),
            })
        }
        _ => None,
    }
}

/// The request carries the accepted cookie and a well-formed SAPISIDHASH.
fn signed_in(st: &State, headers: &HashMap<String, String>) -> bool {
    let cookie = headers.get("cookie").map(String::as_str).unwrap_or("");
    let auth = headers
        .get("authorization")
        .map(String::as_str)
        .unwrap_or("");
    let has_cookie = cookie
        .split(';')
        .any(|kv| kv.trim() == "SAPISID=mock-sapisid");
    let hash_ok = auth
        .split_whitespace()
        .nth(1)
        .and_then(|h| h.split_once('_'))
        .is_some_and(|(ts, hex)| {
            ts.parse::<u64>().is_ok()
                && hex.len() == 40
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
        });
    has_cookie && auth.starts_with("SAPISIDHASH ") && hash_ok && !st.ytm.expired
}

/// Drop the length column of the rows of `ids` (they then have no `lengthText` anywhere).
fn strip_lengths(v: &mut Value, ids: &HashSet<String>) {
    if ids.is_empty() {
        return;
    }
    match v {
        Value::Object(m) => {
            let hit = m
                .get("playlistItemData")
                .and_then(|p| p.get("videoId"))
                .and_then(Value::as_str)
                .is_some_and(|id| ids.contains(id));
            if hit {
                m.remove("fixedColumns");
            }
            m.values_mut().for_each(|x| strip_lengths(x, ids));
        }
        Value::Array(a) => a.iter_mut().for_each(|x| strip_lengths(x, ids)),
        _ => {}
    }
}

fn with_context(mut v: Value, signed_in: bool) -> Value {
    v["responseContext"] = json!({
        "visitorData": VISITOR_DATA,
        "serviceTrackingParams": [{ "service": "GFEEDBACK", "params": [{ "key": "logged_in", "value": if signed_in { "1" } else { "0" } }] }],
    });
    v
}

fn runs(text: &str) -> Value {
    json!({ "runs": [{ "text": text }] })
}

fn thumb(base: &str, seed: &str, round: bool) -> Value {
    let crop = if round {
        "MUSIC_THUMBNAIL_CROP_CIRCLE"
    } else {
        "MUSIC_THUMBNAIL_CROP_UNSPECIFIED"
    };
    json!({ "musicThumbnailRenderer": {
        "thumbnail": { "thumbnails": [
            { "url": format!("{base}/ytm/art/{seed}=w60-h60-l90-rj"), "width": 60, "height": 60 },
            { "url": format!("{base}/ytm/art/{seed}=w226-h226-l90-rj"), "width": 226, "height": 226 },
        ] },
        "thumbnailCrop": crop,
    } })
}

fn browse_run(text: &str, id: &str, page: &str) -> Value {
    json!({ "text": text, "navigationEndpoint": { "browseEndpoint": { "browseId": id,
        "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": page } } } } })
}

fn duration(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// A song row (`musicResponsiveListItemRenderer`), as search, library, playlist and album pages
/// list them. Album pages leave out the artist and album runs, like the real ones.
fn song_row(base: &str, i: usize, album_page: bool) -> Value {
    let s = &SONGS[i];
    let a = &ARTISTS[s.artist];
    let mut second = vec![browse_run(a.name, a.id, "MUSIC_PAGE_TYPE_ARTIST")];
    if let Some(al) = s.album.map(|x| &ALBUMS[x]) {
        second.push(json!({ "text": " • " }));
        second.push(browse_run(al.title, al.id, "MUSIC_PAGE_TYPE_ALBUM"));
    }
    let mut flex = vec![
        json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
        "text": s.title,
        "navigationEndpoint": { "watchEndpoint": { "videoId": s.id,
            "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": "MUSIC_VIDEO_TYPE_ATV" } } } } }] } } }),
    ];
    if !album_page {
        flex.push(
            json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": second } } }),
        );
    }
    json!({ "musicResponsiveListItemRenderer": {
        "thumbnail": thumb(base, s.album.map(|x| ALBUMS[x].id).unwrap_or(s.id), false),
        "flexColumns": flex,
        "fixedColumns": [{ "musicResponsiveListItemFixedColumnRenderer": { "text": runs(&duration(s.secs)) } }],
        "playlistItemData": { "videoId": s.id },
    } })
}

/// A song's radio: the watch queue with the song first, then the others (no Related tab).
fn next(base: &str, req: &Value) -> Option<Value> {
    let first = song_by_id(req.get("videoId")?.as_str()?)?;
    let rows: Vec<Value> = std::iter::once(first)
        .chain(SONGS.iter().filter(|s| s.id != first.id))
        .map(|s| {
            let a = &ARTISTS[s.artist];
            let mut by = vec![browse_run(a.name, a.id, "MUSIC_PAGE_TYPE_ARTIST")];
            if let Some(al) = s.album.map(|x| &ALBUMS[x]) {
                by.push(json!({ "text": " • " }));
                by.push(browse_run(al.title, al.id, "MUSIC_PAGE_TYPE_ALBUM"));
            }
            json!({ "playlistPanelVideoRenderer": {
                "title": runs(s.title),
                "longBylineText": { "runs": by },
                "thumbnail": thumb(base, s.album.map(|x| ALBUMS[x].id).unwrap_or(s.id), false)["musicThumbnailRenderer"]["thumbnail"],
                "lengthText": runs(&duration(s.secs)),
                "videoId": s.id,
            } })
        })
        .collect();
    Some(json!({ "contents": { "singleColumnMusicWatchNextResultsRenderer": { "tabbedRenderer": { "watchNextTabbedResultsRenderer": { "tabs": [
        { "tabRenderer": { "title": "Up next", "content": { "musicQueueRenderer": { "content": { "playlistPanelRenderer": { "contents": rows } } } } } }
    ] } } } } }))
}

fn artist_row(base: &str, i: usize) -> Value {
    let a = &ARTISTS[i];
    json!({ "musicResponsiveListItemRenderer": {
        "thumbnail": thumb(base, a.id, true),
        "flexColumns": [
            { "musicResponsiveListItemFlexColumnRenderer": { "text": runs(a.name) } },
            { "musicResponsiveListItemFlexColumnRenderer": { "text": runs("Artist • 1.2M monthly audience") } },
        ],
        "navigationEndpoint": { "browseEndpoint": { "browseId": a.id,
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" } } } },
    } })
}

fn album_card(base: &str, i: usize) -> Value {
    let al = &ALBUMS[i];
    let a = &ARTISTS[al.artist];
    json!({ "musicTwoRowItemRenderer": {
        "thumbnailRenderer": thumb(base, al.id, false),
        "title": { "runs": [browse_run(al.title, al.id, "MUSIC_PAGE_TYPE_ALBUM")] },
        "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, browse_run(a.name, a.id, "MUSIC_PAGE_TYPE_ARTIST"), { "text": " • " }, { "text": al.year.to_string() }] },
        "navigationEndpoint": { "browseEndpoint": { "browseId": al.id,
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" } } } },
    } })
}

fn playlist_card(base: &str, p: &List) -> Value {
    json!({ "musicTwoRowItemRenderer": {
        "thumbnailRenderer": thumb(base, p.id, false),
        "title": { "runs": [browse_run(p.title, p.id, "MUSIC_PAGE_TYPE_PLAYLIST")] },
        "subtitle": runs(&format!("Playlist • Mock Listener • {} songs", p.songs.len())),
        "navigationEndpoint": { "browseEndpoint": { "browseId": p.id,
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_PLAYLIST" } } } },
    } })
}

fn carousel(title: &str, items: Vec<Value>) -> Value {
    json!({ "musicCarouselShelfRenderer": {
        "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": runs(title) } },
        "contents": items,
    } })
}

fn shelf(title: &str, items: Vec<Value>, continuation: Option<String>) -> Value {
    let mut v = json!({ "musicShelfRenderer": { "title": runs(title), "contents": items } });
    if let Some(c) = continuation {
        v["musicShelfRenderer"]["continuations"] =
            json!([{ "nextContinuationData": { "continuation": c } }]);
    }
    v
}

fn single_column(sections: Vec<Value>) -> Value {
    json!({ "contents": { "singleColumnBrowseResultsRenderer": { "tabs": [{ "tabRenderer": {
        "content": { "sectionListRenderer": { "contents": sections } } } }] } } })
}

/// Album and playlist pages: header in the tab, tracks in `secondaryContents`.
fn two_column(header: Value, shelf: Value) -> Value {
    json!({ "contents": { "twoColumnBrowseResultsRenderer": {
        "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [header] } } } }],
        "secondaryContents": { "sectionListRenderer": { "contents": [shelf] } },
    } } })
}

fn sign_in_prompt() -> Value {
    single_column(vec![
        json!({ "messageRenderer": { "text": runs("Sign in to see your library") } }),
    ])
}

/// The playlist and offset of a playlist page's continuation token (`list:<id>:<offset>`).
fn list_token(token: &str) -> Option<(&'static List, usize)> {
    let (id, off) = token.strip_prefix("list:")?.rsplit_once(':')?;
    let p = PLAYLISTS.iter().chain([&LONG]).find(|p| p.id == id)?;
    Some((p, off.parse().ok()?))
}

/// The songs of `p` from `off` on, one page of them, ending in the token of the next page as the
/// real list does (a `continuationItemRenderer` after the last row).
fn list_page(base: &str, p: &List, off: usize) -> Vec<Value> {
    let mut rows: Vec<Value> = p.songs.iter().skip(off).take(PAGE).map(|&i| song_row(base, i, false)).collect();
    if off + PAGE < p.songs.len() {
        rows.push(json!({ "continuationItemRenderer": { "trigger": "CONTINUATION_TRIGGER_ON_ITEM_SHOWN", "continuationEndpoint": {
            "continuationCommand": { "token": format!("list:{}:{}", p.id, off + PAGE), "request": "CONTINUATION_REQUEST_TYPE_BROWSE" } } } }));
    }
    rows
}

fn browse(base: &str, req: &Value, signed_in: bool) -> Option<Value> {
    if let Some(token) = req.get("continuation").and_then(Value::as_str) {
        if let Some((p, off)) = list_token(token) {
            return Some(json!({ "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": list_page(base, p, off) } }] }));
        }
        if token.starts_with("related:") {
            let cards = PLAYLISTS.iter().map(|p| playlist_card(base, p)).collect();
            return Some(json!({ "continuationContents": { "sectionListContinuation": { "contents": [carousel("Related playlists", cards)] } } }));
        }
        // Liked songs: token = "liked:<offset>".
        let off: usize = token.strip_prefix("liked:")?.parse().ok()?;
        if !signed_in {
            return Some(json!({}));
        }
        let rows: Vec<Value> = LIKED
            .iter()
            .skip(off)
            .take(PAGE)
            .map(|&i| song_row(base, i, false))
            .collect();
        let mut cont = json!({ "musicShelfContinuation": { "contents": rows } });
        if off + PAGE < LIKED.len() {
            cont["musicShelfContinuation"]["continuations"] = json!([{ "nextContinuationData": { "continuation": format!("liked:{}", off + PAGE) } }]);
        }
        return Some(json!({ "continuationContents": cont }));
    }
    let id = req.get("browseId")?.as_str()?;
    Some(match id {
        "FEmusic_home" => single_column(vec![
            carousel(
                "Quick picks",
                (0..SONGS.len()).map(|i| song_row(base, i, false)).collect(),
            ),
            carousel(
                "Albums for you",
                (0..ALBUMS.len()).map(|i| album_card(base, i)).collect(),
            ),
            carousel(
                "Featured playlists",
                PLAYLISTS.iter().map(|p| playlist_card(base, p)).collect(),
            ),
        ]),
        "FEmusic_liked_videos" | "VLLM" if signed_in => {
            let rows = LIKED
                .iter()
                .take(PAGE)
                .map(|&i| song_row(base, i, false))
                .collect();
            single_column(vec![
                json!({ "itemSectionRenderer": { "contents": [shelf("Liked songs", rows, Some(format!("liked:{PAGE}")))] } }),
            ])
        }
        "FEmusic_liked_albums" if signed_in => single_column(vec![
            json!({ "gridRenderer": { "items": (0..ALBUMS.len()).map(|i| album_card(base, i)).collect::<Vec<_>>() } }),
        ]),
        "FEmusic_library_corpus_track_artists" if signed_in => single_column(vec![shelf(
            "Artists",
            (0..ARTISTS.len()).map(|i| artist_row(base, i)).collect(),
            None,
        )]),
        "FEmusic_liked_playlists" if signed_in => {
            // The real grid starts with a "New playlist" tile that links nowhere.
            let mut items = vec![
                json!({ "musicTwoRowItemRenderer": { "title": runs("New playlist"), "navigationEndpoint": { "createPlaylistEndpoint": {} } } }),
            ];
            items.extend(PLAYLISTS.iter().map(|p| playlist_card(base, p)));
            single_column(vec![json!({ "gridRenderer": { "items": items } })])
        }
        "FEmusic_liked_videos"
        | "VLLM"
        | "FEmusic_liked_albums"
        | "FEmusic_library_corpus_track_artists"
        | "FEmusic_liked_playlists" => sign_in_prompt(),
        id if id.starts_with("MPREb_") => {
            let (ai, al) = ALBUMS.iter().enumerate().find(|(_, a)| a.id == id)?;
            let a = &ARTISTS[al.artist];
            let rows = SONGS
                .iter()
                .enumerate()
                .filter(|(_, s)| s.album == Some(ai))
                .map(|(i, _)| song_row(base, i, true))
                .collect();
            let header = json!({ "musicResponsiveHeaderRenderer": {
                "thumbnail": thumb(base, al.id, false),
                "title": runs(al.title),
                "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": al.year.to_string() }] },
                "straplineTextOne": { "runs": [browse_run(a.name, a.id, "MUSIC_PAGE_TYPE_ARTIST")] },
                "description": { "musicDescriptionShelfRenderer": { "description": runs(&format!("{} by {}, a mock album.", al.title, a.name)) } },
            } });
            two_column(header, shelf("", rows, None))
        }
        id if id.starts_with("VL") => {
            let p = PLAYLISTS.iter().chain([&LONG]).find(|p| p.id == id)?;
            let header = json!({ "musicResponsiveHeaderRenderer": {
                "thumbnail": thumb(base, p.id, false),
                "title": runs(p.title),
                "subtitle": runs("Playlist • 2026"),
                "straplineTextOne": runs(ACCOUNT_NAME),
            } });
            let mut v = two_column(
                header,
                json!({ "musicPlaylistShelfRenderer": { "contents": list_page(base, p, 0) } }),
            );
            // Every real playlist page has this token too, whether or not there are more songs.
            // It leads to a "Related playlists" carousel.
            v["contents"]["twoColumnBrowseResultsRenderer"]["secondaryContents"]["sectionListRenderer"]["continuations"] =
                json!([{ "nextContinuationData": { "continuation": format!("related:{}", p.id) } }]);
            v
        }
        id if id.starts_with("UC") => {
            let (ai, a) = ARTISTS.iter().enumerate().find(|(_, a)| a.id == id)?;
            let songs = SONGS
                .iter()
                .enumerate()
                .filter(|(_, s)| s.artist == ai)
                .map(|(i, _)| song_row(base, i, false))
                .collect();
            let albums: Vec<Value> = ALBUMS
                .iter()
                .enumerate()
                .filter(|(_, al)| al.artist == ai)
                .map(|(i, _)| album_card(base, i))
                .collect();
            let mut v = single_column(vec![
                shelf("Top songs", songs, None),
                carousel("Albums", albums),
            ]);
            v["header"] = json!({ "musicImmersiveHeaderRenderer": {
                "title": runs(a.name),
                "description": runs(&format!("{} is a mock artist for Plexdio's tests.", a.name)),
                "thumbnail": thumb(base, a.id, true),
            } });
            v
        }
        _ => return None,
    })
}

fn search(base: &str, req: &Value, _signed_in: bool) -> Option<Value> {
    let q = req.get("query")?.as_str()?.to_lowercase();
    let hit = |s: &str| !q.is_empty() && s.to_lowercase().contains(&q);
    let songs: Vec<Value> = SONGS
        .iter()
        .enumerate()
        .filter(|(_, s)| hit(s.title) || hit(ARTISTS[s.artist].name))
        .map(|(i, _)| song_row(base, i, false))
        .collect();
    let albums: Vec<Value> = ALBUMS
        .iter()
        .enumerate()
        .filter(|(_, a)| hit(a.title) || hit(ARTISTS[a.artist].name))
        .map(|(i, _)| album_card(base, i))
        .collect();
    let artists: Vec<Value> = ARTISTS
        .iter()
        .enumerate()
        .filter(|(_, a)| hit(a.name))
        .map(|(i, _)| artist_row(base, i))
        .collect();
    let lists: Vec<Value> = [&LONG].into_iter().filter(|p| hit(p.title)).map(|p| playlist_card(base, p)).collect();
    let mut sections = Vec::new();
    for (title, items) in [("Songs", songs), ("Albums", albums), ("Artists", artists), ("Playlists", lists)] {
        if !items.is_empty() {
            sections.push(shelf(title, items, None));
        }
    }
    Some(
        json!({ "contents": { "tabbedSearchResultsRenderer": { "tabs": [{ "tabRenderer": { "title": "YT Music", "selected": true,
        "content": { "sectionListRenderer": { "contents": sections } } } }] } } }),
    )
}

fn account_menu(signed_in: bool) -> Option<Value> {
    if !signed_in {
        return Some(json!({ "actions": [] }));
    }
    Some(
        json!({ "actions": [{ "openPopupAction": { "popup": { "multiPageMenuRenderer": { "header": { "activeAccountHeaderRenderer": {
        "accountName": runs(ACCOUNT_NAME),
        "channelHandle": runs("@mocklistener"),
    } } } } } }] }),
    )
}

fn player(st: &mut State, base: &str, req: &Value, headers: &HashMap<String, String>) -> Resp {
    let vid = req
        .get("videoId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let client = req
        .pointer("/context/client/clientName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    *st.ytm.player_calls.entry(vid.clone()).or_default() += 1;
    let playability = |status: &str, reason: &str| {
        json_resp(
            200,
            &with_context(
                json!({ "playabilityStatus": { "status": status, "reason": reason } }),
                false,
            ),
        )
    };
    if !headers.contains_key("x-goog-visitor-id") {
        return playability("LOGIN_REQUIRED", "Sign in to confirm you’re not a bot");
    }
    if st.ytm.dead_clients.contains(&client) {
        return playability("UNPLAYABLE", "This content isn’t available.");
    }
    let Some(song) = song_by_id(&vid) else {
        return playability("ERROR", "This video is unavailable");
    };
    if st.ytm.bad_videos.contains(&vid) {
        return playability("ERROR", "This video is unavailable");
    }
    let len = audio_by_name("t03.m4a").map(|a| a.bytes.len()).unwrap_or(0);
    let mut formats = vec![
        json!({ "itag": 251, "url": format!("{base}/ytm/videoplayback/{vid}?itag=251"), "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 140000, "contentLength": "9999", "audioQuality": "AUDIO_QUALITY_MEDIUM" }),
    ];
    if !st.ytm.no_140.contains(&vid) {
        formats.push(json!({ "itag": 140, "url": format!("{base}/ytm/videoplayback/{vid}?itag=140&expire=1"), "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
            "bitrate": 130000, "contentLength": len.to_string(), "approxDurationMs": (song.secs * 1000).to_string(), "audioQuality": "AUDIO_QUALITY_MEDIUM" }));
        // The low tier (real YouTube: HE-AAC, ~48 kb/s; here the same file, told apart by itag).
        formats.push(json!({ "itag": 139, "url": format!("{base}/ytm/videoplayback/{vid}?itag=139&expire=1"), "mimeType": "audio/mp4; codecs=\"mp4a.40.5\"",
            "bitrate": 48000, "contentLength": len.to_string(), "approxDurationMs": (song.secs * 1000).to_string(), "audioQuality": "AUDIO_QUALITY_LOW" }));
    }
    json_resp(
        200,
        &with_context(
            json!({
                "playabilityStatus": { "status": "OK" },
                "streamingData": { "adaptiveFormats": formats },
                "videoDetails": { "videoId": vid, "title": song.title, "author": ARTISTS[song.artist].name, "lengthSeconds": song.secs.to_string() },
            }),
            false,
        ),
    )
}

fn stream(st: &mut State, vid: &str, range: Option<&str>) -> Resp {
    *st.ytm.stream_calls.entry(vid.to_string()).or_default() += 1;
    if st.ytm.forbidden_streams > 0 {
        st.ytm.forbidden_streams -= 1;
        return status(403);
    }
    if song_by_id(vid).is_none() {
        return status(404);
    }
    let bytes = audio_by_name("t03.m4a").map(|a| a.bytes).unwrap_or(&[]);
    super::serve_bytes(bytes, "audio/mp4", range)
}
