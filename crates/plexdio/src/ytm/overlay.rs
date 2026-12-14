//! YouTube Music songs inside Plex playlists.
//!
//! A Plex playlist can only hold Plex tracks. A YouTube song added to one is first matched to a
//! Plex track ([`super::matcher`]); when there is no sure match it is kept here, on this device,
//! in `playlist_overlay.json` (config folder): per server and Plex playlist, the song and where it
//! goes. The playlist page shows the two merged.
//!
//! Where an entry goes is stored as *anchors*: the `playlistItemID`s of the Plex entries before
//! it, nearest first. It sits right after the first anchor that still exists, so it survives
//! Plex entries being removed or the playlist being re-synced; with no anchors it is at the
//! start, and when none of its anchors exist any more it goes to the end.
//!
//! The file is written atomically (temp file + rename) and a missing or unreadable file is an
//! empty overlay (an unreadable one is kept as `playlist_overlay.json.bad`).

use super::Song;
use crate::library_model::{Id, LibraryModel, Playlist};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Anchors kept per entry.
pub const MAX_ANCHORS: usize = 20;
const VERSION: u32 = 1;

/// A YouTube song in a Plex playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// What the song is (enough to show and play it without fetching anything).
    pub song: Song,
    /// `playlistItemID`s of the Plex entries before it, nearest first; empty = at the start.
    #[serde(default)]
    pub after: Vec<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    version: u32,
    /// Server id → Plex playlist id → entries in order.
    #[serde(default)]
    servers: BTreeMap<String, BTreeMap<String, Vec<Entry>>>,
}

/// The overlay file, in memory.
#[derive(Debug)]
pub struct Overlay {
    path: PathBuf,
    file: File,
}

/// The file's usual place.
pub fn default_path() -> PathBuf {
    crate::paths::config_dir().join("playlist_overlay.json")
}

impl Overlay {
    /// Read the file; missing means empty, unreadable is set aside as `.bad` and also empty.
    pub fn load(path: &Path) -> Self {
        let file = match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<File>(&bytes) {
                Ok(f) => f,
                Err(e) => {
                    log::warn!(
                        "playlist overlay {} is unreadable ({e}); starting empty",
                        path.display()
                    );
                    let _ = std::fs::rename(path, path.with_extension("json.bad"));
                    File::default()
                }
            },
            Err(_) => File::default(),
        };
        Self {
            path: path.to_path_buf(),
            file,
        }
    }

    /// Write the file: a temp file next to it, then a rename over it.
    pub fn save(&mut self) -> std::io::Result<()> {
        self.file.version = VERSION;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&self.file).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &self.path)
    }

    pub fn entries(&self, server: &str, playlist: Id) -> &[Entry] {
        self.file
            .servers
            .get(server)
            .and_then(|m| m.get(&playlist.to_string()))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Replace a playlist's entries (none: the playlist is dropped from the file).
    pub fn set(&mut self, server: &str, playlist: Id, entries: Vec<Entry>) {
        let m = self.file.servers.entry(server.to_string()).or_default();
        if entries.is_empty() {
            m.remove(&playlist.to_string());
        } else {
            m.insert(playlist.to_string(), entries);
        }
        if m.is_empty() {
            self.file.servers.remove(server);
        }
    }

    /// Every song in this server's overlay (to put them in the catalog).
    pub fn songs(&self, server: &str) -> Vec<&Song> {
        self.file
            .servers
            .get(server)
            .map(|m| m.values().flatten().map(|e| &e.song).collect())
            .unwrap_or_default()
    }
}

/// One row of a merged playlist page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// Position in the Plex playlist's `items`.
    Plex(usize),
    /// Index into the overlay entries.
    Yt(usize),
}

/// The anchors for an entry at the end of a playlist.
pub fn anchors_at_end(item_ids: &[Option<i64>]) -> Vec<i64> {
    item_ids
        .iter()
        .rev()
        .flatten()
        .take(MAX_ANCHORS)
        .copied()
        .collect()
}

/// Plex positions and overlay entries in playlist order.
pub fn merged(item_ids: &[Option<i64>], entries: &[Entry]) -> Vec<Row> {
    enum At {
        Start,
        After(usize),
        End,
    }
    let pos_of = |item: i64| item_ids.iter().position(|i| *i == Some(item));
    let at: Vec<At> = entries
        .iter()
        .map(|e| {
            if e.after.is_empty() {
                At::Start
            } else {
                e.after
                    .iter()
                    .find_map(|a| pos_of(*a))
                    .map_or(At::End, At::After)
            }
        })
        .collect();
    let mut out = Vec::with_capacity(item_ids.len() + entries.len());
    out.extend(
        at.iter()
            .enumerate()
            .filter(|(_, a)| matches!(a, At::Start))
            .map(|(j, _)| Row::Yt(j)),
    );
    for i in 0..item_ids.len() {
        out.push(Row::Plex(i));
        out.extend(
            at.iter()
                .enumerate()
                .filter(|(_, a)| matches!(a, At::After(p) if *p == i))
                .map(|(j, _)| Row::Yt(j)),
        );
    }
    out.extend(
        at.iter()
            .enumerate()
            .filter(|(_, a)| matches!(a, At::End))
            .map(|(j, _)| Row::Yt(j)),
    );
    out
}

/// The merged rows the page shows: Plex entries whose track is in the library, and overlay
/// entries whose song is in the catalog (none while YouTube Music is off).
pub fn visible(lib: &LibraryModel, p: &Playlist, entries: &[Entry]) -> Vec<Row> {
    merged(&p.item_ids_padded(), entries)
        .into_iter()
        .filter(|r| match *r {
            Row::Plex(i) => p.items.get(i).is_some_and(|t| lib.track(*t).is_some()),
            Row::Yt(j) => lib.track(track_id(&entries[j])).is_some(),
        })
        .collect()
}

/// The track id of an entry's song.
pub fn track_id(e: &Entry) -> Id {
    super::catalog::raw_id(&e.song.video_id)
}

/// The track ids of rows, in order.
pub fn row_ids(p: &Playlist, entries: &[Entry], rows: &[Row]) -> Vec<Id> {
    rows.iter()
        .map(|r| match *r {
            Row::Plex(i) => p.items[i],
            Row::Yt(j) => track_id(&entries[j]),
        })
        .collect()
}

/// The entries again, in the order and at the places `order` shows them (after a move).
pub fn reanchor(order: &[Row], item_ids: &[Option<i64>], entries: &[Entry]) -> Vec<Entry> {
    let mut before: Vec<i64> = Vec::new();
    let mut out = Vec::with_capacity(entries.len());
    for r in order {
        match *r {
            Row::Plex(i) => {
                if let Some(Some(id)) = item_ids.get(i) {
                    before.insert(0, *id);
                    before.truncate(MAX_ANCHORS);
                }
            }
            Row::Yt(j) => out.push(Entry {
                song: entries[j].song.clone(),
                after: before.clone(),
            }),
        }
    }
    // Entries not shown (their song is not in the catalog) keep their place.
    for (j, e) in entries.iter().enumerate() {
        if !order.contains(&Row::Yt(j)) {
            out.push(e.clone());
        }
    }
    out
}

impl Playlist {
    /// `item_ids`, as long as `items` (missing ids are `None`).
    pub fn item_ids_padded(&self) -> Vec<Option<i64>> {
        let mut v = self.item_ids.clone();
        v.resize(self.items.len(), None);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(v: &str, after: &[i64]) -> Entry {
        Entry {
            song: Song {
                video_id: v.into(),
                title: v.into(),
                duration_ms: 8000,
                ..Default::default()
            },
            after: after.to_vec(),
        }
    }

    #[test]
    fn entries_sit_after_their_anchor_at_the_start_or_the_end() {
        let ids = [Some(100), Some(101), Some(102)];
        let entries = [
            e("a", &[101, 100]),
            e("b", &[]),
            e("c", &[999]),
            e("d", &[101]),
        ];
        assert_eq!(
            merged(&ids, &entries),
            [
                Row::Yt(1),
                Row::Plex(0),
                Row::Plex(1),
                Row::Yt(0),
                Row::Yt(3),
                Row::Plex(2),
                Row::Yt(2)
            ]
        );
    }

    #[test]
    fn a_removed_anchor_falls_back_to_the_one_before() {
        // 101 was removed on the server: "a" follows 100 now.
        let ids = [Some(100), Some(102)];
        assert_eq!(
            merged(&ids, &[e("a", &[101, 100])]),
            [Row::Plex(0), Row::Yt(0), Row::Plex(1)]
        );
        // Every anchor gone: at the end.
        assert_eq!(
            merged(&ids, &[e("a", &[101])]),
            [Row::Plex(0), Row::Plex(1), Row::Yt(0)]
        );
    }

    #[test]
    fn reanchoring_follows_the_shown_order() {
        let ids = [Some(100), Some(101)];
        let entries = [e("a", &[100]), e("b", &[101, 100])];
        // Show: b, 100, 101, a
        let order = [Row::Yt(1), Row::Plex(0), Row::Plex(1), Row::Yt(0)];
        let again = reanchor(&order, &ids, &entries);
        assert_eq!(again[0].song.video_id, "b");
        assert!(again[0].after.is_empty());
        assert_eq!(again[1].after, [101, 100]);
        assert_eq!(
            merged(&ids, &again),
            [Row::Yt(0), Row::Plex(0), Row::Plex(1), Row::Yt(1)]
        );
    }

    #[test]
    fn the_file_round_trips_atomically_and_survives_corruption() {
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let dir = std::env::temp_dir().join(format!("plexdio-overlay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("playlist_overlay.json");
        let mut o = Overlay::load(&path);
        assert!(o.entries("srv", 5).is_empty(), "a missing file is empty");
        o.set("srv", 5, vec![e("a", &[1])]);
        o.save().unwrap();
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temp file was renamed"
        );
        let back = Overlay::load(&path);
        assert_eq!(back.entries("srv", 5), [e("a", &[1])]);
        assert_eq!(back.songs("srv").len(), 1);
        std::fs::write(&path, b"{ not json").unwrap();
        let bad = Overlay::load(&path);
        assert!(bad.entries("srv", 5).is_empty());
        assert!(
            path.with_extension("json.bad").exists(),
            "the unreadable file is kept aside"
        );
        let mut o = bad;
        o.set("srv", 5, Vec::new());
        o.save().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
