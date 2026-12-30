//! InnerTube JSON → [`Page`].
//!
//! YouTube moves renderers around often (in 2026 search results moved from `musicShelfRenderer`
//! into `itemSectionRenderer`), so instead of fixed paths this walks the whole response: every
//! shelf-like renderer starts a section, and every list row or two-row tile inside it becomes an
//! item. Unknown renderers are walked through, not rejected.

use super::{parse_duration, Card, Header, Item, Kind, Link, Page, Section, Song};
use serde_json::Value;

/// Renderers that hold a titled list of items.
const SHELVES: &[&str] = &[
    "musicCarouselShelfRenderer",
    "musicShelfRenderer",
    "musicPlaylistShelfRenderer",
    "gridRenderer",
    "musicCardShelfRenderer",
    "musicShelfContinuation",
    "gridContinuation",
    "musicPlaylistShelfContinuation",
];

/// Page headers, parsed separately by [`header`].
const HEADERS: &[&str] = &[
    "musicResponsiveHeaderRenderer",
    "musicImmersiveHeaderRenderer",
    "musicVisualHeaderRenderer",
    "musicDetailHeaderRenderer",
    "musicEditablePlaylistDetailHeaderRenderer",
];

/// Never worth walking into.
const SKIP: &[&str] = &[
    "menu",
    "responseContext",
    "chipCloudRenderer",
    "continuations",
    "frameworkUpdates",
    "microformat",
    "overlay",
    "thumbnailOverlay",
    "buttons",
    "background",
];

pub fn page(v: &Value) -> Page {
    let mut sections = Vec::new();
    walk(v, &mut sections, None);
    sections.retain(|s: &Section| !s.items.is_empty());
    // Search results (2026) come as one untitled `itemSectionRenderer` per item: one list, not
    // dozens of one-item sections.
    let mut merged: Vec<Section> = Vec::with_capacity(sections.len());
    for s in sections {
        match merged.last_mut() {
            Some(last) if last.title.is_empty() && s.title.is_empty() => last.items.extend(s.items),
            _ => merged.push(s),
        }
    }
    let mut sections = merged;
    // The top result's songs don't repeat its artist ("Song • 2:20"): it is the card's.
    for s in sections.iter_mut().filter(|s| s.title == "Top result") {
        let artist = s.items.iter().find_map(|i| match i {
            Item::Card(c) if c.kind == Kind::Artist => Some(Link {
                name: c.title.clone(),
                id: Some(c.browse_id.clone()),
            }),
            _ => None,
        });
        if let Some(a) = artist {
            for i in s.items.iter_mut() {
                if let Item::Song(song) = i {
                    if song.artists.is_empty() {
                        song.artists.push(a.clone());
                    }
                }
            }
        }
    }
    Page {
        header: header(v),
        sections,
        continuation: continuation(v),
    }
}

fn walk(v: &Value, out: &mut Vec<Section>, cur: Option<usize>) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let k = k.as_str();
                if SKIP.contains(&k) || HEADERS.contains(&k) {
                    continue;
                }
                if SHELVES.contains(&k) {
                    // The card shelf's own title is the top result's name.
                    let title = if k == "musicCardShelfRenderer" {
                        "Top result".to_string()
                    } else {
                        shelf_title(child)
                    };
                    out.push(Section {
                        title,
                        items: Vec::new(),
                    });
                    let idx = out.len() - 1;
                    if k == "musicCardShelfRenderer" {
                        // The "Top result" card is the shelf itself.
                        if let Some(card) = card_from(child, child.get("title")) {
                            out[idx].items.push(Item::Card(card));
                        }
                    }
                    walk(child, out, Some(idx));
                    continue;
                }
                let item = match k {
                    "musicResponsiveListItemRenderer" => list_item(child),
                    "musicTwoRowItemRenderer" => two_row(child),
                    "playlistPanelVideoRenderer" => panel_video(child).map(Item::Song),
                    _ => {
                        walk(child, out, cur);
                        continue;
                    }
                };
                if let Some(item) = item {
                    let idx = match cur {
                        Some(i) => i,
                        None => {
                            out.push(Section::default());
                            out.len() - 1
                        }
                    };
                    out[idx].items.push(item);
                }
            }
        }
        Value::Array(list) => {
            for x in list {
                walk(x, out, cur);
            }
        }
        _ => {}
    }
}

/// `runs[].text` joined, or `simpleText`.
pub fn text(v: Option<&Value>) -> String {
    let Some(v) = v else { return String::new() };
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return s.to_string();
    }
    v.get("runs")
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default()
}

fn runs(v: Option<&Value>) -> &[Value] {
    v.and_then(|v| v.get("runs"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn shelf_title(v: &Value) -> String {
    for path in [
        "/header/musicCarouselShelfBasicHeaderRenderer/title",
        "/title",
        "/header/gridHeaderRenderer/title",
        "/header/musicSideAlignedItemRenderer/startItems/0/musicSortFilterButtonRenderer/title",
    ] {
        if let Some(t) = v.pointer(path) {
            let s = text(Some(t));
            if !s.is_empty() {
                return s;
            }
        }
    }
    if v.get("header").is_some() && v.get("contents").is_some() && v.get("title").is_none() {
        return String::new();
    }
    String::new()
}

/// Browse id and page type of a `navigationEndpoint`.
fn browse(v: Option<&Value>) -> Option<(String, String)> {
    let b = v?.get("browseEndpoint")?;
    let id = b.get("browseId")?.as_str()?.to_string();
    let page = b
        .pointer("/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some((id, page))
}

fn kind_of(id: &str, page_type: &str) -> Option<Kind> {
    match page_type {
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => Some(Kind::Album),
        "MUSIC_PAGE_TYPE_ARTIST"
        | "MUSIC_PAGE_TYPE_USER_CHANNEL"
        | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST" => Some(Kind::Artist),
        "MUSIC_PAGE_TYPE_PLAYLIST" => Some(Kind::Playlist),
        _ if id.starts_with("MPRE") => Some(Kind::Album),
        _ if id.starts_with("UC") => Some(Kind::Artist),
        _ if id.starts_with("VL") => Some(Kind::Playlist),
        _ => None,
    }
}

/// The largest thumbnail anywhere under `v`.
pub fn thumb(v: &Value) -> Option<String> {
    fn find<'a>(v: &'a Value, best: &mut Option<(u64, &'a str)>) {
        match v {
            Value::Object(m) => {
                if let Some(list) = m.get("thumbnails").and_then(Value::as_array) {
                    for t in list {
                        if let Some(url) = t.get("url").and_then(Value::as_str) {
                            let w = t.get("width").and_then(Value::as_u64).unwrap_or(0);
                            if best.is_none_or(|(bw, _)| w > bw) {
                                *best = Some((w, url));
                            }
                        }
                    }
                    return;
                }
                for (k, x) in m {
                    if k != "menu" {
                        find(x, best);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| find(x, best)),
            _ => {}
        }
    }
    let mut best = None;
    for key in ["thumbnail", "thumbnailRenderer", "foregroundThumbnail"] {
        if let Some(t) = v.get(key) {
            find(t, &mut best);
        }
    }
    best.map(|(_, u)| normalise_thumb(u))
}

/// Protocol-relative URLs get `https:`.
fn normalise_thumb(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url.to_string()
    }
}

fn year_in(s: &str) -> Option<i32> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|p| p.len() == 4)
        .filter_map(|p| p.parse::<i32>().ok())
        .find(|y| (1900..=2100).contains(y))
}

/// Artist, album and duration out of the runs of a row's secondary columns.
fn song_details(cols: &[&Value], song: &mut Song) {
    for col in cols {
        for r in runs(Some(col)) {
            let t = r.get("text").and_then(Value::as_str).unwrap_or("").trim();
            match browse(r.get("navigationEndpoint")) {
                Some((id, page)) => match kind_of(&id, &page) {
                    Some(Kind::Album) => {
                        song.album = Some(Link {
                            name: t.to_string(),
                            id: Some(id),
                        })
                    }
                    Some(Kind::Artist) => song.artists.push(Link {
                        name: t.to_string(),
                        id: Some(id),
                    }),
                    _ => {}
                },
                None => {
                    if let Some(ms) = parse_duration(t) {
                        song.duration_ms = ms;
                    }
                }
            }
        }
    }
}

fn list_item(v: &Value) -> Option<Item> {
    let cols: Vec<&Value> = v
        .get("flexColumns")
        .and_then(Value::as_array)
        .map(|c| {
            c.iter()
                .filter_map(|c| {
                    c.get("musicResponsiveListItemFlexColumnRenderer")
                        .and_then(|r| r.get("text"))
                })
                .collect()
        })
        .unwrap_or_default();
    let title = text(cols.first().copied());
    // A row that links to a page is an album/artist/playlist entry.
    if let Some((id, page)) = browse(v.get("navigationEndpoint")) {
        let kind = kind_of(&id, &page)?;
        let subtitle = cols
            .iter()
            .skip(1)
            .map(|c| text(Some(c)))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" • ");
        return Some(Item::Card(Card {
            kind,
            year: year_in(&subtitle),
            artist: cols
                .iter()
                .skip(1)
                .flat_map(|c| runs(Some(c)))
                .find_map(|r| {
                    let (id, page) = browse(r.get("navigationEndpoint"))?;
                    let name = r.get("text")?.as_str()?.to_string();
                    (kind_of(&id, &page) == Some(Kind::Artist))
                        .then_some(Link { name, id: Some(id) })
                }),
            browse_id: id,
            title,
            subtitle,
            thumb: thumb(v),
        }));
    }
    // Podcast episodes are not music: leave them out.
    if cols
        .get(1)
        .and_then(|c| c.pointer("/runs/0/text"))
        .and_then(Value::as_str)
        == Some("Episode")
    {
        return None;
    }
    let video_id = v
        .pointer("/playlistItemData/videoId")
        .or_else(|| cols.first().and_then(|c| c.pointer("/runs/0/navigationEndpoint/watchEndpoint/videoId")))
        .or_else(|| v.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
        .and_then(Value::as_str)?
        .to_string();
    let mut song = Song {
        video_id,
        title,
        thumb: thumb(v),
        ..Default::default()
    };
    song_details(&cols[1.min(cols.len())..], &mut song);
    if song.duration_ms == 0 {
        if let Some(fixed) = v.get("fixedColumns").and_then(Value::as_array) {
            for c in fixed {
                if let Some(ms) = parse_duration(&text(
                    c.pointer("/musicResponsiveListItemFixedColumnRenderer/text"),
                )) {
                    song.duration_ms = ms;
                }
            }
        }
    }
    Some(Item::Song(song))
}

/// A card from a title (with its browse endpoint in the runs or on the item) and a subtitle.
fn card_from(v: &Value, title: Option<&Value>) -> Option<Card> {
    let (id, page) = browse(v.get("navigationEndpoint"))
        .or_else(|| browse(v.pointer("/onTap")))
        .or_else(|| {
            runs(title)
                .iter()
                .find_map(|r| browse(r.get("navigationEndpoint")))
        })?;
    let kind = kind_of(&id, &page)?;
    let subtitle = text(v.get("subtitle"));
    let artist = runs(v.get("subtitle")).iter().find_map(|r| {
        let (id, page) = browse(r.get("navigationEndpoint"))?;
        let name = r.get("text")?.as_str()?.to_string();
        (kind_of(&id, &page) == Some(Kind::Artist)).then_some(Link { name, id: Some(id) })
    });
    Some(Card {
        kind,
        year: year_in(&subtitle),
        artist,
        browse_id: id,
        title: text(title),
        subtitle,
        thumb: thumb(v),
    })
}

fn two_row(v: &Value) -> Option<Item> {
    if let Some(vid) = v
        .pointer("/navigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)
    {
        let mut song = Song {
            video_id: vid.to_string(),
            title: text(v.get("title")),
            thumb: thumb(v),
            ..Default::default()
        };
        if let Some(sub) = v.get("subtitle") {
            song_details(&[sub], &mut song);
        }
        return Some(Item::Song(song));
    }
    card_from(v, v.get("title")).map(Item::Card)
}

/// A row of a watch queue (`next`).
fn panel_video(v: &Value) -> Option<Song> {
    let mut song = Song {
        video_id: v.get("videoId")?.as_str()?.to_string(),
        title: text(v.get("title")),
        duration_ms: parse_duration(&text(v.get("lengthText"))).unwrap_or(0),
        thumb: thumb(v),
        ..Default::default()
    };
    if let Some(by) = v.get("longBylineText") {
        song_details(&[by], &mut song);
    }
    Some(song)
}

/// A song's radio from a `next` response: the watch queue (the song first, then what YouTube
/// would play after it, without repeats) and the browse id of the Related tab (`MPTRt_…`), whose
/// page has "You might also like", "Recommended playlists", "Similar artists"…
pub fn radio(v: &Value) -> (Vec<Song>, Option<String>) {
    let mut seen = std::collections::HashSet::new();
    let songs = page(v)
        .songs()
        .filter(|s| seen.insert(s.video_id.clone()))
        .cloned()
        .collect();
    (songs, related_id(v))
}

fn related_id(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => map.iter().find_map(|(k, c)| match c {
            Value::String(s) if k == "browseId" && s.starts_with("MPTR") => Some(s.clone()),
            _ => related_id(c),
        }),
        Value::Array(list) => list.iter().find_map(related_id),
        _ => None,
    }
}

fn find_key<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    match v {
        Value::Object(m) => {
            for k in keys {
                if let Some(x) = m.get(*k) {
                    return Some(x);
                }
            }
            m.iter()
                .filter(|(k, _)| k.as_str() != "responseContext")
                .find_map(|(_, x)| find_key(x, keys))
        }
        Value::Array(a) => a.iter().find_map(|x| find_key(x, keys)),
        _ => None,
    }
}

fn header(v: &Value) -> Option<Header> {
    let h = find_key(v, HEADERS)?;
    let subtitle = text(h.get("subtitle"));
    let description = h
        .pointer("/description/musicDescriptionShelfRenderer/description")
        .map(|d| text(Some(d)))
        .or_else(|| h.get("description").map(|d| text(Some(d))))
        .or_else(|| {
            find_key(v, &["musicDescriptionShelfRenderer"]).map(|d| text(d.get("description")))
        })
        .filter(|s| !s.is_empty());
    let artist = runs(h.get("straplineTextOne")).first().map(|r| Link {
        name: r
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        id: browse(r.get("navigationEndpoint")).map(|(id, _)| id),
    });
    Some(Header {
        title: text(h.get("title")),
        year: year_in(&subtitle),
        subtitle,
        artist,
        description,
        thumb: thumb(h),
    })
}

/// The next-page token of a long list, in either of the two shapes YouTube uses. The token of
/// the page itself (`sectionListRenderer`) is not one: it leads to more shelves, such as "Related
/// playlists", and playlist pages have it even when there are no more songs.
fn continuation(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => map.iter().find_map(|(k, child)| match k.as_str() {
            "nextContinuationData" | "continuationCommand" => {
                let token = child.get("continuation").or_else(|| child.get("token"))?;
                token.as_str().map(str::to_string)
            }
            "sectionListRenderer" | "sectionListContinuation" => continuation(child.get("contents")?),
            _ => continuation(child),
        }),
        Value::Array(a) => a.iter().find_map(continuation),
        _ => None,
    }
}

pub fn visitor_data(v: &Value) -> Option<String> {
    v.pointer("/responseContext/visitorData")
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> Value {
        let path = format!(
            "{}/tests/fixtures/ytm/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn only_a_song_lists_own_token_continues_it() {
        // Shapes of real playlist pages (December 2026), without their rows.
        let next = json!({ "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "SONGS" } } } });
        let related = json!([{ "nextContinuationData": { "continuation": "RELATED" } }]);
        let first = |contents: Value| json!({ "contents": { "twoColumnBrowseResultsRenderer": { "secondaryContents": { "sectionListRenderer": {
            "contents": [{ "musicPlaylistShelfRenderer": { "contents": contents } }], "continuations": related } } } } });
        assert_eq!(page(&first(json!([{}, next]))).continuation.as_deref(), Some("SONGS"));
        assert_eq!(page(&first(json!([{}]))).continuation, None, "a playlist of one page");
        let more = json!({ "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": [{}, next] } }] });
        assert_eq!(page(&more).continuation.as_deref(), Some("SONGS"));
        let shelf = json!({ "continuationContents": { "musicShelfContinuation": { "contents": [], "continuations": [{ "nextContinuationData": { "continuation": "LIKED" } }] } } });
        assert_eq!(page(&shelf).continuation.as_deref(), Some("LIKED"));
        let shelves = json!({ "continuationContents": { "sectionListContinuation": { "contents": [], "continuations": related } } });
        assert_eq!(page(&shelves).continuation, None);
    }

    #[test]
    fn radio_is_the_watch_queue_and_the_related_tab() {
        let (songs, related) = radio(&fixture("next"));
        assert!(songs.len() >= 3, "{songs:?}");
        assert!(songs.iter().all(|s| !s.video_id.is_empty() && !s.title.is_empty()));
        assert!(songs.iter().any(|s| !s.artists.is_empty()));
        assert!(related.is_some_and(|r| r.starts_with("MPTR")));
    }

    #[test]
    fn live_flat_search_is_one_list_after_the_top_result() {
        // December 2026: one untitled itemSectionRenderer per result (the "bones" search).
        let p = page(&fixture("search_bones"));
        let titles: Vec<&str> = p.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Top result", ""], "not one section per item");
        assert!(p.sections[1].items.len() >= 20);
        assert!(
            p.songs().all(|s| !s.title.contains("Interview with")),
            "podcast episodes are left out"
        );
        assert!(p.cards().any(|c| c.kind == Kind::Playlist));
        // The top result's songs get its artist.
        let top_songs: Vec<_> = p.sections[0]
            .items
            .iter()
            .filter_map(|i| if let Item::Song(s) = i { Some(s) } else { None })
            .collect();
        assert!(
            !top_songs.is_empty() && top_songs.iter().all(|s| s.artist_line() == "Bones"),
            "{top_songs:?}"
        );
    }

    #[test]
    fn live_search_songs() {
        let p = page(&fixture("search_songs"));
        let s = p.songs().next().unwrap();
        assert_eq!(s.video_id, "JhulBGMA7G4");
        assert_eq!(s.title, "Harder, Better, Faster, Stronger");
        assert_eq!(s.artist_line(), "Daft Punk");
        assert_eq!(s.album.as_ref().unwrap().name, "Discovery");
        assert!(s
            .album
            .as_ref()
            .unwrap()
            .id
            .as_deref()
            .unwrap()
            .starts_with("MPREb"));
        assert_eq!(s.duration_ms, 227_000);
        assert!(s.thumb.as_deref().unwrap().starts_with("https://"));
    }

    #[test]
    fn live_search_all_has_top_result_and_sections() {
        let p = page(&fixture("search_all"));
        let top = p.cards().next().unwrap();
        assert_eq!((top.kind, top.title.as_str()), (Kind::Artist, "Daft Punk"));
        assert!(p.songs().count() >= 3);
        assert!(p.cards().any(|c| c.kind == Kind::Album));
    }

    #[test]
    fn live_home_has_titled_shelves() {
        let p = page(&fixture("home"));
        assert!(
            p.sections.len() >= 2,
            "{:?}",
            p.sections.iter().map(|s| &s.title).collect::<Vec<_>>()
        );
        assert!(p.sections.iter().all(|s| !s.title.is_empty()));
        assert!(p.songs().count() > 0 && p.cards().any(|c| c.kind == Kind::Playlist));
    }

    #[test]
    fn live_album_page() {
        let p = page(&fixture("album"));
        let h = p.header.as_ref().unwrap();
        assert!(!h.title.is_empty());
        assert!(h.year.is_some(), "{h:?}");
        assert!(h.thumb.is_some());
        let first = p.sections[0]
            .items
            .iter()
            .find_map(|i| if let Item::Song(s) = i { Some(s) } else { None })
            .unwrap();
        assert_eq!(first.title, "Give Life Back to Music");
        assert_eq!(first.duration_ms, 276_000);
    }

    #[test]
    fn live_artist_and_playlist_pages() {
        let a = page(&fixture("artist"));
        assert_eq!(a.header.as_ref().unwrap().title, "Daft Punk");
        assert!(a.songs().count() > 0);
        assert!(a.cards().any(|c| c.kind == Kind::Album));
        let p = page(&fixture("playlist"));
        assert!(!p.header.as_ref().unwrap().title.is_empty());
        let songs: Vec<_> = p.songs().collect();
        assert!(
            !songs.is_empty()
                && songs
                    .iter()
                    .all(|s| !s.artists.is_empty() && s.duration_ms > 0)
        );
    }

    #[test]
    fn live_context_has_a_visitor_id() {
        assert!(visitor_data(&fixture("home")).is_some());
    }
}
