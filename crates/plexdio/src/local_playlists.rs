//! Playlists kept only on this device, mixing Plex tracks and YouTube Music songs.
//!
//! They live in `local_playlists.json` in the config folder, never on the Plex server or
//! YouTube. An entry holds enough to show and play the song without asking anyone: a Plex track
//! by server and rating key, a YouTube song as its [`Song`].
//!
//! [`Store`] is the file in memory. Every edit is saved at once (temp file, then a rename over
//! the old one); when that fails the edit is undone, so what is shown is always what is saved.
//! An unreadable file is set aside as `local_playlists.json.bad`. A file this version must not
//! touch (written by a newer Plexdio, or unreadable for now) locks the store: nothing is written.
//!
//! [`View`] is what the open library can show of one playlist. Songs that can't be shown stay in
//! the file at their place ([`Hidden`] says why); edits work on the visible rows and leave the
//! hidden entries alone.

use crate::library_model::{Id, LibraryModel, Playlist};
use crate::ytm::Song;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const VERSION: u64 = 1;
/// Local playlist ids start here: Plex rating keys are far smaller, YouTube ids are negative.
const LOCAL_BASE: Id = 1 << 62;

/// Is this the id of a playlist on this device?
pub fn is_local(id: Id) -> bool {
    id >= LOCAL_BASE
}

/// The id a playlist has inside the app: a hash of its stored id, so it is the same in every run
/// (download marks and the open page refer to it).
pub fn runtime_id(stored: &str) -> Id {
    LOCAL_BASE | (crate::ytm::catalog::fnv(stored) & (LOCAL_BASE as u64 - 1)) as Id
}

/// A Plex track in a local playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlexRef {
    /// Server id (`machineIdentifier`).
    pub server: String,
    /// Section key of the library it was added from.
    #[serde(default)]
    pub library: String,
    /// Rating key.
    pub key: Id,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_ms: u32,
}

/// One song of a local playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum Entry {
    Plex(PlexRef),
    YouTube(Song),
}

impl Entry {
    /// The same song, whatever its details say.
    pub fn same_song(&self, other: &Entry) -> bool {
        match (self, other) {
            (Entry::Plex(a), Entry::Plex(b)) => a.key == b.key && a.server == b.server,
            (Entry::YouTube(a), Entry::YouTube(b)) => a.video_id == b.video_id,
            _ => false,
        }
    }
}

/// A playlist as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalPlaylist {
    /// A UUID; [`runtime_id`] of it is the id used in the app.
    pub id: String,
    pub title: String,
    /// Unix seconds.
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub entries: Vec<Entry>,
}

impl LocalPlaylist {
    /// How many of `entries` are in the playlist already.
    pub fn dupes(&self, entries: &[Entry]) -> usize {
        entries.iter().filter(|e| self.contains(e)).count()
    }

    pub fn contains(&self, e: &Entry) -> bool {
        self.entries.iter().any(|x| x.same_song(e))
    }

    /// Remove the entries at these positions.
    fn remove(&mut self, positions: &[usize]) {
        let mut i = 0;
        self.entries.retain(|_| {
            i += 1;
            !positions.contains(&(i - 1))
        });
    }

    /// Move the visible row `from` to row `to`; `rows` are the visible rows' positions. Only
    /// those positions change hands, so a hidden entry stays exactly where it is.
    fn move_row(&mut self, rows: &[usize], from: usize, to: usize) {
        if from >= rows.len() || to >= rows.len() || rows.iter().any(|&r| r >= self.entries.len()) {
            return;
        }
        let mut order: Vec<Entry> = rows.iter().map(|&r| self.entries[r].clone()).collect();
        let moved = order.remove(from);
        order.insert(to, moved);
        for (&r, e) in rows.iter().zip(order) {
            self.entries[r] = e;
        }
    }
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u64,
    playlists: &'a [LocalPlaylist],
}

#[derive(Deserialize)]
struct FileIn {
    #[serde(default)]
    playlists: Vec<LocalPlaylist>,
}

/// The playlist file, in memory.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    playlists: Vec<LocalPlaylist>,
    /// Why nothing may be written, when that is so.
    locked: Option<String>,
    /// What went wrong reading the file, for the user.
    notice: Option<String>,
}

/// The file's usual place.
pub fn default_path() -> PathBuf {
    crate::paths::config_dir().join("local_playlists.json")
}

impl Store {
    /// Read the file; missing means no playlists yet.
    pub fn load(path: &Path) -> Self {
        let mut s = Self { path: path.to_path_buf(), playlists: Vec::new(), locked: None, notice: None };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return s,
            Err(e) => {
                s.lock(format!("The playlists on this device can't be read ({e})."));
                return s;
            }
        };
        let parsed = serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| e.to_string());
        let version = parsed.as_ref().ok().and_then(|v| v.get("version")?.as_u64());
        if version.is_some_and(|v| v > VERSION) {
            s.lock("The playlists on this device were saved by a newer version of Plexdio. Update Plexdio to use them.".into());
            return s;
        }
        let file = match (parsed, version) {
            (Ok(v), Some(VERSION)) => serde_json::from_value::<FileIn>(v).map_err(|e| e.to_string()),
            (Ok(_), _) => Err("no known version".into()),
            (Err(e), _) => Err(e),
        };
        match file {
            Ok(f) => {
                s.playlists = f.playlists;
                if s.fix_ids() {
                    let _ = s.save();
                }
            }
            Err(e) => s.set_aside(&e),
        }
        s
    }

    fn lock(&mut self, why: String) {
        log::warn!("{}: {why}", self.path.display());
        self.notice = Some(why.clone());
        self.locked = Some(why);
    }

    /// Move an unreadable file out of the way, never over an earlier one.
    fn set_aside(&mut self, error: &str) {
        log::warn!("{} is unreadable: {error}", self.path.display());
        let bad = (1..)
            .map(|n| self.path.with_extension(if n == 1 { "json.bad".to_string() } else { format!("json.bad{n}") }))
            .find(|p| !p.exists())
            .expect("a free file name");
        match std::fs::rename(&self.path, &bad) {
            Ok(()) => {
                let name = bad.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.notice = Some(format!("The playlists on this device could not be read. The file was kept as {name} in Plexdio's config folder."));
            }
            Err(e) => self.lock(format!("The playlists on this device could not be read, and the damaged file could not be set aside ({e}).")),
        }
    }

    /// Give playlists without an id of their own (a hand-edited file) a new one.
    fn fix_ids(&mut self) -> bool {
        let mut seen = HashSet::new();
        let mut changed = false;
        for p in &mut self.playlists {
            while p.id.is_empty() || !seen.insert(runtime_id(&p.id)) {
                p.id = uuid::Uuid::new_v4().to_string();
                changed = true;
            }
        }
        changed
    }

    pub fn playlists(&self) -> &[LocalPlaylist] {
        &self.playlists
    }

    pub fn get(&self, id: Id) -> Option<&LocalPlaylist> {
        self.playlists.iter().find(|p| runtime_id(&p.id) == id)
    }

    /// Why playlists can't be created or changed, if so.
    pub fn locked(&self) -> Option<&str> {
        self.locked.as_deref()
    }

    /// What went wrong reading the file, if anything.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Write the file: a temp file next to it, flushed to disk, then a rename over it.
    fn save(&self) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(why) = &self.locked {
            return Err(std::io::Error::other(why.clone()));
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let bytes = serde_json::to_vec_pretty(&FileOut { version: VERSION, playlists: &self.playlists }).map_err(std::io::Error::other)?;
        let tmp = self.path.with_extension("json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &self.path)
    }

    /// Change the playlists and save; on failure they are as before.
    fn edit<T>(&mut self, change: impl FnOnce(&mut Vec<LocalPlaylist>) -> T) -> Result<T, String> {
        if let Some(why) = &self.locked {
            return Err(why.clone());
        }
        let before = self.playlists.clone();
        let out = change(&mut self.playlists);
        if self.playlists == before {
            return Ok(out);
        }
        if let Err(e) = self.save() {
            log::warn!("cannot save {}: {e}", self.path.display());
            self.playlists = before;
            return Err(format!("Could not save the playlists on this device: {e}"));
        }
        Ok(out)
    }

    fn edit_one(&mut self, id: Id, now: i64, change: impl FnOnce(&mut LocalPlaylist)) -> Result<(), String> {
        self.edit(|all| {
            if let Some(p) = all.iter_mut().find(|p| runtime_id(&p.id) == id) {
                let before = p.clone();
                change(p);
                if *p != before {
                    p.updated = now;
                }
            }
        })
    }

    /// Add a playlist; returns its id.
    pub fn create(&mut self, title: &str, entries: Vec<Entry>, now: i64) -> Result<Id, String> {
        let stored = loop {
            let id = uuid::Uuid::new_v4().to_string();
            if self.get(runtime_id(&id)).is_none() {
                break id;
            }
        };
        let id = runtime_id(&stored);
        self.edit(|all| all.push(LocalPlaylist { id: stored, title: title.to_string(), created: now, updated: now, entries }))?;
        Ok(id)
    }

    /// Add songs after everything that is in the playlist, hidden or not.
    pub fn append(&mut self, id: Id, entries: Vec<Entry>, now: i64) -> Result<(), String> {
        self.edit_one(id, now, |p| p.entries.extend(entries))
    }

    /// Remove entries by position in the file.
    pub fn remove(&mut self, id: Id, positions: &[usize], now: i64) -> Result<(), String> {
        self.edit_one(id, now, |p| p.remove(positions))
    }

    /// Move the visible row `from` to row `to`. `rows` are the visible rows' positions in the
    /// file ([`View::rows`]); entries that are not among them keep their exact position.
    pub fn move_row(&mut self, id: Id, rows: &[usize], from: usize, to: usize, now: i64) -> Result<(), String> {
        self.edit_one(id, now, |p| p.move_row(rows, from, to))
    }

    pub fn rename(&mut self, id: Id, title: &str, now: i64) -> Result<(), String> {
        self.edit_one(id, now, |p| p.title = title.to_string())
    }

    pub fn delete(&mut self, id: Id) -> Result<(), String> {
        self.edit(|all| all.retain(|p| runtime_id(&p.id) != id))
    }
}

/// Songs of a playlist that are not shown now, by reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hidden {
    /// YouTube songs while YouTube Music is off.
    pub youtube_off: usize,
    /// Plex tracks of a server that is not the open one.
    pub other_server: usize,
    /// Plex tracks added from another library of the open server.
    pub other_library: usize,
    /// Plex tracks that left the library.
    pub gone: usize,
}

impl Hidden {
    pub fn total(&self) -> usize {
        self.youtube_off + self.other_server + self.other_library + self.gone
    }

    /// "3 songs are hidden: 2 need YouTube Music, which is off, 1 is on another Plex server."
    pub fn describe(&self) -> Option<String> {
        let n = self.total();
        if n == 0 {
            return None;
        }
        let be = |n: usize| if n == 1 { "is" } else { "are" };
        let mut why = Vec::new();
        if self.youtube_off > 0 {
            why.push(format!("{} {} YouTube Music, which is off", self.youtube_off, if self.youtube_off == 1 { "needs" } else { "need" }));
        }
        if self.other_server > 0 {
            why.push(format!("{} {} on another Plex server", self.other_server, be(self.other_server)));
        }
        if self.other_library > 0 {
            why.push(format!("{} {} in another library on this server", self.other_library, be(self.other_library)));
        }
        if self.gone > 0 {
            why.push(format!("{} {} no longer in your Plex library", self.gone, be(self.gone)));
        }
        Some(format!("{n} {} {} hidden: {}.", if n == 1 { "song" } else { "songs" }, be(n), why.join(", ")))
    }
}

/// What is open: decides which entries can be shown.
#[derive(Debug, Clone, Copy)]
pub struct Open<'a> {
    pub server: Option<&'a str>,
    /// Section key of the open library.
    pub library: Option<&'a str>,
    pub youtube: bool,
}

/// A local playlist as the open library shows it.
#[derive(Debug, Clone)]
pub struct View {
    /// The visible songs, as an ordinary playlist (never smart).
    pub playlist: Playlist,
    /// Position in the stored playlist of each row.
    pub rows: Vec<usize>,
    pub hidden: Hidden,
}

impl View {
    pub fn new(p: &LocalPlaylist, lib: &LibraryModel, open: Open) -> Self {
        let (mut items, mut rows, mut hidden) = (Vec::new(), Vec::new(), Hidden::default());
        for (i, e) in p.entries.iter().enumerate() {
            let (id, why) = match e {
                Entry::YouTube(s) => (crate::ytm::catalog::raw_id(&s.video_id), &mut hidden.youtube_off),
                Entry::Plex(t) if open.server != Some(t.server.as_str()) => {
                    hidden.other_server += 1;
                    continue;
                }
                Entry::Plex(t) if open.library != Some(t.library.as_str()) => (t.key, &mut hidden.other_library),
                Entry::Plex(t) => (t.key, &mut hidden.gone),
            };
            let on = open.youtube || !matches!(e, Entry::YouTube(_));
            if on && lib.track(id).is_some() {
                items.push(id);
                rows.push(i);
            } else {
                *why += 1;
            }
        }
        let shown = || items.iter().filter_map(|id| lib.track(*id));
        let playlist = Playlist {
            id: runtime_id(&p.id),
            title: p.title.as_str().into(),
            smart: false,
            leaf_count: items.len() as u32,
            duration_ms: shown().map(|t| t.duration_ms as u64).sum(),
            composite: shown().find_map(|t| t.thumb.clone()),
            item_ids: vec![None; items.len()],
            items,
        };
        Self { playlist, rows, hidden }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plex(key: Id) -> Entry {
        Entry::Plex(PlexRef {
            server: "srv".into(),
            library: "3".into(),
            key,
            title: format!("Track {key}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 200_000,
        })
    }

    fn yt(vid: &str) -> Entry {
        Entry::YouTube(Song { video_id: vid.into(), title: format!("Song {vid}"), duration_ms: 180_000, ..Default::default() })
    }

    fn dir(name: &str) -> PathBuf {
        // Test scaffolding: a folder of its own, with a random name.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let d = std::env::temp_dir().join(format!("plexdio-local-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Short names of the entries: "P1", "Ya".
    fn names(p: &LocalPlaylist) -> Vec<String> {
        p.entries
            .iter()
            .map(|e| match e {
                Entry::Plex(t) => format!("P{}", t.key),
                Entry::YouTube(s) => format!("Y{}", s.video_id),
            })
            .collect()
    }

    /// A library holding the Plex tracks 1..=9.
    fn library() -> LibraryModel {
        let mut lib = LibraryModel::default();
        for id in 1..=9 {
            let mut ext = crate::ytm::catalog::ExtCatalog::default();
            let y = ext.add_song(&Song { video_id: "x".into(), title: "t".into(), duration_ms: 200_000, ..Default::default() });
            lib.tracks.push(crate::library_model::Track { id, ..ext.tracks[&y].clone() });
        }
        lib.reindex();
        lib
    }

    fn here(youtube: bool) -> Open<'static> {
        Open { server: Some("srv"), library: Some("3"), youtube }
    }

    #[test]
    fn ids_are_stable_and_in_their_own_range() {
        let a = runtime_id("0b5f8c1e-0000-4000-8000-000000000001");
        assert_eq!(a, runtime_id("0b5f8c1e-0000-4000-8000-000000000001"));
        assert_ne!(a, runtime_id("0b5f8c1e-0000-4000-8000-000000000002"));
        for i in 0..2000 {
            let id = runtime_id(&i.to_string());
            assert!(is_local(id) && id > 0 && !crate::ytm::catalog::is_yt(id));
            assert!(!is_local(crate::ytm::catalog::raw_id(&i.to_string())));
        }
        assert!(!is_local(500) && !is_local(u32::MAX as Id) && !is_local(0));
    }

    #[test]
    fn playlists_survive_a_reload() {
        let path = dir("reload").join("sub").join("local_playlists.json");
        let mut s = Store::load(&path);
        assert!(s.playlists().is_empty() && s.notice().is_none() && s.locked().is_none());
        let a = s.create("Road trip", vec![plex(1), yt("a"), plex(2)], 100).unwrap();
        // Two playlists may share a title.
        let b = s.create("Road trip", vec![], 101).unwrap();
        assert_ne!(a, b);
        s.append(b, vec![yt("b")], 102).unwrap();
        s.rename(b, "Évening", 103).unwrap();

        let r = Store::load(&path);
        assert_eq!(r.playlists(), s.playlists());
        let (pa, pb) = (r.get(a).unwrap(), r.get(b).unwrap());
        assert_eq!(names(pa), ["P1", "Ya", "P2"]);
        assert_eq!((pa.created, pa.updated), (100, 100));
        assert_eq!((pb.title.as_str(), pb.created, pb.updated), ("Évening", 101, 103));
        assert!(!path.with_extension("json.tmp").exists());

        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["playlists"][0]["entries"][0]["source"], "plex");
        assert_eq!(v["playlists"][0]["entries"][1]["source"], "youtube");
        assert_eq!(v["playlists"][0]["entries"][1]["video_id"], "a");

        s.delete(a).unwrap();
        assert!(s.get(a).is_none());
        assert_eq!(Store::load(&path).playlists().len(), 1);
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let path = dir("bad").join("local_playlists.json");
        for (n, text) in ["{ not json", r#"{"playlists": []}"#, r#"{"version": 1, "playlists": [{"id": 5}]}"#].iter().enumerate() {
            std::fs::write(&path, text).unwrap();
            let mut s = Store::load(&path);
            assert!(s.playlists().is_empty() && s.locked().is_none());
            // Earlier damaged files are kept too.
            let bad = path.with_extension(if n == 0 { "json.bad".to_string() } else { format!("json.bad{}", n + 1) });
            assert_eq!(std::fs::read_to_string(&bad).unwrap(), *text);
            assert!(s.notice().unwrap().contains(bad.file_name().unwrap().to_str().unwrap()));
            assert!(!path.exists());
            // And playlists can be made again.
            s.create("New", vec![], 1).unwrap();
            assert_eq!(Store::load(&path).playlists().len(), 1);
        }
    }

    #[test]
    fn a_newer_file_is_never_written() {
        let path = dir("newer").join("local_playlists.json");
        let text = r#"{"version": 2, "playlists": [{"id": "a", "title": "T", "folders": []}]}"#;
        std::fs::write(&path, text).unwrap();
        let mut s = Store::load(&path);
        assert!(s.locked().unwrap().contains("newer version"));
        assert!(s.notice().is_some());
        assert_eq!(s.create("X", vec![], 1).unwrap_err(), s.locked().unwrap());
        assert!(s.playlists().is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(!path.with_extension("json.bad").exists());
    }

    #[test]
    fn an_unreadable_path_locks() {
        // A folder in the file's place: reading fails with something other than "not found".
        let path = dir("locked").join("local_playlists.json");
        std::fs::create_dir_all(&path).unwrap();
        let mut s = Store::load(&path);
        assert!(s.locked().is_some());
        assert!(s.create("X", vec![], 1).is_err());
    }

    #[test]
    fn a_failed_save_undoes_the_edit() {
        let path = dir("failed").join("local_playlists.json");
        let mut s = Store::load(&path);
        let id = s.create("Kept", vec![plex(1), yt("a")], 1).unwrap();
        let good = std::fs::read(&path).unwrap();
        // A folder where the temp file goes: writing it fails.
        let tmp = path.with_extension("json.tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(s.create("X", vec![], 2).unwrap_err().contains("Could not save"));
        assert!(s.append(id, vec![plex(2)], 2).is_err());
        assert!(s.remove(id, &[0], 2).is_err());
        assert!(s.move_row(id, &[0, 1], 0, 1, 2).is_err());
        assert!(s.rename(id, "Other", 2).is_err());
        assert!(s.delete(id).is_err());
        assert_eq!(s.playlists().len(), 1);
        assert_eq!((names(s.get(id).unwrap()), s.get(id).unwrap().updated), (vec!["P1".to_string(), "Ya".into()], 1));
        assert_eq!(std::fs::read(&path).unwrap(), good);
        std::fs::remove_dir(&tmp).unwrap();
        s.append(id, vec![plex(2)], 3).unwrap();
        assert_eq!(names(Store::load(&path).get(id).unwrap()), ["P1", "Ya", "P2"]);
    }

    #[test]
    fn repeated_ids_in_a_hand_edited_file_are_replaced() {
        let path = dir("ids").join("local_playlists.json");
        std::fs::write(&path, r#"{"version": 1, "playlists": [{"id": "a", "title": "1"}, {"id": "a", "title": "2"}, {"id": "", "title": "3"}]}"#).unwrap();
        let s = Store::load(&path);
        let ids: HashSet<Id> = s.playlists().iter().map(|p| runtime_id(&p.id)).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(s.get(runtime_id("a")).unwrap().title, "1");
        assert_eq!(Store::load(&path).playlists(), s.playlists());
    }

    #[test]
    fn hidden_songs_are_counted_by_reason() {
        let mut lib = library();
        lib.ext.add_song(&Song { video_id: "a".into(), title: "A".into(), duration_ms: 1_000, ..Default::default() });
        let other = |server: &str, library: &str, key| match plex(key) {
            Entry::Plex(t) => Entry::Plex(PlexRef { server: server.into(), library: library.into(), ..t }),
            e => e,
        };
        let p = LocalPlaylist {
            id: "a".into(),
            title: "T".into(),
            created: 0,
            updated: 0,
            entries: vec![plex(1), yt("a"), plex(99), other("elsewhere", "3", 2), other("srv", "7", 98), other("srv", "7", 3)],
        };
        let v = View::new(&p, &lib, here(true));
        assert_eq!(v.rows, [0, 1, 5]);
        assert_eq!(v.playlist.leaf_count, 3);
        assert_eq!(v.playlist.duration_ms, 401_000);
        assert_eq!(v.hidden, Hidden { youtube_off: 0, other_server: 1, other_library: 1, gone: 1 });
        // Off: hidden even when the song is still known.
        let off = View::new(&p, &lib, here(false));
        assert_eq!(off.rows, [0, 5]);
        assert_eq!(off.hidden.describe().unwrap(), "4 songs are hidden: 1 needs YouTube Music, which is off, 1 is on another Plex server, 1 is in another library on this server, 1 is no longer in your Plex library.");
        assert_eq!(Hidden::default().describe(), None);
        assert_eq!(Hidden { gone: 1, ..Default::default() }.describe().unwrap(), "1 song is hidden: 1 is no longer in your Plex library.");
    }

    #[test]
    fn hidden_entries_keep_their_place_when_rows_move() {
        let path = dir("move").join("local_playlists.json");
        let lib = library();
        let mut s = Store::load(&path);
        let id = s.create("T", vec![plex(1), yt("a"), plex(2), yt("b"), plex(3)], 1).unwrap();
        let rows = View::new(s.get(id).unwrap(), &lib, here(false)).rows;
        assert_eq!(rows, [0, 2, 4]);
        s.move_row(id, &rows, 2, 0, 2).unwrap();
        assert_eq!(names(s.get(id).unwrap()), ["P3", "Ya", "P1", "Yb", "P2"]);
        // Removing a visible song leaves the others in order; new songs go last.
        s.remove(id, &[rows[1]], 3).unwrap();
        s.append(id, vec![plex(4)], 4).unwrap();
        assert_eq!(names(s.get(id).unwrap()), ["P3", "Ya", "Yb", "P2", "P4"]);
        // Out of range: nothing happens.
        s.move_row(id, &[0, 3, 4], 0, 3, 5).unwrap();
        assert_eq!(s.get(id).unwrap().updated, 4);
    }

    #[test]
    fn random_edits_never_lose_or_move_hidden_entries() {
        let mut lib = library();
        for vid in ["a", "b", "c", "d"] {
            lib.ext.add_song(&Song { video_id: vid.into(), title: vid.into(), ..Default::default() });
        }
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let entries = vec![yt("a"), plex(1), plex(2), yt("b"), yt("c"), plex(3), plex(50), plex(4), yt("d")];
        let mut p = LocalPlaylist { id: "a".into(), title: "T".into(), created: 0, updated: 0, entries };
        let pick = |p: &LocalPlaylist, at: &[usize]| -> Vec<Entry> { at.iter().map(|&i| p.entries[i].clone()).collect() };
        for _ in 0..5000 {
            // YouTube Music is switched off and on along the way.
            let open = here(rnd(3) == 0);
            let rows = View::new(&p, &lib, open).rows;
            let hidden: Vec<usize> = (0..p.entries.len()).filter(|i| !rows.contains(i)).collect();
            let (mut want, hidden_before) = (pick(&p, &rows), pick(&p, &hidden));
            if rnd(4) == 0 {
                // Remove a row, then add the song again: it goes to the end.
                let r = rnd(rows.len());
                p.remove(&[rows[r]]);
                let song = want.remove(r);
                p.entries.push(song.clone());
                want.push(song);
            } else {
                let (from, to) = (rnd(rows.len()), rnd(rows.len()));
                p.move_row(&rows, from, to);
                let song = want.remove(from);
                want.insert(to, song);
                assert_eq!(pick(&p, &hidden), hidden_before, "hidden entries keep their positions");
            }
            let rows = View::new(&p, &lib, open).rows;
            let hidden: Vec<usize> = (0..p.entries.len()).filter(|i| !rows.contains(i)).collect();
            assert_eq!(pick(&p, &rows), want, "the page shows the edit");
            assert_eq!(pick(&p, &hidden), hidden_before, "no hidden entry is lost or reordered");
        }
    }
}
