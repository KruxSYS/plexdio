//! Audio sources: local files and progressive HTTP downloads into the audio cache.
//!
//! HTTP playback never waits for the whole file. A background thread appends bytes to a cache
//! file while the decoder reads the same file through [`ProgressiveSource`], blocking only when
//! it catches up with the download. Completed downloads are reused (and counted against the
//! audio-cache size limit), so replaying a track does not hit the network again.

use crate::plex::http::Http;
use crate::plex::PlexError;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, SystemTime};
use symphonia::core::io::MediaSource;

/// Where a track's bytes come from.
#[derive(Clone, Debug)]
pub enum SourceSpec {
    Local(PathBuf),
    Http { url: String, key: String },
    /// A YouTube Music song. Its stream URL expires, so it is resolved (through the cache's
    /// [`StreamResolver`]) only when the song is opened and not already cached.
    YouTube { video_id: String, key: String },
}

impl SourceSpec {
    pub fn is_http(&self) -> bool {
        matches!(self, SourceSpec::Http { .. })
    }

    /// The audio cache key of a streamed source.
    pub fn cache_key(&self) -> Option<&str> {
        match self {
            SourceSpec::Http { key, .. } | SourceSpec::YouTube { key, .. } => Some(key),
            SourceSpec::Local(_) => None,
        }
    }

    /// Streamed through the server's transcoder (as opposed to the original file).
    pub fn is_transcode(&self) -> bool {
        matches!(self, SourceSpec::Http { url, .. } if url.contains("/transcode/"))
    }
}

/// Where [`AudioCache::open_traced`] found a track's bytes (for diagnostics).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A file on this computer (a download for offline play).
    Local,
    /// A completed earlier download in the audio cache.
    CacheHit,
    /// Being downloaded from the server right now.
    Stream,
}

/// A resolved YouTube stream.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedStream {
    pub url: String,
    /// `User-Agent` to download it with (the client that resolved it).
    pub user_agent: String,
    /// Length from the stream's format (`approxDurationMs`, or size / bitrate), when known.
    pub duration_ms: Option<u64>,
    /// Which client resolved it (for [`StreamResolver::refused`]).
    pub via: String,
}

/// Turns a YouTube video id into a stream URL (see `ytm::stream`). Set on the cache by the app
/// while YouTube Music is turned on.
pub trait StreamResolver: Send + Sync {
    fn resolve(&self, video_id: &str) -> Result<ResolvedStream, String>;
    /// A URL from client `via` was refused mid-download: prefer the other clients for a while.
    fn refused(&self, _via: &str) {}
}

#[derive(Default)]
struct ResolverSlot(std::sync::RwLock<Option<Arc<dyn StreamResolver>>>);

impl std::fmt::Debug for ResolverSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = self.0.read().map(|r| r.is_some()).unwrap_or(false);
        write!(f, "ResolverSlot({})", if set { "set" } else { "none" })
    }
}

/// How a download fetches its bytes.
#[derive(Clone)]
enum Fetch {
    /// One request from the current offset to the end (Plex).
    Plain(String),
    /// Bounded byte ranges of [`crate::ytm::stream::CHUNK`] (YouTube throttles one long request
    /// to about twice real time). A 403 means the URL expired: it is resolved again once.
    Chunked { url: String, user_agent: String, via: String, video_id: String, resolver: Arc<dyn StreamResolver> },
}

/// Why a downloaded body is clearly not audio, judging by its first bytes: empty, or a text
/// page (HTML/XML error page, JSON error) that a server sent with a success status.
pub fn not_audio(head: &[u8]) -> Option<&'static str> {
    let text = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    let start = text.iter().position(|b| !b.is_ascii_whitespace());
    match start.map(|i| text[i]) {
        None => Some("the server sent an empty response instead of audio"),
        Some(b'<') => Some("the server sent a web page instead of audio"),
        Some(b'{') => Some("the server sent an error message instead of audio"),
        Some(_) => None,
    }
}

/// Bytes a [`Recorder`] saw, for the log line of a file that would not open.
#[derive(Debug, Default)]
pub struct Seen {
    /// The first bytes of the file (up to 16).
    pub head: Vec<u8>,
    /// Size of the source when known, else how far it was read.
    pub len: u64,
    /// The first read error (a failed download surfaces here; the probe hides it).
    pub read_error: Option<String>,
}

impl Seen {
    pub fn hex_head(&self) -> String {
        self.head.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
    }
}

const HEAD_LEN: usize = 16;

/// A pass-through source that remembers what was read from it ([`Seen`]).
pub struct Recorder {
    inner: Box<dyn MediaSource>,
    pos: u64,
    seen: Arc<Mutex<Seen>>,
}

impl Recorder {
    pub fn new(inner: Box<dyn MediaSource>) -> (Self, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        (Self { inner, pos: 0, seen: seen.clone() }, seen)
    }
}

impl Read for Recorder {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let res = self.inner.read(buf);
        if let Ok(mut seen) = self.seen.lock() {
            match &res {
                Ok(n) => {
                    let have = seen.head.len() as u64;
                    if self.pos <= have && have < HEAD_LEN as u64 {
                        let skip = (have - self.pos) as usize;
                        let take = (HEAD_LEN - seen.head.len()).min(n.saturating_sub(skip));
                        seen.head.extend_from_slice(&buf[skip..skip + take]);
                    }
                    let end = self.pos + *n as u64;
                    let len = self.inner.byte_len().unwrap_or(end).max(seen.len);
                    seen.len = len;
                }
                Err(e) => {
                    if seen.read_error.is_none() {
                        seen.read_error = Some(e.to_string());
                    }
                }
            }
        }
        if let Ok(n) = &res {
            self.pos += *n as u64;
        }
        res
    }
}

impl Seek for Recorder {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let to = self.inner.seek(pos)?;
        self.pos = to;
        Ok(to)
    }
}

impl MediaSource for Recorder {
    fn is_seekable(&self) -> bool {
        self.inner.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.inner.byte_len()
    }
}

/// One completed or in-flight download, shared with the decoder.
struct DownloadState {
    file: File,
    available: u64,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
}

struct Download {
    state: Mutex<DownloadState>,
    wake: Condvar,
    cancel: AtomicBool,
    /// The file turned out not to be audio and was removed from the cache: never mark it done.
    invalid: AtomicBool,
    /// Live readers; the last one to go away cancels the transfer.
    readers: AtomicUsize,
}

impl Download {
    fn new(file: File) -> Arc<Self> {
        Arc::new(Download {
            state: Mutex::new(DownloadState { file, available: 0, total: None, done: false, error: None }),
            wake: Condvar::new(),
            cancel: AtomicBool::new(false),
            invalid: AtomicBool::new(false),
            readers: AtomicUsize::new(0),
        })
    }
}

/// Downloads in flight, shared by every reader of the same cache file. Two decoders can read
/// the same track at once (prefetch and playback); they must not truncate each other's file.
fn registry() -> &'static Mutex<HashMap<PathBuf, Weak<Download>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Weak<Download>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Value of query parameter `name` in `url`, as written (still percent-encoded).
fn query_param<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
}

/// The transcode session of a `/transcode/universal/start` URL.
pub fn transcode_session(url: &str) -> Option<&str> {
    if !url.contains("/transcode/universal/start") {
        return None;
    }
    query_param(url, "session").filter(|s| !s.is_empty())
}

/// The URL that ends the transcode session of `start_url` on the server, with the same client
/// identifier and token. Plex stops music transcodes through the video path too.
pub fn transcode_stop_url(start_url: &str) -> Option<String> {
    let session = transcode_session(start_url)?;
    let i = start_url.find("/:/transcode/universal/start")?;
    let base = &start_url[..start_url[..i].rfind('/')?];
    let mut url = format!("{base}/video/:/transcode/universal/stop?session={session}");
    for name in ["X-Plex-Client-Identifier", "X-Plex-Token"] {
        if let Some(v) = query_param(start_url, name) {
            url.push_str(&format!("&{name}={v}"));
        }
    }
    Some(url)
}

/// Transcode sessions with downloads running, and sessions being stopped. A stop must never
/// reach the server after a new transcode on the same session started (the same song is
/// reopened with its session after a failure), so starts wait for a stop in progress and a
/// session still in use by another download is not stopped.
#[derive(Default)]
struct Sessions {
    live: HashMap<String, usize>,
    stopping: HashSet<String>,
}

fn sessions() -> &'static (Mutex<Sessions>, Condvar) {
    static SESSIONS: OnceLock<(Mutex<Sessions>, Condvar)> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

/// Longest a new transcode waits for the stop of its session to finish.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// A download on `session` is about to request the transcode.
fn session_begin(session: &str) {
    let (lock, cv) = sessions();
    let Ok(mut st) = lock.lock() else { return };
    let deadline = std::time::Instant::now() + STOP_WAIT;
    while st.stopping.contains(session) {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        st = match cv.wait_timeout(st, left) {
            Ok((g, _)) => g,
            Err(_) => return,
        };
    }
    *st.live.entry(session.to_string()).or_default() += 1;
}

/// A download on `session` ended. When it failed and nothing else uses the session, `stop` runs
/// (blocking new starts on the session meanwhile). Returns whether it ran.
fn session_end(session: &str, failed: bool, stop: impl FnOnce()) -> bool {
    let (lock, cv) = sessions();
    {
        let Ok(mut st) = lock.lock() else { return false };
        let left = st.live.get_mut(session).map(|n| {
            *n = n.saturating_sub(1);
            *n
        });
        if left == Some(0) {
            st.live.remove(session);
        }
        if !failed || left.unwrap_or(0) > 0 {
            if failed {
                log::debug!("transcode session {session} is in use again; not stopping it");
            }
            return false;
        }
        st.stopping.insert(session.to_string());
    }
    stop();
    if let Ok(mut st) = lock.lock() {
        st.stopping.remove(session);
    }
    cv.notify_all();
    true
}

/// Best-effort stop of the transcode behind `start_url` (errors are only logged, redacted).
fn stop_transcode(http: &Http, start_url: &str) {
    let Some(url) = transcode_stop_url(start_url) else { return };
    log::info!("stopping transcode session {}", transcode_session(start_url).unwrap_or("?"));
    if let Err(e) = http.send(crate::plex::http::Method::Get, &url, None, &[]) {
        log::debug!("transcode stop failed: {e}");
    }
}

/// True unless another download took over `path` (a reopen after this one was cancelled or
/// invalidated); only the owner may mark the file done or delete it. Takes the registry lock,
/// so call it before locking a download's state (the order `open_streaming` uses).
fn owns_path(reg: &HashMap<PathBuf, Weak<Download>>, path: &Path, dl: &Arc<Download>) -> bool {
    reg.get(path).and_then(Weak::upgrade).is_none_or(|other| Arc::ptr_eq(&other, dl))
}

/// A seekable view over a cache file that grows while it is being downloaded.
pub struct ProgressiveSource {
    dl: Arc<Download>,
    pos: u64,
    /// Scratch file to remove when the track ends (only used when the disk cache is off).
    temp: Option<PathBuf>,
}

impl ProgressiveSource {
    fn new(dl: Arc<Download>, temp: Option<PathBuf>) -> Self {
        dl.readers.fetch_add(1, Ordering::Relaxed);
        Self { dl, pos: 0, temp }
    }

    /// Wait until at least `at_least` bytes (or the end of the download) are on disk.
    pub fn wait_for(&self, at_least: u64, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        let mut st = self.dl.state.lock().expect("download state poisoned");
        loop {
            if st.available >= at_least || st.done || st.error.is_some() {
                return st.available >= at_least;
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            let (next, _) = self.dl.wake.wait_timeout(st, left.min(Duration::from_millis(100))).expect("poisoned");
            st = next;
        }
    }

    pub fn downloaded_bytes(&self) -> u64 {
        self.dl.state.lock().map(|s| s.available).unwrap_or(0)
    }

    pub fn total_bytes(&self) -> Option<u64> {
        self.dl.state.lock().ok().and_then(|s| s.total)
    }
}

impl Drop for ProgressiveSource {
    fn drop(&mut self) {
        // Only stop the transfer when the last reader lets go.
        let left = self.dl.readers.fetch_sub(1, Ordering::AcqRel);
        log::debug!("dropping stream reader at {} ({} left)", self.pos, left.saturating_sub(1));
        if left == 1 {
            self.dl.cancel.store(true, Ordering::Relaxed);
            self.dl.wake.notify_all();
        }
        if let Some(path) = self.temp.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Read for ProgressiveSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut st = self.dl.state.lock().map_err(|_| io::Error::other("download state poisoned"))?;
        loop {
            if self.pos < st.available {
                let want = ((st.available - self.pos) as usize).min(buf.len());
                let n = read_at(&st.file, &mut buf[..want], self.pos)?;
                if n == 0 {
                    log::debug!("stream short read at {} (available {})", self.pos, st.available);
                    return Ok(0);
                }
                self.pos += n as u64;
                return Ok(n);
            }
            if let Some(e) = &st.error {
                return Err(io::Error::other(e.clone()));
            }
            if st.done || self.dl.cancel.load(Ordering::Relaxed) {
                log::debug!(
                    "stream EOF at {}: available={} total={:?} done={} cancelled={} error={:?}",
                    self.pos,
                    st.available,
                    st.total,
                    st.done,
                    self.dl.cancel.load(Ordering::Relaxed),
                    st.error
                );
                return Ok(0);
            }
            let (next, _) = self
                .dl
                .wake
                .wait_timeout(st, Duration::from_millis(100))
                .map_err(|_| io::Error::other("download state poisoned"))?;
            st = next;
        }
    }
}

impl Seek for ProgressiveSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self.pos.saturating_add_signed(d),
            SeekFrom::End(d) => {
                let st = self.dl.state.lock().map_err(|_| io::Error::other("download state poisoned"))?;
                // The response length is enough to position at the end; reads block until the
                // bytes arrive. MP4/M4A keeps its index at the end, so this is needed up front.
                match st.total {
                    Some(len) => len.saturating_add_signed(d),
                    None => return Err(io::Error::new(io::ErrorKind::Unsupported, "stream length unknown")),
                }
            }
        };
        log::trace!("stream seek {:?} -> {}", pos, target);
        self.pos = target;
        Ok(target)
    }
}

impl MediaSource for ProgressiveSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_bytes()
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.read_at(buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_read(buf, offset)
}

#[cfg(unix)]
fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(buf, offset)
}

#[cfg(windows)]
fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(buf, offset)
}

/// Append at an explicit offset. Positioned I/O keeps the handle usable by concurrent readers:
/// on Windows a positioned read would otherwise move the shared file pointer that a sequential
/// write relies on, so later chunks would overwrite earlier ones.
fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match write_at(file, buf, offset) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "cache file accepted no bytes")),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Disk cache for audio streams. Clones share the size limit and the index of cached tracks,
/// so the settings page and the engine see the same cache.
#[derive(Clone, Debug)]
pub struct AudioCache {
    dir: PathBuf,
    shared: Arc<CacheShared>,
}

#[derive(Debug, Default)]
struct CacheShared {
    max_bytes: AtomicU64,
    enabled: AtomicBool,
    /// Track ids with a completed download in the cache.
    cached: Mutex<HashSet<i64>>,
    /// Bumped whenever `cached` changes.
    generation: AtomicU64,
    /// One eviction pass at a time.
    evicting: Mutex<()>,
    /// Resolves YouTube songs; `None` while YouTube Music is off.
    resolver: ResolverSlot,
    /// Stream lengths learned when resolving, by video id (for songs listed without one).
    durations: Mutex<HashMap<String, u64>>,
}

/// Track id of a cache file (`<id>_<ext>.audio` / `<id>_t320_mp3.audio`).
fn track_id_of(path: &Path) -> Option<i64> {
    let stem = path.file_stem()?.to_str()?;
    stem.split('_').next()?.parse().ok()
}

impl AudioCache {
    pub fn new(dir: PathBuf, max_bytes: u64, enabled: bool) -> Self {
        let shared = CacheShared { max_bytes: AtomicU64::new(max_bytes), enabled: AtomicBool::new(enabled), ..Default::default() };
        Self { dir, shared: Arc::new(shared) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Set (or clear, when YouTube Music is turned off) the YouTube stream resolver. Shared by
    /// every clone of this cache.
    pub fn set_resolver(&self, resolver: Option<Arc<dyn StreamResolver>>) {
        if let Ok(mut r) = self.shared.resolver.0.write() {
            *r = resolver;
        }
    }

    /// The length a YouTube song's resolved stream reported, if it has been resolved.
    pub fn stream_duration(&self, video_id: &str) -> Option<u64> {
        self.shared.durations.lock().ok()?.get(video_id).copied()
    }

    fn resolver(&self) -> Option<Arc<dyn StreamResolver>> {
        self.shared.resolver.0.read().ok()?.clone()
    }

    /// Change the size limit and whether new streams are kept (takes effect immediately).
    pub fn set_limits(&self, max_bytes: u64, enabled: bool) {
        self.shared.max_bytes.store(max_bytes, Ordering::Relaxed);
        self.shared.enabled.store(enabled, Ordering::Relaxed);
    }

    fn enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Relaxed)
    }

    /// Changes whenever the set of cached tracks does.
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::Relaxed)
    }

    /// Track ids that are fully in the cache.
    pub fn cached_ids(&self) -> HashSet<i64> {
        self.shared.cached.lock().map(|c| c.clone()).unwrap_or_default()
    }

    fn mark_cached(&self, path: &Path, on: bool) {
        let Some(id) = track_id_of(path) else { return };
        if let Ok(mut c) = self.shared.cached.lock() {
            let changed = if on { c.insert(id) } else { c.remove(&id) };
            if changed {
                self.shared.generation.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Rebuild the index of cached tracks from the files on disk; drops markers without audio.
    pub fn scan(&self) {
        let mut ids = HashSet::new();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("done") {
                    continue;
                }
                if path.with_extension("audio").is_file() {
                    ids.extend(track_id_of(&path));
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        if let Ok(mut c) = self.shared.cached.lock() {
            *c = ids;
        }
        self.shared.generation.fetch_add(1, Ordering::Relaxed);
    }

    fn file_for(&self, key: &str) -> PathBuf {
        let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        self.dir.join(format!("{safe}.audio"))
    }

    fn ensure_dir(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)
    }

    /// Drop stale partial downloads left behind by an earlier run.
    pub fn cleanup_partials(&self) {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        for entry in rd.flatten() {
            let path = entry.path();
            let done = path.with_extension("done").exists();
            let fresh = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_some_and(|age| age < Duration::from_secs(6 * 3600));
            if !done && !fresh {
                log::debug!("removing stale partial audio download {}", path.display());
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// Total bytes used by cached audio.
    pub fn used_bytes(&self) -> u64 {
        crate::paths::dir_size(&self.dir)
    }

    /// Delete the least recently played completed downloads until the cache fits the size
    /// limit. A file's modification time is its last play (cache hits refresh it). Downloads
    /// still in flight count towards the total but are never deleted.
    pub fn enforce_limit(&self) {
        let max_bytes = self.shared.max_bytes.load(Ordering::Relaxed);
        if max_bytes == 0 {
            return;
        }
        let Ok(_guard) = self.shared.evicting.lock() else { return };
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        let mut total: u64 = 0;
        let mut candidates: Vec<(SystemTime, u64, PathBuf, PathBuf)> = Vec::new();
        let live: HashSet<PathBuf> = registry()
            .lock()
            .map(|r| r.iter().filter(|(_, w)| w.strong_count() > 0).map(|(p, _)| p.clone()).collect())
            .unwrap_or_default();
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("audio") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            total += meta.len();
            let marker = path.with_extension("done");
            if live.contains(&path) || !marker.exists() {
                continue;
            }
            candidates.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), path, marker));
        }
        if total <= max_bytes {
            return;
        }
        candidates.sort_by_key(|(t, _, _, _)| *t);
        let mut evicted = 0usize;
        for (_, len, path, marker) in candidates {
            if total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
                let _ = std::fs::remove_file(&marker);
                self.mark_cached(&path, false);
                evicted += 1;
                log::debug!("audio cache evicted {}", path.display());
            }
        }
        log::info!("audio cache: evicted {evicted} songs, {total} bytes left (limit {max_bytes})");
    }

    /// Run [`Self::enforce_limit`] on a background thread.
    pub fn enforce_limit_in_background(&self) {
        let cache = self.clone();
        let _ = std::thread::Builder::new().name("audio-cache-evict".into()).spawn(move || cache.enforce_limit());
    }

    pub fn clear(&self) -> io::Result<()> {
        let res = match std::fs::read_dir(&self.dir) {
            Ok(rd) => {
                for entry in rd.flatten() {
                    let _ = std::fs::remove_file(entry.path());
                }
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        self.scan();
        res
    }

    /// Open a source. For HTTP this starts a download in the background and returns immediately
    /// (unless the file is already fully cached, in which case it is a plain file read).
    pub fn open(&self, http: &Http, spec: &SourceSpec) -> Result<Box<dyn MediaSource>, String> {
        self.open_traced(http, spec).map(|(source, _)| source)
    }

    /// [`Self::open`], also telling where the bytes come from.
    pub fn open_traced(&self, http: &Http, spec: &SourceSpec) -> Result<(Box<dyn MediaSource>, Origin), String> {
        match spec {
            SourceSpec::Local(path) => {
                let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
                Ok((Box::new(file), Origin::Local))
            }
            SourceSpec::Http { url, key } => {
                if !self.enabled() {
                    return self.open_streaming(http, Fetch::Plain(url.clone()), key, None).map(|s| (s, Origin::Stream));
                }
                self.ensure_dir().map_err(|e| format!("audio cache: {e}"))?;
                let path = self.file_for(key);
                if let Some(file) = self.cache_hit(&path) {
                    return Ok((file, Origin::CacheHit));
                }
                self.open_streaming(http, Fetch::Plain(url.clone()), key, Some(path)).map(|s| (s, Origin::Stream))
            }
            SourceSpec::YouTube { video_id, key } => {
                let path = if self.enabled() {
                    self.ensure_dir().map_err(|e| format!("audio cache: {e}"))?;
                    let path = self.file_for(key);
                    if let Some(file) = self.cache_hit(&path) {
                        return Ok((file, Origin::CacheHit));
                    }
                    // Joining a running download needs no fresh URL.
                    if let Some(src) = join_inflight(&path) {
                        return Ok((src, Origin::Stream));
                    }
                    Some(path)
                } else {
                    None
                };
                let resolver = self.resolver().ok_or_else(|| "YouTube Music is turned off".to_string())?;
                let r = resolver.resolve(video_id)?;
                if let (Some(d), Ok(mut m)) = (r.duration_ms, self.shared.durations.lock()) {
                    m.insert(video_id.clone(), d);
                }
                let fetch = Fetch::Chunked { url: r.url, user_agent: r.user_agent, via: r.via, video_id: video_id.clone(), resolver };
                self.open_streaming(http, fetch, key, path).map(|s| (s, Origin::Stream))
            }
        }
    }

    /// A completed download of `path`, with its LRU timestamp refreshed.
    fn cache_hit(&self, path: &Path) -> Option<Box<dyn MediaSource>> {
        if !path.with_extension("done").exists() {
            return None;
        }
        let file = File::open(path).ok()?;
        if let Ok(mut f) = OpenOptions::new().append(true).open(path) {
            let _ = f.write_all(&[]);
            let _ = f.set_modified(SystemTime::now());
        }
        log::debug!("audio cache hit {} ({} bytes)", path.display(), file.metadata().map(|m| m.len()).unwrap_or(0));
        Some(Box::new(file))
    }

    /// Forget a streamed track whose bytes would not play: stop its download if one is running,
    /// delete the cache file and its marker, and drop it from the index, so the next open
    /// downloads it afresh. Local files (offline downloads) are the user's and are never touched.
    pub fn invalidate(&self, spec: &SourceSpec) {
        let Some(key) = spec.cache_key() else { return };
        let path = self.file_for(key);
        let marker = path.with_extension("done");
        if let Ok(mut reg) = registry().lock() {
            if let Some(dl) = reg.remove(&path).and_then(|w| w.upgrade()) {
                dl.invalid.store(true, Ordering::Relaxed);
                dl.cancel.store(true, Ordering::Relaxed);
                dl.wake.notify_all();
            }
        }
        let had = path.exists();
        let _ = std::fs::remove_file(&marker);
        let _ = std::fs::remove_file(&path);
        self.mark_cached(&path, false);
        if had {
            log::info!("audio cache: removed unplayable {}", path.display());
        }
    }

    fn open_streaming(&self, http: &Http, fetch: Fetch, key: &str, path: Option<PathBuf>) -> Result<Box<dyn MediaSource>, String> {
        let (path, marker, temp) = match path {
            Some(p) => {
                let m = p.with_extension("done");
                (p, m, None)
            }
            None => {
                // Cache disabled: still need a scratch file for seeking.
                let mut p = std::env::temp_dir();
                p.push(format!("plexdio-stream-{}-{}.audio", std::process::id(), hash_key(key)));
                (p.clone(), PathBuf::new(), Some(p))
            }
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("stream cache: {e}"))?;
        }
        if temp.is_none() {
            // A decoder may already be pulling this file: share its transfer instead of
            // truncating the file and starting a second one.
            let mut reg = registry().lock().map_err(|_| "download registry poisoned".to_string())?;
            if let Some(dl) = reg.get(&path).and_then(Weak::upgrade) {
                let reusable = !dl.cancel.load(Ordering::Relaxed)
                    && !dl.invalid.load(Ordering::Relaxed)
                    && dl.state.lock().map(|s| s.error.is_none()).unwrap_or(false);
                if reusable {
                    log::debug!("joining in-flight download {}", path.display());
                    return Ok(Box::new(ProgressiveSource::new(dl, None)));
                }
            }
            let file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|e| format!("stream cache {}: {e}", path.display()))?;
            let dl = Download::new(file);
            reg.insert(path.clone(), Arc::downgrade(&dl));
            drop(reg);
            return self.spawn_download(http, fetch, key, dl, path, marker, None);
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| format!("stream cache {}: {e}", path.display()))?;
        let dl = Download::new(file);
        self.spawn_download(http, fetch, key, dl, path, marker, temp)
    }

    /// Start the transfer for an already-prepared cache file and hand back a reader.
    #[allow(clippy::too_many_arguments)]
    fn spawn_download(
        &self,
        http: &Http,
        fetch: Fetch,
        key: &str,
        dl: Arc<Download>,
        path: PathBuf,
        marker: PathBuf,
        temp: Option<PathBuf>,
    ) -> Result<Box<dyn MediaSource>, String> {
        log::debug!("audio download start {} ({})", key, path.display());
        let http = http.clone();
        // Plex URLs carry the transcode session; YouTube ones have none.
        let url = match &fetch {
            Fetch::Plain(u) => u.clone(),
            Fetch::Chunked { .. } => String::new(),
        };
        let thread_dl = dl.clone();
        let thread_path = path.clone();
        let cache = self.clone();
        std::thread::Builder::new()
            .name("audio-download".into())
            .spawn(move || {
                let session = transcode_session(&url).map(str::to_string);
                if let Some(s) = &session {
                    session_begin(s);
                }
                let result = match fetch {
                    Fetch::Plain(_) => download(&http, &url, &thread_dl),
                    Fetch::Chunked { url, user_agent, via, video_id, resolver } => {
                        let mut yt = YtFetch { url, user_agent, via, video_id, resolver, reresolves: 0, chunk: crate::ytm::stream::CHUNK };
                        with_retries(&thread_dl, |off| yt.download_from(&thread_dl, off))
                    }
                };
                let mut completed = false;
                // Cancelled, errored or not audio: the server's transcode may be stuck.
                let mut failed = result.is_err();
                if let Err(e) = &result {
                    if !thread_dl.cancel.load(Ordering::Relaxed) {
                        log::warn!("audio download failed: {e}");
                    }
                }
                if let Ok(st) = thread_dl.state.lock() {
                    let _ = st.file.sync_data();
                }
                // Registry before state, as in `open_streaming`.
                let reg = registry().lock();
                let owner = reg.as_ref().map(|r| owns_path(r, &thread_path, &thread_dl)).unwrap_or(true)
                    && !thread_dl.invalid.load(Ordering::Relaxed);
                if let Ok(mut st) = thread_dl.state.lock() {
                    match result {
                        Ok(()) => {
                            let mut head = [0u8; 64];
                            let n = read_at(&st.file, &mut head[..st.available.min(64) as usize], 0).unwrap_or(0);
                            if let Some(why) = not_audio(&head[..n]) {
                                // A server error page or an empty transcode: fail this read instead
                                // of caching it as the song.
                                log::warn!("audio download {} is not audio ({} bytes): {why}", thread_path.display(), st.available);
                                st.error = Some(why.to_string());
                                failed = true;
                            } else {
                                log::debug!("audio download done {} ({} bytes)", thread_path.display(), st.available);
                                if !marker.as_os_str().is_empty() && owner {
                                    completed = File::create(&marker).is_ok();
                                }
                            }
                            st.done = true;
                        }
                        Err(e) => {
                            if thread_dl.cancel.load(Ordering::Relaxed) {
                                log::debug!("audio download cancelled");
                                if owner {
                                    let _ = std::fs::remove_file(&thread_path);
                                    let _ = std::fs::remove_file(&marker);
                                }
                            } else {
                                st.error = Some(e);
                            }
                            st.done = true;
                        }
                    }
                }
                drop(reg);
                thread_dl.wake.notify_all();
                if let Some(s) = &session {
                    let failed = failed || thread_dl.invalid.load(Ordering::Relaxed);
                    session_end(s, failed, || stop_transcode(&http, &url));
                }
                if completed {
                    cache.mark_cached(&thread_path, true);
                    cache.enforce_limit();
                }
            })
            .map_err(|e| format!("spawn download: {e}"))?;
        Ok(Box::new(ProgressiveSource::new(dl, temp)))
    }
}

fn hash_key(key: &str) -> u64 {
    // FNV-1a; keys are short rating keys, collisions are irrelevant in practice.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Consecutive failed attempts (no new bytes in between) before the download gives up.
const MAX_RETRIES: u32 = 6;
/// Reconnects while not a single byte has arrived: a server that never answers with audio
/// should fail the track quickly (the decoder is waiting on it) rather than after minutes.
const MAX_RETRIES_BEFORE_DATA: u32 = 2;

/// Download the whole stream, reconnecting after network drops ("peer disconnected", resets,
/// timeouts). Each reconnect asks for the bytes after what is already on disk (`Range`), so the
/// decoder just waits a moment and playback carries on where it was.
fn download(http: &Http, url: &str, dl: &Arc<Download>) -> Result<(), String> {
    with_retries(dl, |offset| download_from(http, url, dl, offset))
}

/// The reconnect loop of [`download`], around any `attempt(offset)` that appends from `offset`.
fn with_retries(dl: &Arc<Download>, mut attempt: impl FnMut(u64) -> Result<(), DownloadError>) -> Result<(), String> {
    let mut failures = 0u32;
    loop {
        let (before, total) = dl.state.lock().map(|s| (s.available, s.total)).unwrap_or((0, None));
        if total.is_some_and(|t| before > 0 && before >= t) {
            // Every byte arrived before the connection dropped; asking for more would get a 416.
            return Ok(());
        }
        let err = match attempt(before) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        if dl.cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        if !err.retryable {
            return Err(err.message);
        }
        let after = dl.state.lock().map(|s| s.available).unwrap_or(0);
        // Progress since the last failure means the connection works; start counting again.
        failures = if after > before { 1 } else { failures + 1 };
        let limit = if after == 0 { MAX_RETRIES_BEFORE_DATA } else { MAX_RETRIES };
        if failures > limit {
            return Err(format!("{} (gave up after {limit} reconnects)", err.message));
        }
        let wait = Duration::from_millis(500 * (1 << (failures - 1).min(4)));
        log::warn!("{}; reconnecting at byte {after} in {} ms (attempt {failures}/{MAX_RETRIES})", err.message, wait.as_millis());
        let until = std::time::Instant::now() + wait;
        while std::time::Instant::now() < until {
            if dl.cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

struct DownloadError {
    message: String,
    /// Network trouble worth reconnecting for (not 401/404, not a cache write error).
    retryable: bool,
}

impl DownloadError {
    fn retry(message: String) -> Self {
        Self { message, retryable: true }
    }
    fn fatal(message: String) -> Self {
        Self { message, retryable: false }
    }
}

/// One connection: request the bytes from `offset` on and append them until the stream ends.
fn download_from(http: &Http, url: &str, dl: &Arc<Download>, offset: u64) -> Result<(), DownloadError> {
    let (status, len, mut reader) = http.get_stream(url, Some(offset)).map_err(|e: PlexError| {
        // Network trouble, timeouts, 5xx and 429 are worth another try; a 4xx answer (a
        // transcoder refusing the request, a missing file) will not change.
        DownloadError { message: e.to_string(), retryable: e.is_transient() }
    })?;
    if !(200..=299).contains(&status) {
        return Err(DownloadError::retry(format!("HTTP {status}")));
    }
    log::debug!("audio download response {status} ({len:?} bytes) from byte {offset}");
    // 206: the body starts at `offset`. 200: the server ignored the range and sends everything,
    // so the bytes we already have are skipped.
    let skip = if status == 206 { 0 } else { offset };
    {
        let mut st = dl.state.lock().map_err(|_| DownloadError::fatal("state poisoned".into()))?;
        if st.total.is_none() {
            st.total = if status == 206 { len.map(|l| l + offset) } else { len };
        }
    }
    dl.wake.notify_all();
    append_body(dl, &mut reader, skip)?;
    let st = dl.state.lock().map_err(|_| DownloadError::fatal("state poisoned".into()))?;
    // A connection that closes early looks like a clean end; check against the length.
    match st.total {
        Some(total) if st.available < total => Err(DownloadError::retry(format!("download: connection closed at {} of {total} bytes", st.available))),
        _ => Ok(()),
    }
}

/// Append a response body to the download until it ends, dropping its first `skip` bytes.
fn append_body(dl: &Arc<Download>, reader: &mut dyn Read, mut skip: u64) -> Result<(), DownloadError> {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if dl.cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::fatal("cancelled".into()));
        }
        let n = reader.read(&mut buf).map_err(|e| DownloadError::retry(format!("download: {e}")))?;
        if n == 0 {
            return Ok(());
        }
        let mut chunk = &buf[..n];
        if skip > 0 {
            let k = (skip as usize).min(chunk.len());
            skip -= k as u64;
            chunk = &chunk[k..];
            if chunk.is_empty() {
                continue;
            }
        }
        {
            let mut st = dl.state.lock().map_err(|_| DownloadError::fatal("state poisoned".into()))?;
            let at = st.available;
            write_all_at(&st.file, chunk, at).map_err(|e| DownloadError::fatal(format!("cache write: {e}")))?;
            st.available += chunk.len() as u64;
            // Publish before waking so readers never see a stale length.
            drop(st);
        }
        dl.wake.notify_all();
    }
}

/// HTTP client for YouTube stream ranges (no Plex headers).
fn yt_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| crate::ytm::client::agent(Duration::from_secs(60)))
}

/// `bytes a-b/total` → total.
fn content_range_total(v: &str) -> Option<u64> {
    v.rsplit_once('/')?.1.trim().parse().ok()
}

/// A YouTube stream download in [`crate::ytm::stream::CHUNK`]-sized ranges.
struct YtFetch {
    url: String,
    user_agent: String,
    /// The client that resolved `url`.
    via: String,
    video_id: String,
    resolver: Arc<dyn StreamResolver>,
    /// How often the URL was resolved again after a 403.
    reresolves: u32,
    /// Bytes per range request.
    chunk: u64,
}

impl YtFetch {
    /// Fetch ranges from `offset` until the whole file is on disk.
    fn download_from(&mut self, dl: &Arc<Download>, mut offset: u64) -> Result<(), DownloadError> {
        loop {
            let total = dl.state.lock().ok().and_then(|s| s.total);
            if total.is_some_and(|t| offset >= t) {
                return Ok(());
            }
            let end = offset + self.chunk - 1;
            let end = total.map_or(end, |t| end.min(t - 1));
            let resp = yt_agent()
                .get(&self.url)
                .header("User-Agent", self.user_agent.as_str())
                .header("Range", format!("bytes={offset}-{end}"))
                .call()
                .map_err(|e| DownloadError::retry(format!("youtube download: {e}")))?;
            let status = resp.status().as_u16();
            match status {
                206 => {}
                // Expired or refused URL: resolve the song again, the refusing client going last
                // (the file is the same from every client, so the download goes on from `offset`).
                403 | 410 if self.reresolves < 2 => {
                    self.reresolves += 1;
                    log::info!("youtube stream URL for {} via {} refused (HTTP {status}) at byte {offset}; resolving again", self.video_id, self.via);
                    if status == 403 {
                        self.resolver.refused(&self.via);
                    }
                    let r = self.resolver.resolve(&self.video_id).map_err(DownloadError::fatal)?;
                    self.url = r.url;
                    self.user_agent = r.user_agent;
                    self.via = r.via;
                    continue;
                }
                s if s == 429 || s >= 500 => return Err(DownloadError::retry(format!("youtube download: HTTP {s}"))),
                s => return Err(DownloadError::fatal(format!("youtube download: HTTP {s}"))),
            }
            let range_total = resp.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(content_range_total);
            if let Ok(mut st) = dl.state.lock() {
                if st.total.is_none() {
                    st.total = range_total;
                }
            }
            dl.wake.notify_all();
            let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
            let before = dl.state.lock().map(|s| s.available).unwrap_or(offset);
            append_body(dl, &mut reader, 0)?;
            let after = dl.state.lock().map(|s| s.available).unwrap_or(before);
            if after == before {
                return Err(DownloadError::retry(format!("youtube download: empty range at byte {offset}")));
            }
            offset = after;
            if range_total.is_none() {
                // No length to aim for: a short range was the last one.
                if after - before < self.chunk {
                    return Ok(());
                }
            }
        }
    }
}

/// A running download of `path` that a new reader can share.
fn join_inflight(path: &Path) -> Option<Box<dyn MediaSource>> {
    let reg = registry().lock().ok()?;
    let dl = reg.get(path).and_then(Weak::upgrade)?;
    let reusable = !dl.cancel.load(Ordering::Relaxed) && !dl.invalid.load(Ordering::Relaxed) && dl.state.lock().map(|s| s.error.is_none()).unwrap_or(false);
    reusable.then(|| {
        log::debug!("joining in-flight download {}", path.display());
        Box::new(ProgressiveSource::new(dl, None)) as Box<dyn MediaSource>
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_download(data: &'static [u8]) -> Arc<Download> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let mut path = std::env::temp_dir();
        path.push(format!("plexdio-source-test-{}-{}.bin", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let file = OpenOptions::new().create(true).truncate(true).read(true).write(true).open(&path).unwrap();
        Arc::new(Download {
            state: Mutex::new(DownloadState { file, available: 0, total: Some(data.len() as u64), done: false, error: None }),
            wake: Condvar::new(),
            cancel: AtomicBool::new(false),
            invalid: AtomicBool::new(false),
            readers: AtomicUsize::new(0),
        })
    }

    #[test]
    fn progressive_read_blocks_then_delivers_full_file() {
        let data: &'static [u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let dl = test_download(data);
        let mut src = ProgressiveSource::new(dl.clone(), None);
        assert_eq!(src.total_bytes(), Some(data.len() as u64));

        let writer = {
            let dl = dl.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                let mut st = dl.state.lock().unwrap();
                st.file.write_all(&data[..10]).unwrap();
                st.available = 10;
                drop(st);
                dl.wake.notify_all();
                std::thread::sleep(Duration::from_millis(30));
                let mut st = dl.state.lock().unwrap();
                st.file.write_all(&data[10..]).unwrap();
                st.available = data.len() as u64;
                st.done = true;
                drop(st);
                dl.wake.notify_all();
            })
        };

        let mut buf = [0u8; 8];
        let n = src.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], &data[..n]);
        let mut all = Vec::new();
        src.read_to_end(&mut all).unwrap();
        assert_eq!(all, data[n..]);
        writer.join().unwrap();
    }

    #[test]
    fn seeking_back_re_reads_cached_bytes() {
        let data: &'static [u8] = b"abcdefghij";
        let dl = test_download(data);
        {
            let mut st = dl.state.lock().unwrap();
            st.file.write_all(data).unwrap();
            st.available = data.len() as u64;
            st.done = true;
        }
        let mut src = ProgressiveSource::new(dl, None);
        let mut buf = [0u8; 4];
        src.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"abcd");
        src.seek(SeekFrom::Start(2)).unwrap();
        src.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"cdef");
    }

    #[test]
    fn seeking_to_the_end_works_before_the_download_finishes() {
        // MP4 keeps its index at the end; the reader must be able to jump there as soon as the
        // response length is known.
        let data: &'static [u8] = b"0123456789";
        let dl = test_download(data);
        {
            let mut st = dl.state.lock().unwrap();
            st.file.write_all(&data[..4]).unwrap();
            st.available = 4;
        }
        let mut src = ProgressiveSource::new(dl.clone(), None);
        let pos = src.seek(SeekFrom::End(-2)).unwrap();
        assert_eq!(pos, 8);

        // The bytes arrive later; the read waits for them.
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            let mut st = dl.state.lock().unwrap();
            st.file.write_all(&data[4..]).unwrap();
            st.available = data.len() as u64;
            st.done = true;
            drop(st);
            dl.wake.notify_all();
        });
        let mut tail = String::new();
        src.read_to_string(&mut tail).unwrap();
        assert_eq!(tail, "89");
        writer.join().unwrap();
    }

    #[test]
    fn a_second_reader_shares_the_download_instead_of_cancelling_it() {
        // Dropping one reader must not stop the transfer another reader still needs.
        let data: &'static [u8] = b"shared-bytes";
        let dl = test_download(data);
        {
            let mut st = dl.state.lock().unwrap();
            st.file.write_all(data).unwrap();
            st.available = data.len() as u64;
            st.done = true;
        }
        let mut first = ProgressiveSource::new(dl.clone(), None);
        let mut second = ProgressiveSource::new(dl.clone(), None);
        let mut buf = [0u8; 6];
        first.read_exact(&mut buf).unwrap();
        drop(first);
        assert!(!dl.cancel.load(Ordering::Relaxed), "last reader still owns the download");
        second.seek(SeekFrom::Start(0)).unwrap();
        let mut all = Vec::new();
        second.read_to_end(&mut all).unwrap();
        assert_eq!(all, data);
        drop(second);
        assert!(dl.cancel.load(Ordering::Relaxed), "last reader cancels");
    }

    #[test]
    fn cancelled_download_stops_the_reader() {
        // Cancellation is checked by the download loop; a reader that is behind the writer must
        // not spin forever.
        let dl = test_download(b"x");
        dl.cancel.store(true, Ordering::Relaxed);
        let mut src = ProgressiveSource::new(dl, None);
        let mut buf = [0u8; 4];
        assert_eq!(src.read(&mut buf).unwrap(), 0);
    }

    #[test]
    fn not_audio_spots_error_pages_and_empty_bodies() {
        assert!(not_audio(b"").is_some());
        assert!(not_audio(b"  \r\n").is_some());
        assert!(not_audio(b"<!DOCTYPE html><html>").unwrap().contains("web page"));
        assert!(not_audio(b"\xEF\xBB\xBF <?xml version=\"1.0\"?><Response status=\"400\"/>").is_some());
        assert!(not_audio(b"{\"error\":\"transcode\"}").unwrap().contains("error message"));
        for audio in [&b"ID3\x04\x00"[..], b"\xFF\xFB\x90\x00", b"fLaC\x00", b"OggS\x00", b"RIFF\x24\x08", b"\x00\x00\x00\x20ftypM4A "] {
            assert_eq!(not_audio(audio), None, "{audio:?}");
        }
    }

    #[test]
    fn recorder_keeps_the_first_bytes_and_the_length() {
        let data: Vec<u8> = (0u8..64).collect();
        let (mut rec, seen) = Recorder::new(Box::new(std::io::Cursor::new(data.clone())));
        let mut buf = [0u8; 5];
        rec.read_exact(&mut buf).unwrap();
        rec.seek(SeekFrom::Start(40)).unwrap();
        rec.read_exact(&mut buf).unwrap();
        rec.seek(SeekFrom::Start(3)).unwrap();
        let mut rest = Vec::new();
        rec.read_to_end(&mut rest).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.head, data[..16], "head bytes in file order, despite the seeks");
        assert_eq!(seen.len, 64);
        assert_eq!(seen.hex_head(), "00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f");
        assert!(seen.read_error.is_none());
    }

    #[test]
    fn stop_urls_come_from_the_start_url() {
        let start = "https://h.plex.direct:32400/music/:/transcode/universal/start.mp3?path=%2Flibrary%2Fmetadata%2F7&session=plexdio-c1-7&X-Plex-Client-Identifier=c1&X-Plex-Token=t%2Bk";
        assert_eq!(transcode_session(start), Some("plexdio-c1-7"));
        assert_eq!(
            transcode_stop_url(start).as_deref(),
            Some("https://h.plex.direct:32400/video/:/transcode/universal/stop?session=plexdio-c1-7&X-Plex-Client-Identifier=c1&X-Plex-Token=t%2Bk")
        );
        assert_eq!(transcode_session("http://h/library/parts/1/2/a.flac?X-Plex-Token=t"), None);
        assert_eq!(transcode_stop_url("http://h/library/parts/1/2/a.flac?session=x"), None);
    }

    #[test]
    fn a_stop_never_cuts_off_a_transcode_that_reuses_the_session() {
        // Two downloads on one session (a reopen of the same song): the first one failing must
        // not stop the session the second still streams from.
        session_begin("race-a");
        session_begin("race-a");
        assert!(!session_end("race-a", true, || panic!("stopped a live session")));
        let mut stopped = false;
        assert!(session_end("race-a", true, || stopped = true));
        assert!(stopped, "the last failed download stops it");
        assert!(!session_end("race-b", false, || panic!("a finished download is not stopped")));

        // A start on a session being stopped waits until the stop went out.
        session_begin("race-c");
        let done = Arc::new(AtomicBool::new(false));
        let stopper = {
            let done = done.clone();
            std::thread::spawn(move || {
                session_end("race-c", true, || {
                    std::thread::sleep(Duration::from_millis(200));
                    done.store(true, Ordering::SeqCst);
                })
            })
        };
        while !sessions().0.lock().unwrap().stopping.contains("race-c") {
            std::thread::yield_now();
        }
        session_begin("race-c");
        assert!(done.load(Ordering::SeqCst), "the new transcode started only after the stop");
        assert!(stopper.join().unwrap());
        assert!(!session_end("race-c", false, || {}));
    }

    #[test]
    fn cache_keys_map_to_safe_filenames() {
        let cache = AudioCache::new(PathBuf::from("/tmp/plexdio-test"), 1 << 20, true);
        let p = cache.file_for("../evil key");
        assert_eq!(p.file_name().unwrap().to_str().unwrap(), "___evil_key.audio");
    }

    #[test]
    fn unused_hash_is_stable() {
        assert_eq!(hash_key("123"), hash_key("123"));
        assert_ne!(hash_key("123"), hash_key("124"));
    }

    #[test]
    fn enforce_limit_evicts_least_recently_played_first() {
        let dir = std::env::temp_dir().join(format!("plexdio-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = AudioCache::new(dir.clone(), 2500, true);
        let now = SystemTime::now();
        // 1 oldest .. 3 newest, 1000 bytes each; 4 is a partial download (no marker).
        for (id, age) in [(1, 300u64), (2, 200), (3, 100), (4, 0)] {
            let path = dir.join(format!("{id}_flac.audio"));
            std::fs::write(&path, vec![0u8; 1000]).unwrap();
            File::options().write(true).open(&path).unwrap().set_modified(now - Duration::from_secs(age)).unwrap();
            if id != 4 {
                File::create(path.with_extension("done")).unwrap();
            }
        }
        cache.scan();
        assert_eq!(cache.cached_ids(), HashSet::from([1, 2, 3]));
        let g = cache.generation();
        cache.enforce_limit();
        // 4000 bytes against 2500: the two least recently played go, the partial stays.
        assert!(!dir.join("1_flac.audio").exists() && !dir.join("1_flac.done").exists());
        assert!(!dir.join("2_flac.audio").exists());
        assert!(dir.join("3_flac.audio").exists() && dir.join("4_flac.audio").exists());
        assert_eq!(cache.cached_ids(), HashSet::from([3]));
        assert_ne!(cache.generation(), g);
        cache.set_limits(1, true);
        cache.enforce_limit();
        assert!(!dir.join("3_flac.audio").exists() && dir.join("4_flac.audio").exists());
        cache.clear().unwrap();
        assert!(cache.cached_ids().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct FixedResolver(String);

    impl StreamResolver for FixedResolver {
        fn resolve(&self, _video_id: &str) -> Result<ResolvedStream, String> {
            Ok(ResolvedStream { url: self.0.clone(), user_agent: "test".into(), duration_ms: None, via: "test".into() })
        }
    }

    #[test]
    fn youtube_streams_download_in_bounded_ranges() {
        let mock = mockplex::MockServer::start(mockplex::MockConfig::default()).unwrap();
        let want = mockplex::library::audio_by_name("t03.m4a").unwrap().bytes;
        let url = format!("{}/ytm/videoplayback/ytMockSong1?itag=140", mock.url);
        let dl = test_download(b"");
        dl.state.lock().unwrap().total = None;
        let mut yt = YtFetch { url: url.clone(), user_agent: "test".into(), via: "test".into(), video_id: "ytMockSong1".into(), resolver: Arc::new(FixedResolver(url)), reresolves: 0, chunk: 4096 };
        with_retries(&dl, |off| yt.download_from(&dl, off)).unwrap();
        let st = dl.state.lock().unwrap();
        assert_eq!(st.total, Some(want.len() as u64), "the length came from Content-Range");
        assert_eq!(st.available, want.len() as u64);
        let mut got = vec![0u8; want.len()];
        assert_eq!(read_at(&st.file, &mut got, 0).unwrap(), want.len());
        assert_eq!(got, want);
        let chunks = want.len().div_ceil(4096) as u32;
        assert_eq!(mock.with_ytm(|y| y.stream_calls["ytMockSong1"]), chunks, "one request per range");
    }
}
