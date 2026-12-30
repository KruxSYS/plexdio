//! YouTube Music entities inside the app's library model.
//!
//! Plex rating keys are positive, so YouTube songs, albums, artists and playlists get **negative**
//! ids (a hash of their YouTube id). They are stored as ordinary [`Track`]/[`Album`]/[`Artist`]/
//! [`Playlist`] values in [`ExtCatalog`], which `LibraryModel` falls back to for ids below zero:
//! that is what lets a YouTube song sit in the same queue, track table and playlist page as a
//! Plex one. A song's `part_key` is `yt:<videoId>`.
//!
//! [`CatalogDb`] keeps what was seen (pages and songs) in `ytm.sqlite` in the cache folder, so
//! pages open instantly and a restored queue still knows its YouTube songs. "Clear cache" in
//! Settings deletes it with the rest of the cache.

use super::{Card, Item, Kind, Page, Song};
use crate::library_model::{sort_key, Album, Artist, Id, Playlist, Track};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

/// Prefix of a YouTube song's `part_key`.
pub const PART_PREFIX: &str = "yt:";
/// The signed-in user's liked songs, shown as a playlist.
pub const LIKED: &str = "VLLM";

/// Is this one of ours (a YouTube id) rather than a Plex rating key?
pub fn is_yt(id: Id) -> bool {
    id < 0
}

pub(crate) fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The negative id of a YouTube id (`videoId`, `MPREb_…`, `UC…`, `VL…`). Stable across runs.
pub fn raw_id(yt: &str) -> Id {
    -((fnv(yt) >> 2) as i64) - 1
}

/// The video id of a YouTube song track.
pub fn video_id(t: &Track) -> Option<&str> {
    t.part_key.as_deref()?.strip_prefix(PART_PREFIX)
}

/// The audio source of a YouTube track: resolved when opened, cached as `<id>_yt-<videoId>.m4a`
/// (the leading id lets the cache index show it as cached, like Plex tracks).
pub fn source(t: &Track) -> Option<crate::audio::source::SourceSpec> {
    let vid = video_id(t)?;
    Some(crate::audio::source::SourceSpec::YouTube {
        video_id: vid.to_string(),
        key: format!("{}_yt-{vid}.m4a", t.id),
    })
}

/// One entry of a YouTube page, as the UI shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Song(Id),
    Album(Id),
    Artist(Id),
    Playlist(Id),
}

#[derive(Debug, Clone, Default)]
pub struct SectionView {
    pub title: String,
    pub entries: Vec<Entry>,
}

impl SectionView {
    pub fn songs(&self) -> Vec<Id> {
        self.entries
            .iter()
            .filter_map(|e| {
                if let Entry::Song(id) = e {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect()
    }
}

/// A YouTube page mapped to ids.
#[derive(Debug, Clone, Default)]
pub struct PageView {
    pub sections: Vec<SectionView>,
    pub continuation: Option<String>,
}

impl PageView {
    pub fn songs(&self) -> Vec<Id> {
        self.sections.iter().flat_map(|s| s.songs()).collect()
    }
}

/// YouTube entities, keyed by their negative ids.
#[derive(Debug, Default, Clone)]
pub struct ExtCatalog {
    /// Negative id → YouTube id.
    pub yt: HashMap<Id, String>,
    pub tracks: HashMap<Id, Track>,
    pub albums: HashMap<Id, Album>,
    pub artists: HashMap<Id, Artist>,
    pub playlists: HashMap<Id, Playlist>,
    /// Album → its songs in order (once the album page was loaded).
    pub album_tracks: HashMap<Id, Vec<Id>>,
    /// Artist → album ids, and top songs (once the artist page was loaded).
    pub artist_albums: HashMap<Id, Vec<Id>>,
    pub artist_songs: HashMap<Id, Vec<Id>>,
}

impl ExtCatalog {
    /// The id of a YouTube id, registering it. On the (astronomically rare) hash collision with
    /// a different YouTube id, a salted hash is used instead.
    pub fn id(&mut self, yt: &str) -> Id {
        let mut id = raw_id(yt);
        let mut salt = 0u32;
        loop {
            match self.yt.get(&id) {
                None => {
                    self.yt.insert(id, yt.to_string());
                    return id;
                }
                Some(s) if s == yt => return id,
                Some(_) => {
                    salt += 1;
                    id = raw_id(&format!("{yt}#{salt}"));
                }
            }
        }
    }

    /// The id of a linked artist, creating a bare entry (name only) when it is new, so the
    /// artist can be opened; its page fills in the rest.
    fn link_artist(&mut self, link: &super::Link) -> Option<Id> {
        let yt = link.id.as_deref()?;
        let id = self.id(yt);
        if !self.artists.contains_key(&id) && !link.name.is_empty() {
            self.artists.insert(
                id,
                Artist {
                    id,
                    title: Arc::from(link.name.as_str()),
                    sort_key: Arc::from(sort_key(&link.name).as_str()),
                    thumb: None,
                    genre: None,
                    summary: None,
                    added_at: 0,
                },
            );
        }
        Some(id)
    }

    pub fn yt_id(&self, id: Id) -> Option<&str> {
        self.yt.get(&id).map(String::as_str)
    }

    /// Add (or refresh) a song. Details already known (album, year, position) are kept when the
    /// new row lacks them.
    pub fn add_song(&mut self, s: &Song) -> Id {
        let id = self.id(&s.video_id);
        let album_id = s
            .album
            .as_ref()
            .and_then(|a| a.id.as_deref())
            .map(|a| self.id(a));
        let artist_id = s.artists.iter().find_map(|a| self.link_artist(a));
        let artist = s.artist_line();
        let old = self.tracks.get(&id);
        let track = Track {
            id,
            album_id: album_id.or(old.map(|t| t.album_id)).unwrap_or(0),
            artist_id: artist_id.or(old.map(|t| t.artist_id)).unwrap_or(0),
            title: Arc::from(s.title.as_str()),
            album: s
                .album
                .as_ref()
                .map(|a| Arc::from(a.name.as_str()))
                .or_else(|| old.map(|t| t.album.clone()))
                .unwrap_or_else(|| Arc::from("")),
            artist: if artist.is_empty() {
                old.map(|t| t.artist.clone())
                    .unwrap_or_else(|| Arc::from(""))
            } else {
                Arc::from(artist.as_str())
            },
            track_artist: None,
            index: old.map(|t| t.index).unwrap_or(0),
            disc: 1,
            year: old.map(|t| t.year).unwrap_or(0),
            duration_ms: if s.duration_ms > 0 {
                s.duration_ms
            } else {
                old.map(|t| t.duration_ms).unwrap_or(0)
            },
            part_key: Some(Arc::from(format!("{PART_PREFIX}{}", s.video_id).as_str())),
            codec: Some(Arc::from("aac")),
            container: Some(Arc::from("mp4")),
            thumb: s
                .thumb
                .as_deref()
                .map(Arc::from)
                .or_else(|| old.and_then(|t| t.thumb.clone())),
            genre: None,
            view_count: 0,
            last_viewed_at: 0,
            user_rating: 0.0,
            gain: None,
            album_gain: None,
            added_at: 0,
            bitrate_kbps: 128,
        };
        self.tracks.insert(id, track);
        id
    }

    fn add_card(&mut self, c: &Card) -> Entry {
        let id = self.id(&c.browse_id);
        let thumb = c.thumb.as_deref().map(Arc::from);
        match c.kind {
            Kind::Album => {
                let artist_id = c
                    .artist
                    .as_ref()
                    .and_then(|a| self.link_artist(a))
                    .unwrap_or(0);
                let old = self.albums.get(&id);
                let album = Album {
                    id,
                    artist_id,
                    title: Arc::from(c.title.as_str()),
                    artist: c
                        .artist
                        .as_ref()
                        .map(|a| Arc::from(a.name.as_str()))
                        .or_else(|| old.map(|a| a.artist.clone()))
                        .unwrap_or_else(|| Arc::from("")),
                    year: c.year.or(old.map(|a| a.year)).unwrap_or(0),
                    thumb: thumb.or_else(|| old.and_then(|a| a.thumb.clone())),
                    genre: None,
                    leaf_count: old.map(|a| a.leaf_count).unwrap_or(0),
                    added_at: 0,
                    summary: old.and_then(|a| a.summary.clone()),
                };
                self.albums.insert(id, album);
                Entry::Album(id)
            }
            Kind::Artist => {
                let old = self.artists.get(&id);
                let artist = Artist {
                    id,
                    title: Arc::from(c.title.as_str()),
                    sort_key: Arc::from(sort_key(&c.title).as_str()),
                    thumb: thumb.or_else(|| old.and_then(|a| a.thumb.clone())),
                    genre: None,
                    summary: old.and_then(|a| a.summary.clone()),
                    added_at: 0,
                };
                self.artists.insert(id, artist);
                Entry::Artist(id)
            }
            Kind::Playlist => {
                let old = self.playlists.get(&id);
                let playlist = Playlist {
                    id,
                    title: Arc::from(c.title.as_str()),
                    smart: true,
                    leaf_count: old.map(|p| p.leaf_count).unwrap_or(0),
                    duration_ms: old.map(|p| p.duration_ms).unwrap_or(0),
                    composite: thumb.or_else(|| old.and_then(|p| p.composite.clone())),
                    items: old.map(|p| p.items.clone()).unwrap_or_default(),
                    item_ids: old.map(|p| p.item_ids.clone()).unwrap_or_default(),
                };
                self.playlists.insert(id, playlist);
                Entry::Playlist(id)
            }
        }
    }

    fn entries(&mut self, page: &Page) -> Vec<SectionView> {
        let mut out = Vec::new();
        for s in &page.sections {
            let mut entries = Vec::new();
            for item in &s.items {
                entries.push(match item {
                    Item::Song(song) => Entry::Song(self.add_song(song)),
                    Item::Card(card) => self.add_card(card),
                });
            }
            out.push(SectionView {
                title: s.title.clone(),
                entries,
            });
        }
        out
    }

    /// Take in a page fetched for `key` (a browse id, `FEmusic_…`, or a search key). Album,
    /// artist and playlist pages also fill in that entity.
    pub fn ingest(&mut self, key: &str, page: &Page) -> PageView {
        let sections = self.entries(page);
        let songs: Vec<Id> = sections.iter().flat_map(|s| s.songs()).collect();
        let h = page.header.as_ref();
        if key.starts_with("MPRE") {
            let id = self.id(key);
            let artist_id = h
                .and_then(|h| h.artist.as_ref())
                .and_then(|a| self.link_artist(a))
                .unwrap_or(0);
            let year = h.and_then(|h| h.year).unwrap_or(0);
            let album_title = h.map(|h| h.title.clone()).unwrap_or_default();
            let artist_name = h
                .and_then(|h| h.artist.as_ref())
                .map(|a| a.name.clone())
                .unwrap_or_default();
            let thumb = h.and_then(|h| h.thumb.as_deref()).map(Arc::from);
            let old = self.albums.get(&id);
            let album = Album {
                id,
                artist_id: if artist_id != 0 {
                    artist_id
                } else {
                    old.map(|a| a.artist_id).unwrap_or(0)
                },
                title: Arc::from(album_title.as_str()),
                artist: Arc::from(artist_name.as_str()),
                year,
                thumb: thumb.clone().or_else(|| old.and_then(|a| a.thumb.clone())),
                genre: None,
                leaf_count: songs.len() as u32,
                added_at: 0,
                summary: h
                    .and_then(|h| h.description.clone())
                    .map(String::into_boxed_str),
            };
            let album_thumb = album.thumb.clone();
            self.albums.insert(id, album);
            // Album pages list bare titles: give each song the album, its artist, year and cover.
            for (i, tid) in songs.iter().enumerate() {
                if let Some(t) = self.tracks.get_mut(tid) {
                    t.album_id = id;
                    t.album = Arc::from(album_title.as_str());
                    if t.artist.is_empty() {
                        t.artist = Arc::from(artist_name.as_str());
                    }
                    if t.artist_id == 0 {
                        t.artist_id = artist_id;
                    }
                    t.year = year;
                    t.index = (i + 1) as u16;
                    if t.thumb.is_none() {
                        t.thumb = album_thumb.clone();
                    }
                }
            }
            self.album_tracks.insert(id, songs);
        } else if key.starts_with("UC") {
            let id = self.id(key);
            let name = h.map(|h| h.title.clone()).unwrap_or_default();
            let old = self.artists.get(&id);
            let artist = Artist {
                id,
                title: Arc::from(
                    if name.is_empty() {
                        old.map(|a| a.title.to_string()).unwrap_or_default()
                    } else {
                        name.clone()
                    }
                    .as_str(),
                ),
                sort_key: Arc::from(sort_key(&name).as_str()),
                thumb: h
                    .and_then(|h| h.thumb.as_deref())
                    .map(Arc::from)
                    .or_else(|| old.and_then(|a| a.thumb.clone())),
                genre: None,
                summary: h
                    .and_then(|h| h.description.clone())
                    .map(String::into_boxed_str),
                added_at: 0,
            };
            self.artists.insert(id, artist);
            let albums: Vec<Id> = sections
                .iter()
                .flat_map(|s| s.entries.iter())
                .filter_map(|e| {
                    if let Entry::Album(a) = e {
                        Some(*a)
                    } else {
                        None
                    }
                })
                .collect();
            for a in &albums {
                if let Some(al) = self.albums.get_mut(a) {
                    if al.artist_id == 0 {
                        al.artist_id = id;
                        al.artist = Arc::from(name.as_str());
                    }
                }
            }
            self.artist_albums.insert(id, albums);
            self.artist_songs.insert(id, songs);
        } else if key.starts_with("VL") || key == "FEmusic_liked_videos" {
            let key = if key == "FEmusic_liked_videos" {
                LIKED
            } else {
                key
            };
            let id = self.id(key);
            let title = match (key, h) {
                (LIKED, _) => "Liked songs".to_string(),
                (_, Some(h)) => h.title.clone(),
                _ => self
                    .playlists
                    .get(&id)
                    .map(|p| p.title.to_string())
                    .unwrap_or_default(),
            };
            let composite = h
                .and_then(|h| h.thumb.as_deref())
                .map(Arc::from)
                .or_else(|| self.playlists.get(&id).and_then(|p| p.composite.clone()));
            let duration_ms = songs
                .iter()
                .filter_map(|t| self.tracks.get(t))
                .map(|t| t.duration_ms as u64)
                .sum();
            self.playlists.insert(
                id,
                Playlist {
                    id,
                    title: Arc::from(title.as_str()),
                    smart: true,
                    leaf_count: songs.len() as u32,
                    duration_ms,
                    composite,
                    item_ids: vec![None; songs.len()],
                    items: songs,
                },
            );
        }
        PageView {
            sections,
            continuation: page.continuation.clone(),
        }
    }

    /// Append a continuation page to a playlist (liked songs) and return the new songs.
    pub fn extend_playlist(&mut self, key: &str, page: &Page) -> Vec<Id> {
        let more: Vec<Id> = page.songs().map(|s| self.add_song(s)).collect();
        let id = self.id(if key == "FEmusic_liked_videos" {
            LIKED
        } else {
            key
        });
        let added: u64 = more
            .iter()
            .filter_map(|t| self.tracks.get(t))
            .map(|t| t.duration_ms as u64)
            .sum();
        if let Some(p) = self.playlists.get_mut(&id) {
            p.items.extend(&more);
            p.item_ids.resize(p.items.len(), None);
            p.leaf_count = p.items.len() as u32;
            p.duration_ms += added;
        }
        more
    }

    /// Every artwork URL of the catalog.
    pub fn thumbs(&self) -> std::collections::HashSet<String> {
        let t = self.tracks.values().filter_map(|t| t.thumb.as_deref());
        let a = self.albums.values().filter_map(|a| a.thumb.as_deref());
        let r = self.artists.values().filter_map(|a| a.thumb.as_deref());
        let p = self
            .playlists
            .values()
            .filter_map(|p| p.composite.as_deref());
        t.chain(a).chain(r).chain(p).map(str::to_string).collect()
    }

    /// Drop everything (the feature was turned off or the user signed out).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

// ---------------------------------------------------------------------------------------------

/// `ytm.sqlite` in the cache folder: pages and songs seen, so they show at once and survive a
/// restart. Purely a cache: deleting it loses nothing that can't be fetched again.
pub struct CatalogDb {
    conn: Connection,
}

/// Songs kept at most (newest first).
const MAX_SONGS: i64 = 20_000;

impl CatalogDb {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        // Wait for another connection's write instead of failing (and, in `clear`, silently
        // leaving the rows): like the library database.
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS pages (key TEXT PRIMARY KEY, json TEXT NOT NULL, at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS songs (video_id TEXT PRIMARY KEY, json TEXT NOT NULL, at INTEGER NOT NULL);",
        )?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::open(Path::new(":memory:"))
    }

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    pub fn save_page(&self, key: &str, page: &Page) {
        let Ok(json) = serde_json::to_string(page) else {
            return;
        };
        let _ = self.conn.execute(
            "INSERT OR REPLACE INTO pages (key, json, at) VALUES (?1, ?2, ?3)",
            params![key, json, Self::now()],
        );
        self.save_songs(page.songs());
    }

    pub fn save_songs<'a>(&self, songs: impl Iterator<Item = &'a Song>) {
        let now = Self::now();
        let Ok(tx) = self.conn.unchecked_transaction() else {
            return;
        };
        for s in songs {
            if let Ok(json) = serde_json::to_string(s) {
                let _ = tx.execute(
                    "INSERT OR REPLACE INTO songs (video_id, json, at) VALUES (?1, ?2, ?3)",
                    params![s.video_id, json, now],
                );
            }
        }
        let _ = tx.commit();
    }

    /// A stored page and when it was fetched (unix seconds).
    pub fn page(&self, key: &str) -> Option<(Page, i64)> {
        let row: (String, i64) = self
            .conn
            .query_row("SELECT json, at FROM pages WHERE key = ?1", [key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .ok()??;
        serde_json::from_str(&row.0).ok().map(|p| (p, row.1))
    }

    /// Every stored song, oldest first (so newer details win when they are added in order).
    pub fn songs(&self) -> Vec<Song> {
        let Ok(mut st) = self.conn.prepare("SELECT json FROM songs ORDER BY at") else {
            return Vec::new();
        };
        st.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.filter_map(|r| r.ok())
                    .filter_map(|j| serde_json::from_str(&j).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Drop the oldest songs beyond the cap.
    pub fn trim(&self) {
        let _ = self.conn.execute("DELETE FROM songs WHERE video_id NOT IN (SELECT video_id FROM songs ORDER BY at DESC LIMIT ?1)", [MAX_SONGS]);
    }

    pub fn clear(&self) {
        if let Err(e) = self.conn.execute_batch("BEGIN IMMEDIATE; DELETE FROM pages; DELETE FROM songs; COMMIT;") {
            log::warn!("could not clear the YouTube page cache: {e}");
            let _ = self.conn.execute_batch("ROLLBACK;");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ytm::{Header, Link, Section};

    fn song(v: &str, title: &str) -> Song {
        Song {
            video_id: v.into(),
            title: title.into(),
            artists: vec![Link {
                name: "A".into(),
                id: Some("UCa".into()),
            }],
            album: None,
            duration_ms: 8000,
            thumb: None,
        }
    }

    #[test]
    fn ids_are_negative_stable_and_distinct() {
        let mut c = ExtCatalog::default();
        let a = c.id("dQw4w9WgXcQ");
        assert!(a < 0 && is_yt(a));
        assert_eq!(a, raw_id("dQw4w9WgXcQ"));
        assert_eq!(c.id("dQw4w9WgXcQ"), a);
        assert_ne!(c.id("MPREb_x"), a);
        assert_eq!(c.yt_id(a), Some("dQw4w9WgXcQ"));
    }

    #[test]
    fn collisions_get_a_salted_id() {
        let mut c = ExtCatalog::default();
        // Pretend another id already owns the hash.
        let taken = raw_id("victim");
        c.yt.insert(taken, "someone-else".into());
        let id = c.id("victim");
        assert_ne!(id, taken);
        assert!(id < 0);
        assert_eq!(c.id("victim"), id);
    }

    #[test]
    fn album_pages_fill_in_their_songs() {
        let mut c = ExtCatalog::default();
        let page = Page {
            header: Some(Header {
                title: "Tidal Lights".into(),
                year: Some(2024),
                artist: Some(Link {
                    name: "Neon Harbour".into(),
                    id: Some("UCn".into()),
                }),
                ..Default::default()
            }),
            sections: vec![Section {
                title: String::new(),
                items: vec![
                    Item::Song(Song {
                        artists: vec![],
                        ..song("v1", "One")
                    }),
                    Item::Song(Song {
                        artists: vec![],
                        ..song("v2", "Two")
                    }),
                ],
            }],
            continuation: None,
        };
        let view = c.ingest("MPREb_t", &page);
        let ids = view.songs();
        let album_id = c.id("MPREb_t");
        let album = c.albums[&album_id].clone();
        assert_eq!(
            (album.title.as_ref(), album.year, album.leaf_count),
            ("Tidal Lights", 2024, 2)
        );
        let t = &c.tracks[&ids[1]];
        assert_eq!(
            (t.album.as_ref(), t.artist.as_ref(), t.index, t.album_id),
            ("Tidal Lights", "Neon Harbour", 2, album.id)
        );
        // The linked artist can be opened before its page was loaded.
        assert_eq!(c.artists[&album.artist_id].title.as_ref(), "Neon Harbour");
        assert_eq!(video_id(t), Some("v2"));
        assert_eq!(c.album_tracks[&album.id], ids);
    }

    #[test]
    fn liked_songs_become_a_read_only_playlist_that_grows() {
        let mut c = ExtCatalog::default();
        let p1 = Page {
            sections: vec![Section {
                title: "Liked".into(),
                items: vec![Item::Song(song("a", "A"))],
            }],
            ..Default::default()
        };
        c.ingest("FEmusic_liked_videos", &p1);
        let p2 = Page {
            sections: vec![Section {
                title: String::new(),
                items: vec![Item::Song(song("b", "B"))],
            }],
            ..Default::default()
        };
        c.extend_playlist("FEmusic_liked_videos", &p2);
        let liked = &c.playlists[&raw_id(LIKED)];
        assert!(liked.smart);
        assert_eq!(liked.items.len(), 2);
        assert_eq!(liked.duration_ms, 16_000);
    }

    #[test]
    fn db_round_trip_and_clear() {
        let db = CatalogDb::open_in_memory().unwrap();
        let page = Page {
            sections: vec![Section {
                title: "S".into(),
                items: vec![Item::Song(song("a", "A"))],
            }],
            ..Default::default()
        };
        db.save_page("FEmusic_home", &page);
        assert_eq!(db.page("FEmusic_home").unwrap().0, page);
        assert_eq!(db.songs().len(), 1);
        db.trim();
        db.clear();
        assert!(db.page("FEmusic_home").is_none() && db.songs().is_empty());
    }
}
