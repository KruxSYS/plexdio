//! Downloads for offline listening.
//!
//! The user *pins* albums, playlists or single songs. The songs those pins cover are
//! downloaded in original quality into `offline/<server>/<track id>.<ext>`, a folder the audio
//! cache's size limit never touches. Pins live in the library database, so a playlist that gains
//! songs on the server gets them downloaded after the next sync, and removed songs are deleted.
//! The libraries of a server share its folder but each have their own database.
//! Plays made while offline are kept as pending scrobbles and sent once the server is back.

use super::db::LibraryDb;
use crate::library_model::{Id, LibraryModel};
use crate::plex::Http;
use rusqlite::{params, Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What can be kept offline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PinKind {
    Album,
    Playlist,
    Track,
}

impl PinKind {
    fn as_str(self) -> &'static str {
        match self {
            PinKind::Album => "album",
            PinKind::Playlist => "playlist",
            PinKind::Track => "track",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "album" => Some(PinKind::Album),
            "playlist" => Some(PinKind::Playlist),
            "track" => Some(PinKind::Track),
            _ => None,
        }
    }
}

pub type Pin = (PinKind, Id);

/// Folder for one server's downloads.
pub fn offline_dir(server_id: &str) -> PathBuf {
    let clean: String = server_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    crate::paths::cache_dir().join("offline").join(clean)
}

impl LibraryDb {
    pub fn pins(&self) -> rusqlite::Result<Vec<Pin>> {
        let mut st = self.conn.prepare("SELECT kind, item_id FROM offline_pins ORDER BY added_at")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        Ok(rows.filter_map(Result::ok).filter_map(|(k, id)| PinKind::parse(&k).map(|k| (k, id))).collect())
    }

    pub fn set_pin(&self, pin: Pin, on: bool, now: i64) -> rusqlite::Result<()> {
        if on {
            self.conn.execute(
                "INSERT OR IGNORE INTO offline_pins(kind, item_id, added_at) VALUES (?1, ?2, ?3)",
                params![pin.0.as_str(), pin.1, now],
            )?;
        } else {
            self.conn.execute("DELETE FROM offline_pins WHERE kind = ?1 AND item_id = ?2", params![pin.0.as_str(), pin.1])?;
        }
        Ok(())
    }

    pub fn clear_pins(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM offline_pins", []).map(|_| ())
    }

    /// Finished downloads: track id → (file name in the offline folder, bytes).
    pub fn offline_files(&self) -> rusqlite::Result<HashMap<Id, (String, u64)>> {
        let mut st = self.conn.prepare("SELECT track_id, file, bytes FROM offline_tracks")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, String>(1)?, r.get::<_, i64>(2)?.max(0) as u64))))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn set_offline_file(&self, track: Id, file: &str, bytes: u64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO offline_tracks(track_id, file, bytes, done_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(track_id) DO UPDATE SET file = excluded.file, bytes = excluded.bytes, done_at = excluded.done_at",
            params![track, file, bytes as i64, now],
        )?;
        Ok(())
    }

    pub fn remove_offline_file(&self, track: Id) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM offline_tracks WHERE track_id = ?1", [track]).map(|_| ())
    }

    pub fn add_pending_scrobble(&self, track: Id, at: i64) -> rusqlite::Result<()> {
        self.conn.execute("INSERT INTO pending_scrobbles(track_id, played_at) VALUES (?1, ?2)", params![track, at]).map(|_| ())
    }

    /// Plays waiting to be reported: (row id, track id).
    pub fn pending_scrobbles(&self) -> rusqlite::Result<Vec<(i64, Id)>> {
        let mut st = self.conn.prepare("SELECT rowid, track_id FROM pending_scrobbles ORDER BY played_at")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    pub fn remove_pending_scrobble(&self, rowid: i64) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM pending_scrobbles WHERE rowid = ?1", [rowid]).map(|_| ())
    }
}

/// Songs the pins cover, in pin order without duplicates (songs no longer in the library are
/// left out).
pub fn wanted_tracks(lib: &LibraryModel, pins: &[Pin]) -> Vec<Id> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &(kind, id) in pins {
        let ids: Vec<Id> = match kind {
            PinKind::Album => lib.album_track_ids(id),
            PinKind::Playlist => lib.playlist(id).map(|p| lib.playlist_rows(p).into_iter().map(|r| p.items[r]).collect()).unwrap_or_default(),
            PinKind::Track => lib.track(id).map(|t| vec![t.id]).unwrap_or_default(),
        };
        // YouTube Music songs are never downloaded for offline play (only cached while played).
        out.extend(ids.into_iter().filter(|t| !crate::ytm::catalog::is_yt(*t) && seen.insert(*t)));
    }
    out
}

/// Download state as the UI sees it, for the open library.
#[derive(Default)]
pub struct OfflineState {
    /// Folder of this server's downloads (`None` before a library is open).
    pub dir: Option<PathBuf>,
    pub pins: HashSet<Pin>,
    /// Finished downloads: track id → (file name, bytes).
    pub files: HashMap<Id, (String, u64)>,
    /// Waiting or being downloaded.
    pub queued: HashSet<Id>,
    /// The file being downloaded: (track, bytes so far, size).
    pub current: Option<(Id, u64, Option<u64>)>,
    /// Songs whose download failed this session (not retried until asked).
    pub failed: HashMap<Id, String>,
    /// Bumped whenever `files` changes.
    pub ver: u64,
}

impl OfflineState {
    pub fn has(&self, id: Id) -> bool {
        self.files.contains_key(&id)
    }

    /// Local file of a downloaded song.
    pub fn path(&self, id: Id) -> Option<PathBuf> {
        let (file, _) = self.files.get(&id)?;
        Some(self.dir.as_ref()?.join(file))
    }

    pub fn pinned(&self, pin: Pin) -> bool {
        self.pins.contains(&pin)
    }

    /// (downloaded, total) of `ids`.
    /// (downloaded, downloadable) among `ids`. YouTube Music songs (a merged playlist's overlay)
    /// are never downloaded, so they don't count either way.
    pub fn progress(&self, ids: &[Id]) -> (usize, usize) {
        let plex = ids.iter().filter(|id| !crate::ytm::catalog::is_yt(**id));
        let total = plex.clone().count();
        (plex.filter(|id| self.has(**id)).count(), total)
    }

    pub fn bytes(&self) -> u64 {
        self.files.values().map(|(_, b)| *b).sum()
    }
}

/// One file to fetch.
#[derive(Debug, Clone)]
pub struct Job {
    pub track: Id,
    pub url: String,
    /// File extension ("flac", "mp3", ...).
    pub ext: String,
}

/// What the download worker reports to the UI.
#[derive(Debug, Clone)]
pub enum Event {
    /// Bytes received so far of the file being downloaded.
    Progress { track: Id, done: u64, total: Option<u64> },
    Finished { track: Id, file: String, bytes: u64 },
    Failed { track: Id, error: String },
}

/// The download worker: one file at a time, in the order queued.
pub struct Downloader {
    /// Jobs with the generation they were queued in.
    tx: Sender<(u64, Job)>,
    /// Bumped by [`Downloader::cancel_all`]; jobs queued before it are skipped.
    generation: Arc<Mutex<u64>>,
}

/// Download attempts per file (each resumes where the last one stopped).
const ATTEMPTS: u32 = 5;

impl Downloader {
    /// Start the worker writing into `dir`. Finished files are recorded in the database at
    /// `db_path`; `notify` gets every [`Event`] (and should wake the UI).
    pub fn start(http: &Http, dir: PathBuf, db_path: PathBuf, notify: impl Fn(Event) + Send + 'static) -> Self {
        // Big files take longer than the client's normal request limit.
        let http = Http::with_timeout(http.info.clone(), Duration::from_secs(3600)).without_retries();
        let (tx, rx) = mpsc::channel::<(u64, Job)>();
        let generation = Arc::new(Mutex::new(0u64));
        let gen_worker = generation.clone();
        let spawned = std::thread::Builder::new().name("downloads".into()).spawn(move || {
            let _ = std::fs::create_dir_all(&dir);
            while let Ok((job_gen, job)) = rx.recv() {
                if job_gen != *gen_worker.lock().unwrap_or_else(|e| e.into_inner()) {
                    continue;
                }
                let ev = match fetch(&http, &dir, &job, &notify) {
                    Ok((file, bytes)) => {
                        let saved = LibraryDb::open(&db_path).and_then(|db| db.set_offline_file(job.track, &file, bytes, crate::logging::unix_now()));
                        match saved {
                            Ok(()) => Event::Finished { track: job.track, file, bytes },
                            Err(e) => Event::Failed { track: job.track, error: format!("cannot record the download: {e}") },
                        }
                    }
                    Err(error) => {
                        log::warn!("download of track {} failed: {error}", job.track);
                        Event::Failed { track: job.track, error }
                    }
                };
                notify(ev);
            }
        });
        if spawned.is_err() {
            log::warn!("cannot start the download thread");
        }
        Self { tx, generation }
    }

    pub fn queue(&self, job: Job) {
        let g = *self.generation.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.tx.send((g, job));
    }

    /// Drop everything queued (the file being fetched finishes or fails on its own).
    pub fn cancel_all(&self) {
        *self.generation.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    }
}

/// Download one file to `<dir>/<track>.<ext>` through a `.part` file, resuming a partial one.
fn fetch(http: &Http, dir: &Path, job: &Job, notify: &dyn Fn(Event)) -> Result<(String, u64), String> {
    let name = format!("{}.{}", job.track, job.ext);
    let part = dir.join(format!("{name}.part"));
    let mut last_err = String::new();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(2u64.pow(attempt.min(4))));
        }
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let (status, len, mut body) = match http.get_stream(&job.url, Some(have)) {
            Ok(r) => r,
            // Gone or not allowed: trying again won't help.
            Err(e @ (crate::plex::PlexError::NotFound | crate::plex::PlexError::Unauthorized)) => return Err(e.user_message()),
            Err(e) => {
                last_err = e.user_message();
                continue;
            }
        };
        // 206: the server continues where the part file ends; 200: it starts over.
        let (mut file, mut done) = if status == 206 && have > 0 {
            match std::fs::OpenOptions::new().append(true).open(&part) {
                Ok(f) => (f, have),
                Err(e) => return Err(e.to_string()),
            }
        } else {
            match std::fs::File::create(&part) {
                Ok(f) => (f, 0),
                Err(e) => return Err(e.to_string()),
            }
        };
        let total = len.map(|l| l + done);
        let mut buf = vec![0u8; 64 * 1024];
        let mut last_note = std::time::Instant::now();
        let res: Result<(), String> = loop {
            match body.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        // Disk full or gone: retrying won't help.
                        return Err(format!("cannot write the file: {e}"));
                    }
                    done += n as u64;
                    if last_note.elapsed() > Duration::from_millis(250) {
                        last_note = std::time::Instant::now();
                        notify(Event::Progress { track: job.track, done, total });
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        };
        drop(file);
        match res {
            Ok(()) if total.is_none_or(|t| done >= t) => {
                // A server error page or an empty transcode must not become the song's file.
                let mut head = Vec::with_capacity(64);
                let _ = std::fs::File::open(&part).and_then(|f| f.take(64).read_to_end(&mut head));
                if let Some(why) = crate::audio::source::not_audio(&head) {
                    let _ = std::fs::remove_file(&part);
                    return Err(why.to_string());
                }
                let dest = dir.join(&name);
                std::fs::rename(&part, &dest).map_err(|e| e.to_string())?;
                return Ok((name, done));
            }
            Ok(()) => last_err = format!("connection closed at byte {done}"),
            Err(e) => last_err = e,
        }
        log::info!("download of track {} interrupted ({last_err}); resuming at byte {done}", job.track);
    }
    Err(last_err)
}

/// Delete every file in a server's download folder that is not in `keep` (file names; a matching
/// `.part` is kept too). The server's libraries share the folder, so what the others may still
/// need stays as well; `db_path` is the open library's database. When another one can't be read,
/// nothing is deleted. Returns the number of files deleted.
pub fn prune_dir(dir: &Path, db_path: &Path, keep: &HashSet<String>) -> Result<usize, String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(0) };
    // Listed before the databases are read, so a download that starts meanwhile is not in here.
    let mut unwanted: Vec<(PathBuf, Option<Id>)> = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let base = name.strip_suffix(".part").unwrap_or(&name);
        if !keep.contains(base) {
            unwanted.push((e.path(), base.split('.').next().and_then(|id| id.parse().ok())));
        }
    }
    if unwanted.is_empty() {
        return Ok(0);
    }
    for other in other_libraries(dir, db_path).map_err(|e| format!("cannot list the library databases: {e}"))? {
        unwanted = unclaimed(&other, unwanted).map_err(|e| format!("cannot read {}: {e}", other.display()))?;
    }
    Ok(unwanted.iter().filter(|(path, _)| std::fs::remove_file(path).is_ok()).count())
}

/// The databases of the other libraries whose downloads are in `dir` (see `db::db_file_name`).
fn other_libraries(dir: &Path, db_path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let server = format!("{}_", dir.file_name().unwrap_or_default().to_string_lossy());
    let mut out = Vec::new();
    for e in std::fs::read_dir(db_path.parent().unwrap_or(Path::new("")))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with(&server) && name.ends_with(".sqlite") && Some(e.file_name().as_os_str()) != db_path.file_name() {
            out.push(e.path());
        }
    }
    Ok(out)
}

/// The `files` (path, track id) the library in `db_path` has no claim to. It claims the songs it
/// recorded as downloaded and, while anything in it is pinned, all its songs: which of them the
/// pins cover is worked out when that library is opened. Only reads, where [`LibraryDb::open`]
/// would create or migrate the database.
fn unclaimed(db_path: &Path, files: Vec<(PathBuf, Option<Id>)>) -> rusqlite::Result<Vec<(PathBuf, Option<Id>)>> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    // A library last opened by a version without downloads has none.
    if !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'offline_tracks')", [], |r| r.get::<_, bool>(0))? {
        return Ok(files);
    }
    let mut claimed = conn.prepare(
        "SELECT EXISTS(SELECT 1 FROM offline_tracks WHERE track_id = ?1)
             OR (EXISTS(SELECT 1 FROM offline_pins) AND EXISTS(SELECT 1 FROM tracks WHERE id = ?1))",
    )?;
    let mut out = Vec::new();
    for (path, id) in files {
        if !claimed.query_row([id], |r| r.get::<_, bool>(0))? {
            out.push((path, id));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_and_files_round_trip() {
        let db = LibraryDb::open_in_memory().unwrap();
        db.set_pin((PinKind::Album, 5), true, 1).unwrap();
        db.set_pin((PinKind::Playlist, 9), true, 2).unwrap();
        db.set_pin((PinKind::Album, 5), true, 3).unwrap();
        assert_eq!(db.pins().unwrap(), vec![(PinKind::Album, 5), (PinKind::Playlist, 9)]);
        db.set_pin((PinKind::Album, 5), false, 4).unwrap();
        assert_eq!(db.pins().unwrap(), vec![(PinKind::Playlist, 9)]);
        db.set_offline_file(42, "42.flac", 1000, 5).unwrap();
        assert_eq!(db.offline_files().unwrap()[&42], ("42.flac".to_string(), 1000));
        db.remove_offline_file(42).unwrap();
        assert!(db.offline_files().unwrap().is_empty());
        db.add_pending_scrobble(7, 10).unwrap();
        let p = db.pending_scrobbles().unwrap();
        assert_eq!(p.len(), 1);
        db.remove_pending_scrobble(p[0].0).unwrap();
        assert!(db.pending_scrobbles().unwrap().is_empty());
    }

    /// A server's download folder with `files` in it and a database folder, in a fresh directory.
    fn server(tag: &str, files: &[&str]) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("plexdio-prune-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, dbs) = (root.join("offline").join("srv"), root.join("db"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dbs).unwrap();
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        (root, dir, dbs)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    fn add_track(db: &LibraryDb, id: Id) {
        db.conn.execute("INSERT INTO tracks(id, title) VALUES (?1, 'T')", [id]).unwrap();
    }

    #[test]
    fn prune_keeps_wanted_files_and_their_parts() {
        let (root, dir, dbs) = server("own", &["1.flac", "2.mp3", "3.ogg.part", "4.flac.part"]);
        let keep: HashSet<String> = ["1.flac".to_string(), "4.flac".to_string()].into();
        assert_eq!(prune_dir(&dir, &dbs.join("srv_1.sqlite"), &keep), Ok(2));
        assert_eq!(names(&dir), ["1.flac", "4.flac.part"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_keeps_what_the_servers_other_libraries_need() {
        let (root, dir, dbs) = server("shared", &["1.flac", "20.flac", "21.mp3.part", "22.flac", "30.flac", "40.flac", "x.tmp"]);
        let open = dbs.join("srv_1.sqlite");
        // The open library's own rows don't count: what it wants is in `keep`.
        LibraryDb::open(&open).unwrap().set_offline_file(1, "1.flac", 1, 1).unwrap();
        // A library with a finished download, and one on the way for a pinned playlist.
        let two = LibraryDb::open(&dbs.join("srv_2.sqlite")).unwrap();
        two.set_offline_file(20, "20.flac", 1, 1).unwrap();
        add_track(&two, 21);
        two.set_pin((PinKind::Playlist, 9), true, 1).unwrap();
        // Nothing pinned: its songs' files are leftovers.
        add_track(&LibraryDb::open(&dbs.join("srv_3.sqlite")).unwrap(), 30);
        // Another server may use the same numbers.
        LibraryDb::open(&dbs.join("other_1.sqlite")).unwrap().set_offline_file(40, "40.flac", 1, 1).unwrap();
        assert_eq!(prune_dir(&dir, &open, &HashSet::new()), Ok(5));
        assert_eq!(names(&dir), ["20.flac", "21.mp3.part"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_deletes_nothing_when_a_library_cannot_be_read() {
        let (root, dir, dbs) = server("unreadable", &["1.flac", "2.flac.part"]);
        let open = dbs.join("srv_1.sqlite");
        LibraryDb::open(&open).unwrap();
        let bad = dbs.join("srv_2.sqlite");
        std::fs::write(&bad, "not a database, but long enough to have a header ".repeat(40)).unwrap();
        assert!(prune_dir(&dir, &open, &HashSet::new()).unwrap_err().contains("srv_2.sqlite"));
        assert_eq!(names(&dir), ["1.flac", "2.flac.part"]);
        // With nothing to delete it does not matter.
        assert_eq!(prune_dir(&dir, &open, &["1.flac".to_string(), "2.flac".to_string()].into()), Ok(0));
        std::fs::remove_file(&bad).unwrap();
        assert_eq!(prune_dir(&dir, &open, &HashSet::new()), Ok(2));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_neither_creates_nor_changes_databases() {
        let (root, dir, dbs) = server("readonly", &["1.flac", "2.flac"]);
        let open = dbs.join("srv_1.sqlite");
        // One of an older version (opening it as a library would migrate it), one from before
        // downloads, and an empty file.
        let old = dbs.join("srv_2.sqlite");
        let db = LibraryDb::open(&old).unwrap();
        db.set_offline_file(2, "2.flac", 1, 1).unwrap();
        db.set_meta("schema_version", "1").unwrap();
        drop(db);
        let older = dbs.join("srv_3.sqlite");
        Connection::open(&older).unwrap().execute_batch("CREATE TABLE tracks(id INTEGER PRIMARY KEY); INSERT INTO tracks VALUES (1);").unwrap();
        let empty = dbs.join("srv_4.sqlite");
        std::fs::write(&empty, b"").unwrap();
        let all = [&old, &older, &empty];
        let before = all.map(|p| std::fs::read(p).unwrap());
        assert_eq!(prune_dir(&dir, &open, &HashSet::new()), Ok(1));
        assert_eq!(names(&dir), ["2.flac"]);
        assert!(all.map(|p| std::fs::read(p).unwrap()) == before, "a database was written to");
        assert_eq!(names(&dbs).iter().filter(|n| n.ends_with(".sqlite")).count(), 3, "{:?}", names(&dbs));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn download_progress_ignores_youtube_songs() {
        let mut st = OfflineState::default();
        st.files.insert(10, ("a".into(), 1));
        let yt = crate::ytm::catalog::raw_id("v1");
        // A merged playlist: two Plex songs (one downloaded) and a YouTube one.
        assert_eq!(st.progress(&[10, yt, 11]), (1, 2));
        st.files.insert(11, ("b".into(), 1));
        assert_eq!(st.progress(&[10, yt, 11]), (2, 2), "complete without the YouTube song");
        assert_eq!(st.progress(&[yt]), (0, 0));
    }

    #[test]
    fn youtube_songs_are_never_wanted_offline() {
        let mut lib = LibraryModel::default();
        let song = crate::ytm::Song { video_id: "v1".into(), title: "T".into(), duration_ms: 8000, ..Default::default() };
        let yt = lib.ext.add_song(&song);
        lib.playlists.push(crate::library_model::Playlist {
            id: 77,
            title: "Mixed".into(),
            smart: false,
            leaf_count: 1,
            duration_ms: 8000,
            composite: None,
            items: vec![yt],
            item_ids: vec![None],
        });
        assert!(wanted_tracks(&lib, &[(PinKind::Track, yt), (PinKind::Playlist, 77)]).is_empty());
    }
}
