//! Playback engine: a dedicated thread owns the decoder, the mixer and the output sink.
//! The UI talks to it through a command channel and polls a shared [`PlaybackStatus`].
//!
//! The mixer renders sample-exact audio: gapless transitions concatenate the decoders with no
//! inserted silence, and crossfades overlap exactly `crossfade_ms` of equal-power mix.

use super::decode::TrackDecoder;
use super::eq::{Equalizer, BAND_COUNT};
use super::gain::{limit, track_gain};
use super::sink::{default_output_name, open_output, NullSink, Sink};
use super::source::{AudioCache, Origin, Recorder, SourceSpec};
use crate::config::RepeatMode;
use crate::plex::http::Http;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BLOCK_FRAMES: usize = 1024;
/// Unplayable tracks skipped in a row before playback stops (a full pass of a shorter queue
/// stops sooner). Keeps a queue of broken tracks from spinning.
const MAX_SKIPS: usize = 5;
/// Keep the device ring at least this full.
const TARGET_BUFFER: usize = 4096;
/// Frames are rendered up to this far ahead of the play position.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Idle,
    Playing,
    Paused,
}

#[derive(Clone, Debug)]
pub struct TrackSpec {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    /// Plex `gain` (dB) and `albumGain`; `None` means no loudness data.
    pub gain_db: Option<f32>,
    pub album_gain_db: Option<f32>,
    /// Relative likelihood of being picked by smart shuffle (rating and play count).
    pub weight: f32,
    pub source: SourceSpec,
    /// Tried once when `source` will not open: the server's MP3 transcode of the song (for an
    /// original file or download this build cannot read).
    pub fallback: Option<SourceSpec>,
}

impl TrackSpec {
    pub(crate) fn ext_hint(&self) -> Option<&str> {
        match &self.source {
            SourceSpec::Local(path) => Path::new(path).extension().and_then(|e| e.to_str()),
            // The server transcoder always produces MP3; direct streams keep their part extension.
            SourceSpec::Http { url, .. } if url.contains("/transcode/") => Some("mp3"),
            SourceSpec::Http { key, .. } => key.rsplit_once('.').map(|(_, ext)| ext),
            SourceSpec::YouTube { .. } => Some("m4a"),
        }
    }

    fn info(&self) -> TrackInfo {
        TrackInfo {
            id: self.id,
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            duration_ms: self.duration_ms,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackInfo {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
}

/// How the playing track reaches the speakers (for the Track info dialog).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamInfo {
    /// Converted by the server's transcoder, at this bitrate cap.
    pub transcode_kbps: Option<u32>,
    /// Played from a file on this computer (a download), not streamed.
    pub local: bool,
    /// Sample rate of the decoded file and of the output device.
    pub source_rate: u32,
    pub out_rate: u32,
    /// File type the decoder was given ("flac", "mp3", ...).
    pub format: Option<String>,
}

impl StreamInfo {
    fn of(a: &Active) -> Self {
        let transcode_kbps = match &a.spec.source {
            SourceSpec::Http { url, .. } if url.contains("/transcode/") => url
                .split(['?', '&'])
                .find_map(|kv| kv.strip_prefix("maxAudioBitrate="))
                .and_then(|v| v.parse().ok()),
            _ => None,
        };
        Self {
            transcode_kbps,
            local: matches!(a.spec.source, SourceSpec::Local(_)),
            source_rate: a.decoder.sample_rate(),
            out_rate: a.decoder.out_rate(),
            format: a.spec.ext_hint().map(str::to_ascii_lowercase),
        }
    }
}

/// One entry of the queue as shown to the UI: the queue slot (`index`) and whether it is the
/// track playing right now.
#[derive(Clone, Debug)]
pub struct QueueEntry {
    pub index: usize,
    pub current: bool,
    pub info: TrackInfo,
}

#[derive(Clone, Debug)]
pub struct PlaybackStatus {
    pub state: PlayState,
    pub track: Option<TrackInfo>,
    pub index: usize,
    pub queue_len: usize,
    /// Position in the current track.
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    pub muted: bool,
    pub sink: String,
    pub sink_real: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// Queue snapshot in play order, rebuilt only when the queue changes.
    pub queue: Arc<Vec<QueueEntry>>,
    pub queue_gen: u64,
    pub error: Option<String>,
    /// Stream details of the playing track.
    pub stream: Option<StreamInfo>,
}

impl Default for PlaybackStatus {
    fn default() -> Self {
        Self {
            state: PlayState::Idle,
            track: None,
            index: 0,
            queue_len: 0,
            position_ms: 0,
            duration_ms: 0,
            volume: 1.0,
            muted: false,
            sink: "—".into(),
            sink_real: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            queue: Arc::new(Vec::new()),
            queue_gen: 0,
            error: None,
            stream: None,
        }
    }
}

/// Slider position (0..=1) to linear gain. Loudness is roughly logarithmic in gain, so a
/// linear slider puts every quiet level in its bottom few percent; a cubic curve spreads
/// them out (0.5 ≈ -18 dB, 0.1 = -60 dB) and still reaches true silence at 0.
pub fn volume_gain(position: f32) -> f32 {
    let p = position.clamp(0.0, 1.0);
    p * p * p
}

/// Inverse of [`volume_gain`].
pub fn volume_from_gain(gain: f32) -> f32 {
    gain.clamp(0.0, 1.0).cbrt()
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub volume: f32,
    pub muted: bool,
    pub crossfade_ms: u32,
    pub normalization: bool,
    pub eq_enabled: bool,
    /// Gain per equaliser band in dB (see [`super::eq::BANDS`]).
    pub eq_gains: [f32; BAND_COUNT],
    /// Output device name; `None` follows the Windows default.
    pub output_device: Option<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self { volume: 1.0, muted: false, crossfade_ms: 0, normalization: true, eq_enabled: false, eq_gains: [0.0; BAND_COUNT], output_device: None }
    }
}

pub enum Command {
    PlayPlaylist(Vec<TrackSpec>, usize),
    /// Append tracks to the end of the queue.
    Enqueue(Vec<TrackSpec>),
    /// Insert tracks right after the current one.
    InsertNext(Vec<TrackSpec>),
    /// Remove the entry at this position of the play order (the current one is never removed).
    RemoveAt(usize),
    /// Move an entry within the play order.
    MoveInOrder(usize, usize),
    /// Drop everything after the current track.
    ClearUpcoming,
    SetShuffle(bool),
    SetRepeat(RepeatMode),
    PlayPause,
    Pause,
    Resume,
    Next,
    Prev,
    Seek(u64),
    SetVolume(f32),
    SetMuted(bool),
    SetCrossfade(u32),
    SetNormalization(bool),
    /// Equaliser on/off and band gains in dB.
    SetEq(bool, [f32; BAND_COUNT]),
    /// Switch output to the named device; `None` follows the Windows default.
    SetOutputDevice(Option<String>),
    /// Replace the queue and load the given queue slot at `position_ms`, paused (session resume).
    Restore(Vec<TrackSpec>, usize, u64),
    Stop,
    Shutdown,
}

struct Active {
    spec: TrackSpec,
    decoder: TrackDecoder,
    gain: f32,
    /// Frames left at the output rate, when the container reports a duration.
    frames_left: Option<u64>,
    total_frames: Option<u64>,
    /// Frames already mixed from this track during a crossfade.
    fade_pos: u64,
    fade_len: u64,
    /// Playing from `fallback` because the original source would not open.
    fell_back: bool,
}

impl Active {
    fn read(&mut self, frames: usize) -> Result<Vec<f32>, String> {
        let mut out = Vec::with_capacity(frames * 2);
        while out.len() < frames * 2 {
            let want = frames - out.len() / 2;
            let block = self.decoder.next_block(want).map_err(|e| e.to_string())?;
            if block.is_empty() {
                break;
            }
            out.extend_from_slice(&block);
        }
        Ok(out)
    }

    fn info(&self) -> TrackInfo {
        self.spec.info()
    }
}

/// Open `source` and probe it. On failure the warning says what was actually received (where
/// from, how many bytes, the first bytes in hex) so a report shows at a glance whether it was an
/// error page, an empty transcode or an unsupported format. Never logs the URL (it has the token).
fn open_decoder(cache: &AudioCache, http: &Http, spec: &TrackSpec, rate: u32) -> Result<TrackDecoder, (Origin, String)> {
    let (source, origin) = cache.open_traced(http, &spec.source).map_err(|e| (Origin::Stream, e))?;
    let (recorder, seen) = Recorder::new(source);
    TrackDecoder::open(Box::new(recorder), spec.ext_hint(), rate).map_err(|e| {
        let seen = seen.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        let from = match origin {
            Origin::Local => "local file",
            Origin::CacheHit => match source_kind(&spec.source) {
                "transcode" => "transcode, cache hit",
                "youtube" => "youtube, cache hit",
                _ => "direct, cache hit",
            },
            Origin::Stream => source_kind(&spec.source),
        };
        log::warn!(
            "probe failed for “{}” ({from}, hint {}): {} bytes, head [{}]: {e}{}",
            spec.title,
            spec.ext_hint().unwrap_or("none"),
            seen.len,
            seen.hex_head(),
            seen.read_error.as_deref().map(|r| format!(" (read error: {r})")).unwrap_or_default()
        );
        // A failed download ends the probe early and hides behind "no suitable format reader".
        let message = match seen.read_error {
            Some(r) if r.starts_with("the server sent") => r,
            Some(r) => format!("download failed: {r}"),
            None => e.to_string(),
        };
        (origin, message)
    })
}

fn open_active(cache: &AudioCache, http: &Http, spec: &TrackSpec, rate: u32, normalization: bool, crossfade_ms: u32) -> Result<Active, String> {
    let e = match open_source(cache, http, spec, rate) {
        Ok(decoder) => return Ok(make_active(spec.clone(), decoder, rate, normalization, crossfade_ms, false)),
        Err(e) => e,
    };
    let Some(fallback) = spec.fallback.clone() else { return Err(e) };
    log::warn!("“{}” would not open ({e}); trying the server's MP3 transcoder", spec.title);
    let alt = TrackSpec { source: fallback, fallback: None, ..spec.clone() };
    match open_source(cache, http, &alt, rate) {
        Ok(decoder) => Ok(make_active(alt, decoder, rate, normalization, crossfade_ms, true)),
        Err(e2) if e2 == e => Err(format!("{e} (also through the transcoder)")),
        Err(e2) => Err(format!("{e}; through the transcoder: {e2}")),
    }
}

/// Open one source of a track; a broken cache entry is dropped (and a broken cache hit is
/// downloaded again once).
fn open_source(cache: &AudioCache, http: &Http, spec: &TrackSpec, rate: u32) -> Result<TrackDecoder, String> {
    let decoder = match open_decoder(cache, http, spec, rate) {
        Ok(d) => d,
        Err((origin, e)) => {
            // Whatever is cached for this track is bad: drop it so a retry downloads it again.
            cache.invalidate(&spec.source);
            if origin != Origin::CacheHit {
                return Err(e);
            }
            log::info!("cached copy of “{}” is broken; downloading it again", spec.title);
            open_decoder(cache, http, spec, rate).map_err(|(_, e)| {
                cache.invalidate(&spec.source);
                e
            })?
        }
    };
    log::debug!("opened {} ({}) at {} Hz", spec.title, spec.ext_hint().unwrap_or("?"), rate);
    Ok(decoder)
}

/// A track's length for the timeline, first known of: the metadata, the resolved stream
/// (`approxDurationMs` or size / bitrate), the decoder's frame count. 0 = still unknown.
pub fn fallback_duration(meta_ms: u64, resolved_ms: Option<u64>, total_frames: Option<u64>, out_rate: u32) -> u64 {
    if meta_ms > 0 {
        return meta_ms;
    }
    if let Some(d) = resolved_ms.filter(|&d| d > 0) {
        return d;
    }
    match (total_frames, out_rate) {
        (Some(f), r) if f > 0 && r > 0 => f * 1000 / r as u64,
        _ => 0,
    }
}

fn make_active(spec: TrackSpec, decoder: TrackDecoder, rate: u32, normalization: bool, crossfade_ms: u32, fell_back: bool) -> Active {
    let total_frames = decoder.total_frames();
    let fade_len = if crossfade_ms == 0 || total_frames.is_none() {
        0
    } else {
        (crossfade_ms as u64 * rate as u64) / 1000
    };
    let gain = track_gain(spec.gain_db, spec.album_gain_db, normalization);
    Active { spec, decoder, gain, frames_left: total_frames, total_frames, fade_pos: 0, fade_len, fell_back }
}

pub struct PlayerCore {
    sink: Box<dyn Sink>,
    rate: u32,
    cache: AudioCache,
    http: Http,
    queue: Vec<TrackSpec>,
    /// Play order: a permutation of queue slots. Identity when shuffle is off.
    order: Vec<usize>,
    /// Position within `order` of the track playing (or about to play).
    pos: usize,
    shuffle: bool,
    repeat: RepeatMode,
    rng: Rng,
    /// Queue cache for the UI; rebuilt only when something changes.
    snapshot: Arc<Vec<QueueEntry>>,
    snapshot_gen: u64,
    snapshot_dirty: bool,
    current: Option<Active>,
    /// Prefetched next track and the play-order position it belongs to.
    next: Option<Active>,
    next_pos: Option<usize>,
    prefetch: Option<(usize, Receiver<Result<Active, String>>)>,
    /// A prefetch that could not open its track: (play-order position, queue slot, error).
    next_failed: Option<(usize, usize, String)>,
    /// Tracks that failed in a row; reset once a track plays for a second or the user acts.
    failures: usize,
    crossfade_ms: u32,
    normalization: bool,
    volume: f32,
    muted: bool,
    state: PlayState,
    error: Option<String>,
    frames_played: u64,
    sink_name: String,
    sink_real: bool,
    eq: Equalizer,
    /// Samples for the visualiser.
    scope: super::scope::SharedScope,
}

impl PlayerCore {
    pub fn new(sink: Box<dyn Sink>, cache: AudioCache, http: Http, cfg: EngineConfig) -> Self {
        let rate = sink.sample_rate();
        let sink_name = sink.name();
        let sink_real = sink.is_real();
        let mut core = Self {
            sink,
            rate,
            cache,
            http,
            queue: Vec::new(),
            order: Vec::new(),
            pos: 0,
            shuffle: false,
            repeat: RepeatMode::Off,
            rng: Rng(seed()),
            snapshot: Arc::new(Vec::new()),
            snapshot_gen: 0,
            snapshot_dirty: false,
            current: None,
            next: None,
            next_pos: None,
            prefetch: None,
            next_failed: None,
            failures: 0,
            crossfade_ms: cfg.crossfade_ms,
            normalization: cfg.normalization,
            volume: cfg.volume,
            muted: cfg.muted,
            state: PlayState::Idle,
            error: None,
            frames_played: 0,
            sink_name,
            sink_real,
            eq: Equalizer::new(rate),
            scope: super::scope::shared(rate),
        };
        core.eq.set(cfg.eq_enabled, cfg.eq_gains);
        core.apply_volume();
        core
    }

    pub fn sink_rate(&self) -> u32 {
        self.rate
    }

    /// True when the output device went away and should be reopened.
    pub fn sink_lost(&self) -> bool {
        self.sink.lost()
    }

    /// Move playback to another output. Audio still queued on the old device is dropped; when
    /// the sample rate differs the current track is reopened at the position heard last.
    pub fn replace_sink(&mut self, sink: Box<dyn Sink>) {
        let position_ms = self.position_ms();
        self.sink.flush();
        self.sink = sink;
        self.sink_name = self.sink.name();
        self.sink_real = self.sink.is_real();
        let rate = self.sink.sample_rate();
        if rate != self.rate {
            self.rate = rate;
            self.eq.set_rate(rate);
            self.next = None;
            self.next_pos = None;
            self.prefetch = None;
            if let Some(cur) = self.current.take() {
                match open_active(&self.cache, &self.http, &cur.spec, rate, self.normalization, self.crossfade_ms) {
                    Ok(mut active) => {
                        let frames = position_ms.saturating_mul(rate as u64) / 1000;
                        if let Err(e) = active.decoder.seek(position_ms) {
                            log::warn!("cannot restore position after output change: {e}");
                        } else {
                            active.frames_left = active.total_frames.map(|t| t.saturating_sub(frames));
                        }
                        self.current = Some(active);
                        self.frames_played = frames;
                    }
                    Err(e) => {
                        if let Some(next) = self.note_failure(&cur.spec, &e) {
                            self.start_from(next);
                        }
                    }
                }
            }
        }
        self.apply_volume();
        if self.state == PlayState::Paused {
            self.sink.pause();
        }
        self.spawn_prefetch();
    }

    fn apply_volume(&mut self) {
        let v = if self.muted { 0.0 } else { volume_gain(self.volume) };
        self.sink.set_volume(v);
    }

    pub fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::PlayPlaylist(tracks, index) => self.play_playlist(tracks, index),
            Command::Enqueue(tracks) => self.enqueue(tracks),
            Command::InsertNext(tracks) => self.insert_next(tracks),
            Command::RemoveAt(order_pos) => self.remove_at(order_pos),
            Command::MoveInOrder(from, to) => self.move_in_order(from, to),
            Command::ClearUpcoming => self.clear_upcoming(),
            Command::SetShuffle(on) => self.set_shuffle(on),
            Command::SetRepeat(mode) => self.set_repeat(mode),
            Command::Restore(tracks, index, position_ms) => self.restore(tracks, index, position_ms),
            Command::PlayPause => match self.state {
                PlayState::Playing => self.pause(),
                PlayState::Paused => self.resume(),
                PlayState::Idle => {
                    if !self.order.is_empty() {
                        self.start_pos(self.pos.min(self.order.len() - 1));
                    }
                }
            },
            Command::Pause => self.pause(),
            Command::Resume => self.resume(),
            Command::Next => match self.manual_next_pos() {
                Some(p) => self.start_pos(p),
                None => self.finish_queue(),
            },
            Command::Prev => {
                // Within the first seconds, go to the previous track; otherwise restart this one.
                if self.position_ms() > 3_000 || self.pos == 0 {
                    if let Some(cur) = self.current.as_mut() {
                        let _ = cur.decoder.seek(0);
                        cur.frames_left = cur.total_frames;
                        cur.fade_pos = 0;
                        self.frames_played = 0;
                        self.sink.flush();
                    }
                } else {
                    self.start_pos(self.pos - 1);
                }
            }
            Command::Seek(ms) => self.seek(ms),
            Command::SetVolume(v) => {
                self.volume = v.clamp(0.0, 1.0);
                self.apply_volume();
            }
            Command::SetMuted(m) => {
                self.muted = m;
                self.apply_volume();
            }
            Command::SetCrossfade(ms) => {
                self.crossfade_ms = ms.min(12_000);
                let fade = (self.crossfade_ms as u64 * self.rate as u64) / 1000;
                for a in [self.current.as_mut(), self.next.as_mut()].into_iter().flatten() {
                    a.fade_len = if a.total_frames.is_some() { fade } else { 0 };
                    if a.fade_pos > a.fade_len {
                        a.fade_pos = 0;
                    }
                }
            }
            Command::SetNormalization(on) => {
                self.normalization = on;
                for a in [self.current.as_mut(), self.next.as_mut()].into_iter().flatten() {
                    a.gain = track_gain(a.spec.gain_db, a.spec.album_gain_db, on);
                }
            }
            Command::SetEq(on, gains) => self.eq.set(on, gains),
            // Opening devices happens on the engine thread loop, which owns the output stream.
            Command::SetOutputDevice(_) => {}
            Command::Stop => {
                self.sink.flush();
                self.current = None;
                self.next = None;
                self.prefetch = None;
                self.state = PlayState::Idle;
                self.frames_played = 0;
            }
            Command::Shutdown => {}
        }
    }

    fn play_playlist(&mut self, tracks: Vec<TrackSpec>, index: usize) {
        self.queue = tracks;
        self.order = (0..self.queue.len()).collect();
        self.pos = index.min(self.queue.len().saturating_sub(1));
        if self.shuffle && !self.order.is_empty() {
            // Keep the requested track first, then shuffle the rest.
            let mut rest = self.order.clone();
            let start = rest.remove(self.pos);
            weighted_shuffle(&mut rest, &self.queue, &mut self.rng);
            rest.insert(0, start);
            self.order = rest;
            self.pos = 0;
        }
        self.reset_playback();
        if self.queue.is_empty() {
            self.state = PlayState::Idle;
            self.snapshot_dirty = true;
            return;
        }
        self.start_pos(self.pos);
    }

    /// Replace the queue and load a paused track at a saved position (session resume).
    fn restore(&mut self, tracks: Vec<TrackSpec>, index: usize, position_ms: u64) {
        let wanted = tracks.get(index).map(|t| t.id);
        self.play_playlist(tracks, index);
        if self.current.as_ref().map(|c| c.spec.id) != wanted {
            // The saved track could not be opened and was skipped: start the next one paused,
            // from the beginning.
            self.pause();
            return;
        }
        let Some(cur) = self.current.as_mut() else { return };
        if let Err(e) = cur.decoder.seek(position_ms) {
            log::warn!("cannot resume at {position_ms} ms: {e}");
            return;
        }
        let frames = position_ms.saturating_mul(self.rate as u64) / 1000;
        cur.frames_left = cur.total_frames.map(|t| t.saturating_sub(frames));
        cur.fade_pos = 0;
        self.frames_played = frames;
        self.sink.flush();
        self.pause();
    }

    fn reset_playback(&mut self) {
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        self.current = None;
        self.error = None;
        self.sink.flush();
        self.snapshot_dirty = true;
    }

    fn enqueue(&mut self, tracks: Vec<TrackSpec>) {
        if tracks.is_empty() {
            return;
        }
        let base = self.queue.len();
        // Adding to an idle player (nothing loaded or the queue ran out) starts playing.
        let start = (self.current.is_none() && self.state == PlayState::Idle).then_some(base);
        self.queue.extend(tracks);
        self.order.extend(base..self.queue.len());
        self.snapshot_dirty = true;
        if let Some(pos) = start {
            self.start_pos(pos);
        } else {
            self.spawn_prefetch();
        }
    }

    fn insert_next(&mut self, tracks: Vec<TrackSpec>) {
        if tracks.is_empty() {
            return;
        }
        let base = self.queue.len();
        let idle = self.current.is_none() && self.state == PlayState::Idle;
        self.queue.extend(tracks);
        let at = if self.order.is_empty() { 0 } else { self.pos + 1 };
        let inserted: Vec<usize> = (base..self.queue.len()).collect();
        self.order.splice(at..at, inserted);
        // The prefetched track is no longer next in line.
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        self.snapshot_dirty = true;
        if idle {
            self.start_pos(at);
        } else {
            self.spawn_prefetch();
        }
    }

    fn remove_at(&mut self, order_pos: usize) {
        if order_pos >= self.order.len() || order_pos == self.pos {
            return;
        }
        let slot = self.order.remove(order_pos);
        self.queue.remove(slot);
        for q in &mut self.order {
            if *q > slot {
                *q -= 1;
            }
        }
        if order_pos < self.pos {
            self.pos -= 1;
        }
        self.snapshot_dirty = true;
        // A removal can invalidate the prefetched track.
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        if self.state == PlayState::Playing {
            self.spawn_prefetch();
        }
    }

    fn move_in_order(&mut self, from: usize, to: usize) {
        if from >= self.order.len() || to >= self.order.len() || from == to || from == self.pos || to == self.pos {
            return;
        }
        let item = self.order.remove(from);
        self.order.insert(to, item);
        // Keep `pos` on the same slot.
        if from < self.pos && to >= self.pos {
            self.pos -= 1;
        } else if from > self.pos && to <= self.pos {
            self.pos += 1;
        }
        self.snapshot_dirty = true;
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        if self.state == PlayState::Playing {
            self.spawn_prefetch();
        }
    }

    fn clear_upcoming(&mut self) {
        if self.pos + 1 >= self.order.len() {
            return;
        }
        let drop_from = self.pos + 1;
        let dropped: std::collections::HashSet<usize> = self.order.drain(drop_from..).collect();
        self.queue = std::mem::take(&mut self.queue)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !dropped.contains(i))
            .map(|(_, s)| s)
            .collect();
        // Reindex the remaining slots (they are all before the dropped ones in play order).
        let mut remap = std::collections::HashMap::new();
        let mut next = 0usize;
        for i in 0..self.order.len() + dropped.len() {
            if !dropped.contains(&i) {
                remap.insert(i, next);
                next += 1;
            }
        }
        for q in &mut self.order {
            *q = remap[&*q];
        }
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        self.snapshot_dirty = true;
    }

    fn set_shuffle(&mut self, on: bool) {
        if self.shuffle == on {
            return;
        }
        self.shuffle = on;
        let cur = self.cur_slot();
        if on {
            let mut rest: Vec<usize> = (0..self.queue.len()).filter(|i| Some(*i) != cur).collect();
            weighted_shuffle(&mut rest, &self.queue, &mut self.rng);
            let mut order = Vec::with_capacity(self.queue.len());
            if let Some(c) = cur {
                order.push(c);
            }
            order.extend(rest);
            self.order = order;
            self.pos = 0;
        } else {
            self.order = (0..self.queue.len()).collect();
            self.pos = cur.unwrap_or(0);
        }
        self.snapshot_dirty = true;
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        self.spawn_prefetch();
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    /// Queue slot of the current track.
    fn cur_slot(&self) -> Option<usize> {
        self.order.get(self.pos).copied()
    }

    /// Next position when the current track ends by itself (repeat-aware).
    fn auto_next_pos(&self) -> Option<usize> {
        if self.repeat == RepeatMode::One {
            return Some(self.pos);
        }
        if self.pos + 1 < self.order.len() {
            Some(self.pos + 1)
        } else if self.repeat == RepeatMode::All && !self.order.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    /// Next position for the Next button: repeat-one does not trap the user on one track.
    fn manual_next_pos(&self) -> Option<usize> {
        if self.pos + 1 < self.order.len() {
            Some(self.pos + 1)
        } else if self.repeat != RepeatMode::Off && !self.order.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    /// Play the track at `pos` in play order because the user asked for it: earlier failures
    /// no longer count and their message goes away.
    fn start_pos(&mut self, pos: usize) {
        self.failures = 0;
        self.error = None;
        self.start_from(pos);
    }

    /// Open the track at `pos`; an unplayable one is skipped for the next in play order, up to
    /// [`MAX_SKIPS`] in a row.
    fn start_from(&mut self, mut pos: usize) {
        loop {
            if pos >= self.order.len() {
                self.finish_queue();
                return;
            }
            self.pos = pos;
            self.current = None;
            self.next = None;
            self.next_pos = None;
            self.prefetch = None;
            self.snapshot_dirty = true;
            let slot = self.order[pos];
            let spec = self.queue[slot].clone();
            match open_active(&self.cache, &self.http, &spec, self.rate, self.normalization, self.crossfade_ms) {
                Ok(active) => {
                    log::info!("playing {} — {} ({})", active.spec.title, active.spec.artist, source_kind(&active.spec.source));
                    self.remember_fallback(slot, &active);
                    self.current = Some(active);
                    self.frames_played = 0;
                    self.state = PlayState::Playing;
                    self.sink.resume();
                    self.spawn_prefetch();
                    return;
                }
                Err(e) => match self.note_failure(&spec, &e) {
                    Some(next) => pos = next,
                    None => return,
                },
            }
        }
    }

    /// A track that only played through its fallback keeps using it (no second failed attempt
    /// at the original when it comes round again).
    fn remember_fallback(&mut self, slot: usize, active: &Active) {
        if let Some(q) = self.queue.get_mut(slot).filter(|q| active.fell_back && q.id == active.spec.id) {
            q.source = active.spec.source.clone();
            q.fallback = None;
        }
    }

    /// Where to go after an unplayable track: forward in play order, wrapping only when repeat
    /// is on (repeat-one must not retry the same broken track).
    fn skip_next_pos(&self) -> Option<usize> {
        self.manual_next_pos()
    }

    /// Count a track that could not be played. Returns the position to try next, or `None` once
    /// playback stopped (end of the queue, or too many failures in a row) with the error shown.
    fn note_failure(&mut self, spec: &TrackSpec, err: &str) -> Option<usize> {
        self.failures += 1;
        log::warn!("cannot play “{}” ({}): {err}", spec.title, source_kind(&spec.source));
        let reason = short_reason(err);
        let cap = MAX_SKIPS.min(self.order.len()).max(1);
        let next = self.skip_next_pos();
        if self.failures >= cap || next.is_none() {
            let message = if self.failures > 1 {
                format!("Stopped: {} songs in a row could not be played. Last: “{}”: {reason}", self.failures, spec.title)
            } else {
                format!("Cannot play “{}”: {reason}", spec.title)
            };
            self.fail(message);
            return None;
        }
        self.error = Some(format!("Skipped “{}”: {reason}", spec.title));
        log::info!("skipping to the next track ({} failed in a row)", self.failures);
        next
    }

    fn spawn_prefetch(&mut self) {
        if self.prefetch.is_some() || self.next.is_some() || self.state != PlayState::Playing {
            return;
        }
        let Some(next_pos) = self.auto_next_pos() else { return };
        let Some(slot) = self.order.get(next_pos).copied() else { return };
        if self.next_failed.as_ref().is_some_and(|(p, s, _)| *p == next_pos && *s == slot) {
            return;
        }
        let spec = self.queue[slot].clone();
        let (tx, rx) = mpsc::channel();
        let cache = self.cache.clone();
        let http = self.http.clone();
        let rate = self.rate;
        let normalization = self.normalization;
        let crossfade = self.crossfade_ms;
        log::debug!("prefetching #{} {}", next_pos, spec.title);
        let spawned = std::thread::Builder::new().name("audio-prefetch".into()).spawn(move || {
            let _ = tx.send(open_active(&cache, &http, &spec, rate, normalization, crossfade));
        });
        if spawned.is_ok() {
            self.prefetch = Some((next_pos, rx));
        }
    }

    fn poll_prefetch(&mut self) {
        let Some((next_pos, rx)) = self.prefetch.take() else { return };
        match rx.try_recv() {
            Ok(Ok(active)) => {
                if let Some(slot) = self.order.get(next_pos).copied() {
                    self.remember_fallback(slot, &active);
                }
                if Some(next_pos) == self.auto_next_pos() && self.next.is_none() {
                    log::debug!("prefetch ready #{} {}", next_pos, active.spec.title);
                    self.next = Some(active);
                    self.next_pos = Some(next_pos);
                } else {
                    log::debug!("dropping stale prefetch #{} (now #{})", next_pos, self.pos);
                }
            }
            Ok(Err(e)) => {
                log::warn!("prefetch of #{next_pos} failed: {e}");
                if let Some(slot) = self.order.get(next_pos).copied() {
                    self.next_failed = Some((next_pos, slot, e));
                }
            }
            Err(TryRecvError::Empty) => self.prefetch = Some((next_pos, rx)),
            Err(TryRecvError::Disconnected) => {}
        }
    }

    /// Mix the current track, promoting the next one at its end. Returns when the queue ends.
    fn produce(&mut self, want: usize) -> Result<Vec<f32>, String> {
        let mut out = Vec::with_capacity(want * 2);
        let mut left = want;
        let mut guard = 0;
        while left > 0 && guard < 16 {
            guard += 1;
            let Some(mut cur) = self.current.take() else { break };
            let before = out.len();
            let mut next_frames_played = 0u64;
            let mut ended = false;

            let fade_active = cur.fade_len > 0 && self.next.is_some() && cur.frames_left.is_some_and(|l| l <= cur.fade_len);
            if fade_active {
                let fade_left = cur.fade_len.saturating_sub(cur.fade_pos);
                let avail = cur.frames_left.unwrap_or(0).min(fade_left) as usize;
                let k = left.min(avail);
                let a = cur.read(k)?;
                let n = a.len() / 2;
                if n == 0 {
                    ended = true;
                } else {
                    let gain_cur = cur.gain;
                    let b = match self.next.as_mut().map(|nx| nx.read(n)) {
                        Some(Ok(b)) => b,
                        Some(Err(e)) => {
                            // The incoming track broke: let this one finish on its own.
                            if let (Some(nx), Some(p)) = (self.next.take(), self.next_pos.take()) {
                                log::warn!("next track failed during the crossfade: {e}");
                                if let Some(slot) = self.order.get(p).copied() {
                                    self.next_failed = Some((p, slot, e));
                                }
                                drop(nx);
                            }
                            Vec::new()
                        }
                        None => Vec::new(),
                    };
                    let m = n.min(b.len() / 2);
                    let gain_next = self.next.as_ref().map_or(1.0, |nx| nx.gain);
                    for i in 0..m {
                        let t = (cur.fade_pos + i as u64 + 1) as f32 / cur.fade_len as f32;
                        let (g_in, g_out) = ((t * std::f32::consts::FRAC_PI_2).sin(), (t * std::f32::consts::FRAC_PI_2).cos());
                        out.push(limit(a[2 * i] * gain_cur * g_out + b[2 * i] * gain_next * g_in));
                        out.push(limit(a[2 * i + 1] * gain_cur * g_out + b[2 * i + 1] * gain_next * g_in));
                    }
                    // A next track shorter than the fade: finish the block with the current one.
                    for i in m..n {
                        out.push(limit(a[2 * i] * gain_cur));
                        out.push(limit(a[2 * i + 1] * gain_cur));
                    }
                    if let Some(nx) = self.next.as_mut() {
                        nx.frames_left = nx.frames_left.map(|l| l.saturating_sub(m as u64));
                    }
                    next_frames_played = m as u64;
                    cur.fade_pos = (cur.fade_pos + n as u64).min(cur.fade_len);
                    cur.frames_left = cur.frames_left.map(|l| l.saturating_sub(n as u64));
                    left -= n;
                    if cur.frames_left == Some(0) || cur.fade_pos >= cur.fade_len {
                        ended = true;
                    }
                }
            } else {
                // Stop exactly at the fade boundary so the crossfade starts on the right sample.
                let cap = match cur.frames_left {
                    Some(l) if cur.fade_len > 0 && self.next.is_some() && l > cur.fade_len => left.min((l - cur.fade_len) as usize),
                    Some(l) => left.min(l as usize),
                    None => left,
                };
                let a = cur.read(cap)?;
                let n = a.len() / 2;
                let g = cur.gain;
                for s in &a {
                    out.push(limit(*s * g));
                }
                cur.frames_left = cur.frames_left.map(|l| l.saturating_sub(n as u64));
                left -= n;
                if n < cap || cur.frames_left == Some(0) {
                    ended = true;
                }
            }

            self.current = Some(cur);
            if ended {
                self.finish_track(next_frames_played)?;
            } else if out.len() == before {
                break;
            }
        }
        Ok(out)
    }

    /// Called when the current track reached its end.
    fn finish_track(&mut self, next_played: u64) -> Result<(), String> {
        self.frames_played = next_played;
        if let (Some(next), Some(next_pos)) = (self.next.take(), self.next_pos.take()) {
            self.current = Some(next);
            self.pos = next_pos;
            self.snapshot_dirty = true;
            if self.failures == 0 {
                // The song after a skipped one played through: the notice has been seen.
                self.error = None;
            }
            if let Some(cur) = self.current.as_ref() {
                log::debug!("gapless/crossfade into {} — {}", cur.spec.title, cur.spec.artist);
            }
            self.spawn_prefetch();
            return Ok(());
        }
        let Some(next_pos) = self.auto_next_pos() else {
            self.finish_queue();
            return Ok(());
        };
        let slot = self.order[next_pos];
        if let Some((_, _, e)) = self.next_failed.take().filter(|(p, s, _)| *p == next_pos && *s == slot) {
            // The prefetch already found this track unplayable; don't block on it again.
            self.current = None;
            self.pos = next_pos;
            let spec = self.queue[slot].clone();
            if let Some(after) = self.note_failure(&spec, &e) {
                self.start_from(after);
            }
            return Ok(());
        }
        if self.failures == 0 {
            self.error = None;
        }
        self.start_from(next_pos);
        Ok(())
    }

    fn finish_queue(&mut self) {
        log::info!("queue finished");
        if self.failures == 0 {
            // A song skipped earlier was followed by songs that played: the queue ended
            // normally (autoplay may continue it), not with an error.
            self.error = None;
        }
        self.current = None;
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        self.state = PlayState::Idle;
        self.frames_played = 0;
        self.snapshot_dirty = true;
    }

    /// Stop in Idle with `message` shown. The queue and position stay, so Play, Next or Prev
    /// carry on from here.
    fn fail(&mut self, message: String) {
        log::error!("{message}");
        self.error = Some(message);
        self.current = None;
        self.next = None;
        self.next_pos = None;
        self.prefetch = None;
        self.state = PlayState::Idle;
        self.sink.flush();
        self.frames_played = 0;
        self.snapshot_dirty = true;
    }

    fn pause(&mut self) {
        if self.state == PlayState::Playing {
            self.sink.pause();
            self.state = PlayState::Paused;
            log::info!("paused at {} ms", self.position_ms());
        }
    }

    fn resume(&mut self) {
        if self.state == PlayState::Paused {
            self.sink.resume();
            self.state = PlayState::Playing;
            log::info!("resumed at {} ms", self.position_ms());
            self.spawn_prefetch();
        }
    }

    fn seek(&mut self, ms: u64) {
        let Some(cur) = self.current.as_mut() else { return };
        match cur.decoder.seek(ms) {
            Ok(()) => {
                let pos_frames = ms.saturating_mul(self.rate as u64) / 1000;
                cur.frames_left = cur.total_frames.map(|t| t.saturating_sub(pos_frames));
                cur.fade_pos = 0;
                self.frames_played = pos_frames;
                self.sink.flush();
                self.error = None;
            }
            Err(e) => log::warn!("seek failed: {e}"),
        }
    }

    fn position_ms(&self) -> u64 {
        let buffered = self.sink.buffered_frames() as u64;
        let played = self.frames_played.saturating_sub(buffered);
        played.saturating_mul(1000) / self.rate.max(1) as u64
    }

    /// Fill the output ring, then publish status. Called by the engine loop.
    pub fn pump(&mut self) {
        if self.state != PlayState::Playing {
            return;
        }
        self.poll_prefetch();
        let mut guard = 0;
        while self.sink.buffered_frames() < TARGET_BUFFER && guard < 12 {
            guard += 1;
            let mut block = match self.produce(BLOCK_FRAMES) {
                Ok(b) => b,
                Err(e) => {
                    // The current track broke mid-way (`produce` dropped it): skip it.
                    let failed = self.cur_slot().map(|slot| self.queue[slot].clone());
                    self.current = None;
                    self.next = None;
                    self.next_pos = None;
                    self.prefetch = None;
                    match failed {
                        Some(spec) => {
                            self.cache.invalidate(&spec.source);
                            if let Some(next) = self.note_failure(&spec, &e) {
                                self.start_from(next);
                            }
                        }
                        None => self.fail(e),
                    }
                    return;
                }
            };
            if block.is_empty() {
                break;
            }
            self.eq.process(&mut block);
            let frames = block.len() / 2;
            let accepted = self.sink.push(&block);
            self.frames_played += accepted as u64;
            if self.failures > 0 && self.frames_played >= self.rate as u64 {
                // A second of this track played: the skips before it are over.
                self.failures = 0;
            }
            if let Ok(mut sc) = self.scope.lock() {
                sc.push_stereo(&block[..accepted.min(frames) * 2]);
            }
            if accepted < frames {
                break;
            }
        }
        if let Ok(mut sc) = self.scope.lock() {
            sc.set_pending(self.sink.buffered_frames());
            sc.rate = self.rate;
        }
    }

    /// The visualiser's sample tap.
    pub fn scope(&self) -> super::scope::SharedScope {
        self.scope.clone()
    }

    /// Rebuild the queue snapshot when something changed.
    fn refresh_snapshot(&mut self) {
        if !self.snapshot_dirty {
            return;
        }
        self.snapshot_dirty = false;
        let current = self.cur_slot();
        let entries: Vec<QueueEntry> = self
            .order
            .iter()
            .map(|&slot| QueueEntry {
                index: slot,
                current: Some(slot) == current,
                info: self.queue[slot].info(),
            })
            .collect();
        self.snapshot = Arc::new(entries);
        self.snapshot_gen += 1;
    }

    /// A song listed without a length (YouTube queue, radio and Home entries) gets one as soon
    /// as the stream or the decoder knows it; it is kept in its queue entry too.
    fn learn_duration(&mut self) {
        let slot = self.cur_slot();
        let Some(a) = self.current.as_mut() else { return };
        if a.spec.duration_ms > 0 {
            return;
        }
        let resolved = match &a.spec.source {
            SourceSpec::YouTube { video_id, .. } => self.cache.stream_duration(video_id),
            _ => None,
        };
        let d = fallback_duration(0, resolved, a.total_frames, a.decoder.out_rate());
        if d == 0 {
            return;
        }
        log::info!("duration fallback: “{}” is {d} ms ({})", a.spec.title, if resolved.is_some() { "stream" } else { "decoder" });
        a.spec.duration_ms = d;
        let id = a.spec.id;
        if let Some(q) = slot.and_then(|s| self.queue.get_mut(s)).filter(|q| q.id == id && q.duration_ms == 0) {
            q.duration_ms = d;
            self.snapshot_dirty = true;
        }
    }

    pub fn status(&mut self) -> PlaybackStatus {
        self.learn_duration();
        self.refresh_snapshot();
        let track = self.current.as_ref().map(Active::info);
        let duration_ms = track.as_ref().map_or(0, |t| t.duration_ms);
        PlaybackStatus {
            state: self.state,
            track,
            index: self.cur_slot().unwrap_or(0),
            queue_len: self.queue.len(),
            position_ms: if self.state == PlayState::Idle && self.current.is_none() {
                if self.frames_played == 0 { 0 } else { self.position_ms() }
            } else {
                self.position_ms()
            },
            duration_ms,
            volume: self.volume,
            muted: self.muted,
            sink: self.sink_name.clone(),
            sink_real: self.sink_real,
            shuffle: self.shuffle,
            repeat: self.repeat,
            queue: self.snapshot.clone(),
            queue_gen: self.snapshot_gen,
            error: self.error.clone(),
            stream: self.current.as_ref().map(StreamInfo::of),
        }
    }
}

#[cfg(test)]
impl PlayerCore {
    /// Everything the collecting sink received.
    fn collected(&self) -> Vec<f32> {
        self.sink
            .as_any()
            .downcast_ref::<crate::audio::sink::CollectSink>()
            .expect("test sink")
            .samples
            .clone()
    }

    /// Wait (without decoding) until the prefetch thread delivered the next track.
    fn wait_prefetch(&mut self) {
        let start = Instant::now();
        while self.next.is_none() && start.elapsed() < Duration::from_secs(10) {
            self.poll_prefetch();
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// xorshift64* seed: time-based so successive sessions differ.
fn seed() -> u64 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x2545_f491_4f6c_dd1d);
    t ^ 0x9e37_79b9_7f4a_7c15
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in [0, total).
    fn below(&mut self, total: f64) -> f64 {
        (self.next() as f64 / u64::MAX as f64) * total
    }
}

/// Weighted shuffle without replacement: tracks rated higher or played often are more likely to
/// come next, but a track by the same artist as the previous pick is strongly deweighted so the
/// mix stays varied. `items` holds queue slots and is permuted in place.
fn weighted_shuffle(items: &mut [usize], specs: &[TrackSpec], rng: &mut Rng) {
    let mut last_artist: Option<String> = None;
    for i in 0..items.len() {
        let mut total = 0.0f64;
        let mut weights = Vec::with_capacity(items.len() - i);
        for &slot in &items[i..] {
            let s = &specs[slot];
            let mut w = (s.weight.max(0.05)) as f64;
            if last_artist.as_deref() == Some(s.artist.as_str()) {
                w *= 0.2;
            }
            weights.push(w);
            total += w;
        }
        let mut pick = i;
        if total > 0.0 {
            let mut target = rng.below(total);
            for (k, w) in weights.iter().enumerate() {
                target -= w;
                if target < 0.0 {
                    pick = i + k;
                    break;
                }
            }
        }
        items.swap(i, pick);
        last_artist = Some(specs[items[i]].artist.clone());
    }
}

/// The part of an open/decode error a listener can act on; the full text goes to the log.
fn short_reason(err: &str) -> String {
    if err.starts_with("the server sent") || err.starts_with("download failed") {
        format!("{err}.")
    } else if err.contains("unsupported or corrupt audio") || err.contains("no decodable audio track") {
        "the server sent no playable audio (unsupported format or a broken file).".into()
    } else if err.contains("no decoder for this codec") {
        "this audio format is not supported.".into()
    } else {
        err.to_string()
    }
}

fn source_kind(spec: &SourceSpec) -> &'static str {
    match spec {
        SourceSpec::Local(_) => "local",
        SourceSpec::Http { url, .. } if url.contains("/transcode/") => "transcode",
        SourceSpec::Http { .. } => "direct",
        SourceSpec::YouTube { .. } => "youtube",
    }
}

/// UI-facing handle. Commands are queued; status is polled.
pub struct Engine {
    tx: Sender<Command>,
    status: Arc<Mutex<PlaybackStatus>>,
    scope: super::scope::SharedScope,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(cache: AudioCache, http: Http, cfg: EngineConfig) -> Self {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("audio-engine".into())
            .spawn(move || {
                // The output stream is created on this thread and never moves: cpal streams are
                // deliberately not `Send` on all platforms.
                let mut output = cfg.output_device.clone();
                let mut default_name = default_output_name();
                let sink = open_output(output.as_deref());
                let mut core = PlayerCore::new(sink, cache, http, cfg);
                let shared = Arc::new(Mutex::new(core.status()));
                let _ = ready_tx.send((shared.clone(), core.scope()));
                let mut last_publish = Instant::now();
                let mut last_device_check = Instant::now();
                loop {
                    let idle = core.state != PlayState::Playing;
                    match rx.recv_timeout(if idle { Duration::from_millis(100) } else { Duration::from_millis(10) }) {
                        Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Ok(Command::SetOutputDevice(device)) => {
                            log::info!("output device set to {}", device.as_deref().unwrap_or("Windows default"));
                            output = device;
                            default_name = default_output_name();
                            core.replace_sink(open_output(output.as_deref()));
                            last_publish = Instant::now() - Duration::from_secs(1);
                        }
                        Ok(cmd) => {
                            core.handle(cmd);
                            last_publish = Instant::now() - Duration::from_secs(1);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    // cpal stays on the device it opened, so follow Windows default changes and
                    // recover from unplugged devices here.
                    if last_device_check.elapsed() >= Duration::from_secs(1) {
                        last_device_check = Instant::now();
                        let lost = core.sink_lost();
                        let current_default = if output.is_none() || lost { default_output_name() } else { default_name.clone() };
                        let default_changed = output.is_none() && current_default != default_name;
                        if lost || default_changed {
                            log::info!("audio output changed (default now {}); reopening", current_default.as_deref().unwrap_or("none"));
                            default_name = current_default;
                            core.replace_sink(open_output(output.as_deref()));
                            last_publish = Instant::now() - Duration::from_secs(1);
                        }
                    }
                    core.pump();
                    if last_publish.elapsed() >= Duration::from_millis(100) {
                        if let Ok(mut s) = shared.lock() {
                            *s = core.status();
                        }
                        last_publish = Instant::now();
                    }
                }
                core.handle(Command::Stop);
            })
            .expect("spawn audio engine");
        let (status, scope) = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| (Default::default(), super::scope::shared(48_000)));
        Self { tx, status, scope, thread: Some(thread) }
    }

    /// Samples being heard, for the visualiser.
    pub fn scope(&self) -> super::scope::SharedScope {
        self.scope.clone()
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }

    pub fn play_playlist(&self, tracks: Vec<TrackSpec>, index: usize) {
        self.send(Command::PlayPlaylist(tracks, index));
    }

    pub fn enqueue(&self, tracks: Vec<TrackSpec>) {
        self.send(Command::Enqueue(tracks));
    }

    pub fn insert_next(&self, tracks: Vec<TrackSpec>) {
        self.send(Command::InsertNext(tracks));
    }

    pub fn remove_at(&self, order_pos: usize) {
        self.send(Command::RemoveAt(order_pos));
    }

    pub fn move_in_order(&self, from: usize, to: usize) {
        self.send(Command::MoveInOrder(from, to));
    }

    pub fn clear_upcoming(&self) {
        self.send(Command::ClearUpcoming);
    }

    pub fn set_shuffle(&self, on: bool) {
        self.send(Command::SetShuffle(on));
    }

    pub fn set_repeat(&self, mode: RepeatMode) {
        self.send(Command::SetRepeat(mode));
    }

    pub fn restore(&self, tracks: Vec<TrackSpec>, index: usize, position_ms: u64) {
        self.send(Command::Restore(tracks, index, position_ms));
    }

    pub fn play_pause(&self) {
        self.send(Command::PlayPause);
    }

    pub fn next(&self) {
        self.send(Command::Next);
    }

    pub fn prev(&self) {
        self.send(Command::Prev);
    }

    pub fn seek(&self, ms: u64) {
        self.send(Command::Seek(ms));
    }

    pub fn set_volume(&self, volume: f32) {
        self.send(Command::SetVolume(volume));
    }

    pub fn set_muted(&self, muted: bool) {
        self.send(Command::SetMuted(muted));
    }

    pub fn set_crossfade(&self, ms: u32) {
        self.send(Command::SetCrossfade(ms));
    }

    pub fn set_normalization(&self, on: bool) {
        self.send(Command::SetNormalization(on));
    }

    pub fn set_eq(&self, on: bool, gains: [f32; BAND_COUNT]) {
        self.send(Command::SetEq(on, gains));
    }

    pub fn set_output_device(&self, device: Option<String>) {
        self.send(Command::SetOutputDevice(device));
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    pub fn status(&self) -> PlaybackStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        // Do not join: the app is exiting and the thread may be blocked on a slow download.
        self.thread.take();
    }
}

/// Convenience for tests and for machines without an output device.
pub fn null_core(cache: AudioCache, http: Http, cfg: EngineConfig, rate: u32) -> PlayerCore {
    PlayerCore::new(Box::new(NullSink::new(rate)), cache, http, cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plex::http::{ClientInfo, Http};
    use std::path::PathBuf;

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../mockplex/fixtures/audio")
    }

    fn http() -> Http {
        Http::new(ClientInfo::new("test-client"))
    }

    fn cache() -> AudioCache {
        // Unique per run so parallel test binaries never share a cache directory. Nothing here is
        // a security decision: it only holds decoded audio written by this test process.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let dir = std::env::temp_dir().join(format!("plexdio-engine-test-{}", std::process::id()));
        AudioCache::new(dir, 64 << 20, false)
    }

    #[test]
    fn duration_fallback_order() {
        // Metadata wins, then the resolved stream, then the decoder's frame count.
        assert_eq!(fallback_duration(227_000, Some(1), Some(48_000), 48_000), 227_000);
        assert_eq!(fallback_duration(0, Some(8_000), Some(48_000), 48_000), 8_000);
        assert_eq!(fallback_duration(0, None, Some(96_000), 48_000), 2_000);
        assert_eq!(fallback_duration(0, Some(0), Some(48_000), 48_000), 1_000);
        assert_eq!(fallback_duration(0, None, None, 48_000), 0);
        assert_eq!(fallback_duration(0, None, Some(10), 0), 0);
    }

    #[test]
    fn stream_duration_from_the_format() {
        use serde_json::json;
        let f = json!({ "approxDurationMs": "227000", "bitrate": 130000, "contentLength": "3000000" });
        assert_eq!(crate::ytm::stream::format_duration(&f, Some(3_000_000)), Some(227_000));
        // No approxDurationMs: size / bitrate (averageBitrate preferred).
        let f = json!({ "bitrate": 130000, "averageBitrate": 128000 });
        assert_eq!(crate::ytm::stream::format_duration(&f, Some(3_200_000)), Some(200_000));
        assert_eq!(crate::ytm::stream::format_duration(&json!({}), Some(1)), None);
    }

    fn spec(file: &str, gain_db: Option<f32>) -> TrackSpec {
        TrackSpec {
            id: 1,
            title: file.into(),
            artist: "test".into(),
            album: "test".into(),
            duration_ms: 0,
            gain_db,
            album_gain_db: None,
            weight: 1.0,
            source: SourceSpec::Local(fixtures().join(file)),
            fallback: None,
        }
    }

    fn render_file(file: &str, rate: u32) -> Vec<f32> {
        let mut dec = TrackDecoder::open(Box::new(std::fs::File::open(fixtures().join(file)).unwrap()), Path::new(file).extension().and_then(|e| e.to_str()), rate).unwrap();
        let mut out = Vec::new();
        loop {
            let block = dec.next_block(1024).unwrap();
            if block.is_empty() {
                break;
            }
            out.extend_from_slice(&block);
        }
        out
    }

    #[test]
    fn volume_curve_spreads_quiet_levels() {
        assert_eq!(volume_gain(0.0), 0.0);
        assert_eq!(volume_gain(1.0), 1.0);
        let db = |p: f32| 20.0 * volume_gain(p).log10();
        assert!((db(0.5) + 18.06).abs() < 0.1);
        assert!((db(0.1) + 60.0).abs() < 0.1);
        for p in [0.0, 0.05, 0.3, 0.8, 1.0] {
            assert!((volume_from_gain(volume_gain(p)) - p).abs() < 1e-5);
        }
    }

    #[test]
    fn decodes_every_supported_fixture() {
        for file in ["t01.mp3", "t02.flac", "t03.m4a", "t04.ogg", "t06.wav", "t07_alac.m4a"] {
            let out = render_file(file, 44_100);
            assert!(out.len() > 44_100, "{file} decoded only {} samples", out.len());
            assert!(out.iter().all(|s| s.is_finite()), "{file} produced non-finite samples");
        }
    }

    #[test]
    fn opus_is_reported_as_unsupported() {
        let err = TrackDecoder::open(Box::new(std::fs::File::open(fixtures().join("t05.opus")).unwrap()), Some("opus"), 44_100);
        assert!(err.is_err(), "opus should need the transcoder");
    }

    #[test]
    fn gapless_concatenation_is_sample_exact() {
        let (a, b) = ("gapless_a.flac", "gapless_b.flac");
        let expect_a = render_file(a, 44_100);
        let expect_b = render_file(b, 44_100);
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig { crossfade_ms: 0, normalization: false, ..Default::default() });
        core.handle(Command::PlayPlaylist(vec![spec(a, None), spec(b, None)], 0));
        assert_eq!(core.state, PlayState::Playing);
        let mut got = Vec::new();
        let mut spins = 0;
        while core.state == PlayState::Playing {
            spins += 1;
            assert!(spins < 20_000, "engine did not finish");
            core.pump();
            got = core.collected();
        }
        let expected: Vec<f32> = expect_a.iter().chain(expect_b.iter()).copied().collect();
        assert_eq!(got.len(), expected.len(), "gapless output length differs");
        for (i, (g, e)) in got.iter().zip(expected.iter()).enumerate() {
            assert!((g - e).abs() < 1e-5, "sample {i} differs: {g} vs {e}");
        }
    }

    #[test]
    fn crossfade_overlaps_by_the_configured_length() {
        let (a, b) = ("gapless_a.flac", "gapless_b.flac");
        let expect_a = render_file(a, 44_100);
        let expect_b = render_file(b, 44_100);
        let fade_ms = 200u32;
        let fade_frames = (fade_ms as u64 * 44_100 / 1000) as usize;
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig { crossfade_ms: fade_ms, normalization: false, ..Default::default() });
        core.handle(Command::PlayPlaylist(vec![spec(a, None), spec(b, None)], 0));
        core.wait_prefetch();
        let mut spins = 0;
        while core.state == PlayState::Playing {
            spins += 1;
            assert!(spins < 20_000, "engine did not finish");
            core.pump();
        }
        let got = core.collected();
        assert_eq!(got.len(), expect_a.len() + expect_b.len() - fade_frames * 2, "overlap length");
        // The first mixed sample is still dominated by the outgoing track...
        let start = expect_a.len() - fade_frames * 2;
        assert!((got[start] - expect_a[start]).abs() < 1e-3, "fade starts at full gain of A");
        // ...and right after the overlap the incoming track plays unmodified.
        for i in 0..8 {
            let idx = expect_a.len() + i;
            assert!((got[idx] - expect_b[fade_frames * 2 + i]).abs() < 1e-5, "next track after the fade, sample {i}");
        }
    }

    #[test]
    fn replay_gain_scales_the_mix() {
        let file = "t08_loud.flac";
        let plain = {
            let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig { normalization: false, ..Default::default() });
            core.handle(Command::PlayPlaylist(vec![spec(file, Some(-6.0206))], 0));
            let mut spins = 0;
            while core.state == PlayState::Playing {
                spins += 1;
                assert!(spins < 20_000);
                core.pump();
            }
            core.collected()
        };
        let gained = {
            let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig { normalization: true, ..Default::default() });
            core.handle(Command::PlayPlaylist(vec![spec(file, Some(-6.0206))], 0));
            let mut spins = 0;
            while core.state == PlayState::Playing {
                spins += 1;
                assert!(spins < 20_000);
                core.pump();
            }
            core.collected()
        };
        assert!(plain.len() > 1000);
        let idx = plain.iter().position(|s| s.abs() > 0.01).expect("signal");
        let ratio = gained[idx] / plain[idx];
        assert!((ratio - 0.5).abs() < 1e-3, "expected -6 dB, got ratio {ratio}");
    }

    #[test]
    fn pause_stops_rendering_and_resume_continues() {
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::PlayPlaylist(vec![spec("t02.flac", None)], 0));
        core.pump();
        let before = core.collected().len();
        assert!(before > 0);
        core.handle(Command::PlayPause);
        assert_eq!(core.state, PlayState::Paused);
        core.pump();
        assert_eq!(core.collected().len(), before, "no audio while paused");
        core.handle(Command::PlayPause);
        assert_eq!(core.state, PlayState::Playing);
        core.pump();
        assert!(core.collected().len() > before, "resume continues");
    }

    fn many_specs(n: usize) -> Vec<TrackSpec> {
        (0..n)
            .map(|i| {
                let mut s = spec("gapless_a.flac", None);
                s.id = i as i64 + 1;
                s.title = format!("track {i}");
                s.artist = format!("artist {}", i % 3);
                s.weight = 1.0 + i as f32 % 4.0;
                s
            })
            .collect()
    }

    /// Queue snapshot as (slot, title), in play order.
    fn order_of(core: &mut PlayerCore) -> Vec<(usize, String)> {
        core.status().queue.iter().map(|e| (e.index, e.info.title.clone())).collect()
    }

    #[test]
    fn queue_editing_changes_the_play_order() {
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::PlayPlaylist(many_specs(3), 0));
        core.handle(Command::Enqueue(many_specs(1).into_iter().map(|mut s| { s.title = "appended".into(); s }).collect()));
        core.handle(Command::InsertNext(vec![{
            let mut s = spec("gapless_a.flac", None);
            s.title = "next".into();
            s
        }]));
        let titles: Vec<String> = order_of(&mut core).into_iter().map(|(_, t)| t).collect();
        assert_eq!(titles.iter().map(String::as_str).collect::<Vec<_>>(), ["track 0", "next", "track 1", "track 2", "appended"]);

        // Remove the inserted track (position 1 in play order).
        core.handle(Command::RemoveAt(1));
        assert_eq!(order_of(&mut core).len(), 4, "removed one");
        assert!(order_of(&mut core).iter().all(|(_, t)| t != "next"));

        // Moving an upcoming track must not disturb the current one.
        let before = order_of(&mut core);
        core.handle(Command::MoveInOrder(3, 1));
        let after = order_of(&mut core);
        assert_eq!(after[0].1, before[0].1, "current stayed first");
        assert_eq!(after[1].1, before[3].1, "moved up");
        assert_eq!(after.len(), before.len());

        core.handle(Command::ClearUpcoming);
        let titles: Vec<String> = order_of(&mut core).into_iter().map(|(_, t)| t).collect();
        assert_eq!(titles, ["track 0"], "only the current track remains");
    }

    #[test]
    fn queueing_into_an_idle_engine_starts_playback() {
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::InsertNext(vec![spec("gapless_a.flac", None)]));
        assert_eq!(core.state, PlayState::Playing, "play next with nothing loaded starts");
        assert_eq!(core.cur_slot(), Some(0));

        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::Enqueue(many_specs(2)));
        assert_eq!(core.state, PlayState::Playing, "adding to an empty queue starts");
        assert_eq!(core.queue.len(), 2);
        assert_eq!(core.cur_slot(), Some(0));
    }

    #[test]
    fn repeat_all_wraps_and_repeat_one_repeats() {
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::PlayPlaylist(many_specs(2), 1));
        assert_eq!(core.auto_next_pos(), None, "end of queue, repeat off");
        assert_eq!(core.manual_next_pos(), None);
        core.handle(Command::SetRepeat(RepeatMode::All));
        assert_eq!(core.auto_next_pos(), Some(0), "wraps around");
        core.handle(Command::SetRepeat(RepeatMode::One));
        assert_eq!(core.auto_next_pos(), Some(1), "auto repeats the same track");
        assert_eq!(core.manual_next_pos(), Some(0), "manual next still moves on");
        core.handle(Command::SetRepeat(RepeatMode::Off));
    }

    #[test]
    fn shuffle_keeps_the_current_track_first_and_loses_nothing() {
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::PlayPlaylist(many_specs(12), 0));
        core.handle(Command::SetShuffle(true));
        let order = order_of(&mut core);
        assert_eq!(order.len(), 12);
        assert_eq!(order[0].1, "track 0", "the playing track stays first");
        let mut slots: Vec<usize> = order.iter().map(|(s, _)| *s).collect();
        slots.sort_unstable();
        assert_eq!(slots, (0..12).collect::<Vec<_>>(), "every track appears exactly once");
        assert!(core.status().shuffle);

        // Going back to sequential order restores the original sequence.
        core.handle(Command::SetShuffle(false));
        let titles: Vec<String> = order_of(&mut core).into_iter().map(|(_, t)| t).collect();
        assert_eq!(titles.iter().map(String::as_str).collect::<Vec<_>>(), (0..12).map(|i| format!("track {i}")).collect::<Vec<_>>());
        assert_eq!(order_of(&mut core)[0].0, 0, "position follows the current slot");
    }

    #[test]
    fn restore_loads_the_saved_position_paused() {
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::Restore(many_specs(3), 1, 2_000));
        assert_eq!(core.state, PlayState::Paused, "resume starts paused");
        assert_eq!(core.status().track.map(|t| t.title), Some("track 1".into()));
        assert!((core.position_ms() as i64 - 2_000).abs() < 100, "position {}", core.position_ms());
        core.handle(Command::Resume);
        core.pump();
        assert!(!core.collected().is_empty(), "resume plays from the saved position");
    }

    #[test]
    fn seek_repositions_within_the_track() {
        let file = "t02.flac";
        let mut core = PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache(), http(), EngineConfig::default());
        core.handle(Command::PlayPlaylist(vec![spec(file, None)], 0));
        assert_eq!(core.state, PlayState::Playing, "open failed: {:?}", core.error);
        core.handle(Command::Seek(5_000));
        assert!((core.position_ms() as i64 - 5_000).abs() < 50, "position after seek: {}", core.position_ms());
        core.pump();
        let pos = core.position_ms();
        assert!((5_000..6_500).contains(&pos), "position after seek+pump: {pos}");
    }

    /// Playback with broken tracks: skipping, recovery, cache hygiene and transcode sessions,
    /// against the mock server's failure injection.
    mod recovery {
        use super::*;
        use crate::plex::resources::ServerConnection;
        use crate::plex::server::PmsClient;
        use mockplex::{BadBody, MockConfig, MockServer, SERVER_TOKEN};

        fn temp_cache(tag: &str) -> (AudioCache, PathBuf) {
            // nosemgrep: rust.lang.security.temp-dir.temp-dir
            let dir = std::env::temp_dir().join(format!("plexdio-recovery-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            (AudioCache::new(dir.clone(), 1 << 30, true), dir)
        }

        fn core_with(cache: AudioCache) -> PlayerCore {
            PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache, http(), EngineConfig { normalization: false, ..Default::default() })
        }

        fn named(title: &str, id: i64, source: SourceSpec) -> TrackSpec {
            TrackSpec { id, title: title.into(), source, ..spec("t02.flac", None) }
        }

        /// A direct stream of `file` from the mock (part id = track id).
        fn part(mock: &MockServer, title: &str, id: i64, file: &str) -> TrackSpec {
            let ext = file.rsplit_once('.').map_or("bin", |(_, e)| e);
            let url = format!("{}/library/parts/{id}/1/{file}?X-Plex-Token={SERVER_TOKEN}", mock.url);
            named(title, id, SourceSpec::Http { url, key: format!("{id}.{ext}") })
        }

        fn pms(mock: &MockServer) -> PmsClient {
            let conn = ServerConnection {
                server_id: mockplex::SERVER_ID.into(),
                server_name: "mock".into(),
                uri: mock.url.clone(),
                token: SERVER_TOKEN.into(),
                local: true,
                relay: false,
                latency_ms: 1,
            };
            PmsClient::new(http(), conn)
        }

        /// A transcoded stream, built the way the app builds it.
        fn transcode(pms: &PmsClient, title: &str, id: i64) -> TrackSpec {
            let url = pms.transcode_url(&id.to_string(), 320, "plexdio-test-client", "test-client");
            named(title, id, SourceSpec::Http { url, key: format!("{id}_t320.mp3") })
        }

        impl TrackSpec {
            fn source_url(&self) -> String {
                match &self.source {
                    SourceSpec::Http { url, .. } => url.clone(),
                    SourceSpec::Local(p) => p.display().to_string(),
                    SourceSpec::YouTube { video_id, .. } => video_id.clone(),
                }
            }
        }

        fn session_of(url: &str) -> String {
            url.split(['?', '&']).find_map(|kv| kv.strip_prefix("session=")).unwrap_or_default().to_string()
        }

        /// Pump until the engine goes idle; returns the titles that rendered audio, in order.
        fn run(core: &mut PlayerCore) -> Vec<String> {
            let mut played: Vec<String> = Vec::new();
            let mut spins = 0;
            while core.state == PlayState::Playing {
                spins += 1;
                assert!(spins < 50_000, "engine did not finish");
                let before = core.collected().len();
                let title = core.current.as_ref().map(|a| a.spec.title.clone());
                core.pump();
                if let Some(t) = title {
                    if core.collected().len() > before && played.last() != Some(&t) {
                        played.push(t);
                    }
                }
            }
            played
        }

        #[test]
        fn a_bad_track_is_skipped_and_the_next_one_plays() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| f.bad_parts.insert(20002, BadBody::Html));
            let (cache, dir) = temp_cache("skip");
            let mut core = core_with(cache);
            let queue = vec![part(&mock, "one", 20001, "gapless_a.flac"), part(&mock, "bad", 20002, "t02.flac"), part(&mock, "three", 20003, "gapless_b.flac")];
            core.handle(Command::PlayPlaylist(queue, 0));
            // Play until the track after the broken one is on.
            let mut spins = 0;
            let mut before = Vec::new();
            while core.current.as_ref().map(|a| a.spec.title.as_str()) != Some("three") {
                spins += 1;
                assert!(spins < 50_000 && core.state == PlayState::Playing, "never reached the third track: {:?}", core.error);
                let title = core.current.as_ref().map(|a| a.spec.title.clone());
                let n = core.collected().len();
                core.pump();
                if let Some(t) = title.filter(|t| core.collected().len() > n && before.last() != Some(t)) {
                    before.push(t);
                }
            }
            assert_eq!(before, ["one"], "the first track played, the broken one did not");
            let err = core.status().error.unwrap_or_default();
            assert!(err.contains("Skipped “bad”"), "while the next track plays, the error names the skipped one: {err:?}");
            let played = run(&mut core);
            assert_eq!(played, ["three"], "playback carries on to the end");
            assert!(mock.requests_to("/library/parts/20003/1/gapless_b.flac").len() == 1);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn after_an_all_bad_queue_a_new_playlist_plays() {
            // The transcoder gets stuck after a failure (sticky sessions): a shared session would
            // poison every later song.
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| {
                f.bad_transcodes.insert(20011, BadBody::Html);
                f.bad_transcodes.insert(20012, BadBody::Empty);
                f.sticky_sessions = true;
            });
            let pms = pms(&mock);
            let (cache, dir) = temp_cache("allbad");
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![transcode(&pms, "bad 1", 20011), transcode(&pms, "bad 2", 20012)], 0));
            assert!(run(&mut core).is_empty());
            assert_eq!(core.state, PlayState::Idle);
            assert!(core.status().error.is_some(), "the failure is reported");
            core.handle(Command::PlayPlaylist(vec![transcode(&pms, "good", 20013)], 0));
            assert_eq!(core.state, PlayState::Playing, "a new playlist plays: {:?}", core.error);
            assert_eq!(run(&mut core), ["good"]);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_corrupt_cached_file_is_replaced_by_a_fresh_download() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            let (cache, dir) = temp_cache("corrupt");
            std::fs::create_dir_all(&dir).unwrap();
            // An HTML error page that an earlier run cached as if it were the song.
            let audio = dir.join("20021_flac.audio");
            std::fs::write(&audio, BadBody::Html.body().1).unwrap();
            std::fs::write(dir.join("20021_flac.done"), b"").unwrap();
            cache.scan();
            assert!(cache.cached_ids().contains(&20021));
            let mut core = core_with(cache.clone());
            core.handle(Command::PlayPlaylist(vec![part(&mock, "cached", 20021, "t02.flac")], 0));
            assert_eq!(run(&mut core), ["cached"], "the song plays from a fresh download: {:?}", core.error);
            assert_eq!(mock.requests_to("/library/parts/20021/1/t02.flac").len(), 1, "downloaded again");
            assert_eq!(std::fs::read(&audio).unwrap(), mockplex::library::audio_by_name("t02.flac").unwrap().bytes, "the cache now holds the real file");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn transcode_sessions_are_per_track_and_failed_ones_are_stopped() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| f.bad_transcodes.insert(20031, BadBody::Html));
            let pms = pms(&mock);
            let session = |id: i64| session_of(&pms.transcode_url(&id.to_string(), 320, "plexdio-test-client", "test-client"));
            assert_ne!(session(20031), session(20032), "different tracks never share a transcode session");
            assert_eq!(session(20031), session(20031), "the same track keeps its session (Plex answers 400 to a new one)");

            let (cache, dir) = temp_cache("stop");
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![transcode(&pms, "bad", 20031)], 0));
            run(&mut core);
            let failed = session(20031);
            let start = Instant::now();
            while !mock.with_faults(|f| f.stopped_sessions.contains(&failed)) {
                assert!(start.elapsed() < Duration::from_secs(10), "no stop request for the failed transcode session");
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_queue_that_played_on_after_a_skip_ends_without_an_error() {
            // The app only starts autoplay after a queue that ended without an error.
            let mut core = core_with(cache());
            core.handle(Command::PlayPlaylist(vec![broken_local("bad", 1), good_local("good", 2)], 0));
            assert!(core.status().error.unwrap_or_default().starts_with("Skipped “bad”"));
            assert_eq!(run(&mut core), ["good"]);
            assert_eq!(core.state, PlayState::Idle);
            assert_eq!(core.status().error, None, "the queue ended normally");

            // A broken last song still ends with its error.
            core.handle(Command::PlayPlaylist(vec![good_local("good", 2), broken_local("bad", 1)], 0));
            assert_eq!(run(&mut core), ["good"]);
            assert!(core.status().error.unwrap_or_default().starts_with("Cannot play “bad”"));
        }

        #[test]
        fn a_retry_of_a_failed_transcode_is_not_poisoned_by_its_session() {
            // The song keeps its session (Plex refuses a new one), so the failed transcode must
            // be stopped before the retry starts on the same session, or the retry gets the
            // stuck session's broken output.
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| {
                f.bad_transcodes.insert(20081, BadBody::Html);
                f.sticky_sessions = true;
            });
            let pms = pms(&mock);
            let (cache, dir) = temp_cache("retry");
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![transcode(&pms, "flaky", 20081)], 0));
            assert_eq!(core.state, PlayState::Idle, "the first attempt fails");
            // The server recovers; the session stays stuck until someone stops it.
            mock.with_faults(|f| f.bad_transcodes.clear());
            core.handle(Command::PlayPause);
            assert_eq!(core.state, PlayState::Playing, "an immediate retry plays: {:?}", core.error);
            assert_eq!(run(&mut core), ["flaky"]);
            let session = session_of(&transcode(&pms, "", 20081).source_url());
            mock.with_faults(|f| {
                let starts: Vec<_> = f.transcode_starts.iter().filter(|(t, _)| *t == 20081).map(|(_, s)| s.clone()).collect();
                assert!(starts.len() >= 2 && starts.iter().all(|s| *s == session), "same session reused: {starts:?}");
                let stop_at = f.stopped_sessions.iter().position(|s| *s == session);
                assert!(stop_at.is_some(), "the failed session was stopped");
            });
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_stuck_transcode_session_does_not_poison_the_next_track() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| {
                f.bad_transcodes.insert(20041, BadBody::Garbage);
                f.sticky_sessions = true;
            });
            let pms = pms(&mock);
            let (cache, dir) = temp_cache("sticky");
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![transcode(&pms, "stuck", 20041), transcode(&pms, "fine", 20042)], 0));
            assert_eq!(run(&mut core), ["fine"]);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn an_unreadable_original_falls_back_to_the_transcoder() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| f.bad_parts.insert(20051, BadBody::Garbage));
            let pms = pms(&mock);
            let (cache, dir) = temp_cache("fallback");
            let mut core = core_with(cache);
            let mut song = part(&mock, "odd format", 20051, "t02.flac");
            song.fallback = Some(transcode(&pms, "odd format", 20051).source);
            core.handle(Command::PlayPlaylist(vec![song], 0));
            assert_eq!(core.state, PlayState::Playing, "{:?}", core.error);
            assert_eq!(core.status().stream.and_then(|s| s.transcode_kbps), Some(320), "Track info shows the transcode");
            assert_eq!(core.status().error, None, "nothing was skipped");
            assert_eq!(run(&mut core), ["odd format"]);
            // Played again, it goes straight to the transcoder.
            core.handle(Command::PlayPause);
            assert_eq!(core.state, PlayState::Playing);
            assert_eq!(mock.requests_to("/library/parts/20051/1/t02.flac").len(), 1, "the broken original is not fetched again");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn the_prefetch_never_shares_the_playing_transcode_session() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            let pms = pms(&mock);
            let (cache, dir) = temp_cache("prefetch");
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![transcode(&pms, "a", 20061), transcode(&pms, "b", 20062)], 0));
            assert_eq!(run(&mut core), ["a", "b"]);
            let starts = mock.with_faults(|f| f.transcode_starts.clone());
            let of = |t: u64| starts.iter().filter(|(id, _)| *id == t).map(|(_, s)| s.clone()).collect::<Vec<_>>();
            assert!(!of(20061).is_empty() && !of(20062).is_empty());
            assert!(of(20061).iter().all(|s| !of(20062).contains(s)), "{starts:?}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn replaying_a_song_reuses_its_transcode_session() {
            // Plex refuses a new session for the song it transcoded last (400); a fresh id per
            // open would break replays, repeat-one and retries.
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_faults(|f| f.strict_sessions = true);
            let pms = pms(&mock);
            let mut core = core_with(cache()); // cache off: every play hits the server
            for _ in 0..2 {
                core.handle(Command::PlayPlaylist(vec![transcode(&pms, "again", 20071)], 0));
                assert_eq!(run(&mut core), ["again"], "{:?}", core.error);
            }
            assert_eq!(mock.with_faults(|f| f.transcode_starts.len()), 2);
        }

        /// A local file that is not audio (an offline download is never deleted, so these are
        /// skipped every time).
        fn broken_local(title: &str, id: i64) -> TrackSpec {
            // nosemgrep: rust.lang.security.temp-dir.temp-dir
            let path = std::env::temp_dir().join(format!("plexdio-broken-{}-{id}.mp3", std::process::id()));
            std::fs::write(&path, BadBody::Garbage.body().1).unwrap();
            named(title, id, SourceSpec::Local(path))
        }

        fn good_local(title: &str, id: i64) -> TrackSpec {
            TrackSpec { id, title: title.into(), ..spec("gapless_a.flac", None) }
        }

        #[test]
        fn a_queue_of_broken_tracks_stops_instead_of_spinning() {
            let mut core = core_with(cache());
            core.handle(Command::SetRepeat(RepeatMode::All));
            core.handle(Command::PlayPlaylist((1..=3).map(|i| broken_local(&format!("b{i}"), i)).collect(), 0));
            assert_eq!(core.state, PlayState::Idle, "one pass of a repeating queue, then stop");
            let err = core.status().error.unwrap_or_default();
            assert!(err.starts_with("Stopped: 3 songs in a row"), "{err}");

            core.handle(Command::PlayPlaylist((1..=9).map(|i| broken_local(&format!("b{i}"), i)).collect(), 0));
            assert_eq!(core.state, PlayState::Idle);
            let err = core.status().error.unwrap_or_default();
            assert!(err.starts_with("Stopped: 5 songs in a row") && err.contains("“b5”"), "capped at five: {err}");
            assert_eq!(core.status().track, None);

            core.handle(Command::SetRepeat(RepeatMode::One));
            core.handle(Command::PlayPlaylist(vec![broken_local("only", 1)], 0));
            assert_eq!(core.state, PlayState::Idle, "repeat-one does not retry a broken track forever");
            assert_eq!(core.status().error.as_deref(), Some("Cannot play “only”: the server sent no playable audio (unsupported format or a broken file)."));
        }

        #[test]
        fn controls_work_after_a_failure() {
            let mut core = core_with(cache());
            core.handle(Command::PlayPlaylist(vec![broken_local("bad", 1)], 0));
            assert_eq!(core.state, PlayState::Idle);
            core.handle(Command::PlayPause);
            assert_eq!(core.state, PlayState::Idle, "play retries the broken track once and stops again");
            assert!(core.status().error.is_some());

            // Adding a song to the stopped player starts it, with the sink running.
            core.handle(Command::Enqueue(vec![good_local("good", 2)]));
            assert_eq!(core.state, PlayState::Playing, "{:?}", core.error);
            assert_eq!(core.status().error, None, "a user action clears the old error");
            core.pump();
            assert!(!core.collected().is_empty(), "audio flows after the failure");

            // Paused, then Prev onto the broken track: it is skipped forward and audio resumes.
            core.handle(Command::Pause);
            core.handle(Command::Prev);
            assert_eq!(core.state, PlayState::Playing);
            assert_eq!(core.status().track.map(|t| t.title).as_deref(), Some("good"));
            assert!(core.status().error.unwrap_or_default().starts_with("Skipped “bad”"));
            let before = core.collected().len();
            core.pump();
            assert!(core.collected().len() > before, "the sink is not left paused");

            // Next at the end of the queue stops cleanly; PlayPause starts again.
            core.handle(Command::Next);
            assert_eq!(core.state, PlayState::Idle);
            core.handle(Command::PlayPause);
            assert_eq!(core.state, PlayState::Playing);
            assert_eq!(core.status().position_ms, 0);
        }

        #[test]
        fn a_broken_saved_track_resumes_on_the_next_one() {
            let mut core = core_with(cache());
            core.handle(Command::Restore(vec![broken_local("bad", 1), good_local("good", 2)], 0, 2_000));
            assert_eq!(core.state, PlayState::Paused);
            assert_eq!(core.status().track.map(|t| t.title).as_deref(), Some("good"));
            assert_eq!(core.status().position_ms, 0, "the saved position belonged to the broken track");
            core.handle(Command::PlayPause);
            core.pump();
            assert!(!core.collected().is_empty());
        }

        #[test]
        fn the_probe_does_not_depend_on_the_extension_hint() {
            // Symphonia 0.5 sniffs the content and ignores the hint, so a wrong container name
            // from the server cannot break playback.
            for hint in [Some("flac"), Some("mp3"), Some("m4a"), Some("bin"), None] {
                let file = std::fs::File::open(fixtures().join("t02.flac")).unwrap();
                let mut dec = TrackDecoder::open(Box::new(file), hint, 44_100).unwrap_or_else(|e| panic!("hint {hint:?}: {e}"));
                assert!(!dec.next_block(1024).unwrap().is_empty(), "hint {hint:?} decodes");
            }
        }
    }

    /// YouTube Music songs in the same queue as Plex ones, through the shared audio cache,
    /// against mockplex's InnerTube mock.
    mod youtube {
        use super::*;
        use crate::plex::http::Http;
        use crate::ytm::client::{Endpoints, YtClient};
        use mockplex::{MockConfig, MockServer, SERVER_TOKEN};
        use std::sync::Arc;

        fn temp_cache(tag: &str, max: u64, enabled: bool) -> (AudioCache, PathBuf) {
            // nosemgrep: rust.lang.security.temp-dir.temp-dir
            let dir = std::env::temp_dir().join(format!("plexdio-yt-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            (AudioCache::new(dir.clone(), max, enabled), dir)
        }

        fn with_resolver(cache: &AudioCache, mock: &MockServer) {
            let client = Arc::new(YtClient::new(Endpoints::single(&mock.url)));
            cache.set_resolver(Some(Arc::new(crate::ytm::stream::Resolver(client))));
        }

        fn core_with(cache: AudioCache) -> PlayerCore {
            PlayerCore::new(Box::new(crate::audio::sink::CollectSink::new(44_100)), cache, Http::new(crate::plex::http::ClientInfo::new("t")), EngineConfig { normalization: false, ..Default::default() })
        }

        fn part(mock: &MockServer, title: &str, id: i64, file: &str) -> TrackSpec {
            let ext = file.rsplit_once('.').map_or("bin", |(_, e)| e);
            let url = format!("{}/library/parts/{id}/1/{file}?X-Plex-Token={SERVER_TOKEN}", mock.url);
            TrackSpec { id, title: title.into(), source: SourceSpec::Http { url, key: format!("{id}.{ext}") }, ..spec("t02.flac", None) }
        }

        fn yt(title: &str, vid: &str) -> TrackSpec {
            let id = crate::ytm::catalog::raw_id(vid);
            TrackSpec { id, title: title.into(), source: SourceSpec::YouTube { video_id: vid.into(), key: format!("{id}_yt-{vid}.m4a") }, ..spec("t02.flac", None) }
        }

        /// Pump until idle; the titles that rendered audio, in order.
        fn run(core: &mut PlayerCore) -> Vec<String> {
            let mut played: Vec<String> = Vec::new();
            let mut spins = 0;
            while core.state == PlayState::Playing {
                spins += 1;
                assert!(spins < 80_000, "engine did not finish");
                let before = core.collected().len();
                let title = core.current.as_ref().map(|a| a.spec.title.clone());
                core.pump();
                if let Some(t) = title {
                    if core.collected().len() > before && played.last() != Some(&t) {
                        played.push(t);
                    }
                }
            }
            played
        }

        #[test]
        fn a_youtube_song_listed_without_a_length_gets_one() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            let (cache, dir) = temp_cache("nolen", 1 << 30, true);
            with_resolver(&cache, &mock);
            let mut core = core_with(cache.clone());
            let song = yt("no length", mockplex::ytm::NOLEN.id);
            assert_eq!(song.duration_ms, 0, "listed without a length");
            core.handle(Command::PlayPlaylist(vec![song], 0));
            let mut spins = 0;
            while core.status().duration_ms == 0 && core.state == PlayState::Playing {
                spins += 1;
                assert!(spins < 80_000, "no duration while playing");
                core.pump();
            }
            let st = core.status();
            eprintln!("player status: duration_ms={} position_ms={}", st.duration_ms, st.position_ms);
            assert_eq!(st.duration_ms, 8000, "the stream's approxDurationMs");
            assert_eq!(st.track.as_ref().map(|t| t.duration_ms), Some(8000));
            assert_eq!(st.queue[0].info.duration_ms, 8000, "kept in the queue entry");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_mixed_queue_plays_plex_and_youtube_in_order() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            let (cache, dir) = temp_cache("mixed", 1 << 30, true);
            with_resolver(&cache, &mock);
            let mut core = core_with(cache.clone());
            let queue = vec![part(&mock, "plex one", 30001, "gapless_a.flac"), yt("yt song", "ytMockSong1"), part(&mock, "plex two", 30002, "gapless_b.flac")];
            core.handle(Command::PlayPlaylist(queue, 0));
            // This sink decodes instantly, so the 3 s first song could end before the YouTube
            // song's prefetch finished resolving it; the engine would then open it again and
            // YouTube be asked twice. In real time the prefetch has the whole first song, so
            // wait for it like playback would.
            core.wait_prefetch();
            assert_eq!(run(&mut core), ["plex one", "yt song", "plex two"], "{:?}", core.error);
            assert!(core.error.is_none());
            // Resolved once, downloaded with bounded ranges, and kept in the shared cache.
            assert_eq!(mock.with_ytm(|y| y.player_calls["ytMockSong1"]), 1);
            let id = crate::ytm::catalog::raw_id("ytMockSong1");
            let file = dir.join(format!("{id}_yt-ytMockSong1_m4a.audio"));
            assert!(file.is_file() && file.with_extension("done").is_file());
            cache.scan();
            assert!(cache.cached_ids().contains(&id), "the cache index knows the YouTube song");
            // Played again: a cache hit, no new player call or stream request.
            let streams = mock.with_ytm(|y| y.stream_calls["ytMockSong1"]);
            let players = mock.requests_to("/youtubei/v1/player").len();
            core.handle(Command::PlayPlaylist(vec![yt("yt song", "ytMockSong1")], 0));
            assert_eq!(run(&mut core), ["yt song"]);
            assert_eq!(mock.with_ytm(|y| (y.player_calls["ytMockSong1"], y.stream_calls["ytMockSong1"])), (1, streams));
            assert_eq!(mock.requests_to("/youtubei/v1/player").len(), players, "no /player request in the mock log for the cache hit");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn an_unplayable_youtube_song_is_skipped_like_any_bad_track() {
            if crate::ytm::stream::ytdlp::path().is_some() {
                return; // yt-dlp would be tried as the fallback
            }
            let mut cfg = MockConfig::default();
            cfg.ytm.bad_videos.insert("ytMockSong2".into());
            let mock = MockServer::start(cfg).unwrap();
            let (cache, dir) = temp_cache("skip", 1 << 30, true);
            with_resolver(&cache, &mock);
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![yt("gone", "ytMockSong2"), part(&mock, "plex", 30003, "gapless_a.flac")], 0));
            let mut spins = 0;
            while core.current.as_ref().map(|a| a.spec.title.as_str()) != Some("plex") {
                spins += 1;
                assert!(spins < 50_000 && core.state == PlayState::Playing, "never reached the Plex song: {:?}", core.error);
                core.pump();
            }
            let err = core.status().error.unwrap_or_default();
            assert!(err.contains("Skipped “gone”"), "{err:?}");
            assert_eq!(run(&mut core), ["plex"]);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn an_expired_stream_url_is_resolved_again() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            mock.with_ytm(|y| y.forbidden_streams = 1);
            let (cache, dir) = temp_cache("403", 1 << 30, true);
            with_resolver(&cache, &mock);
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![yt("song", "ytMockSong3")], 0));
            assert_eq!(run(&mut core), ["song"], "{:?}", core.error);
            assert_eq!(mock.with_ytm(|y| y.player_calls["ytMockSong3"]), 2, "resolved again after the 403");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn with_the_cache_off_youtube_streams_through_a_scratch_file() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            let (cache, dir) = temp_cache("off", 1 << 30, false);
            with_resolver(&cache, &mock);
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![yt("a", "ytMockSong4")], 0));
            assert_eq!(run(&mut core), ["a"]);
            core.handle(Command::PlayPlaylist(vec![yt("a", "ytMockSong4")], 0));
            assert_eq!(run(&mut core), ["a"]);
            assert_eq!(mock.with_ytm(|y| y.player_calls["ytMockSong4"]), 2, "nothing cached: resolved each time");
            assert!(!dir.exists() || std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing written to the cache folder");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn the_cache_limit_evicts_youtube_songs_too() {
            let mock = MockServer::start(MockConfig::default()).unwrap();
            let size = mockplex::library::audio_by_name("t03.m4a").unwrap().bytes.len() as u64;
            let (cache, dir) = temp_cache("limit", size * 3 / 2, true);
            with_resolver(&cache, &mock);
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![yt("first", "ytMockSong5")], 0));
            assert_eq!(run(&mut core), ["first"]);
            // Different mtimes for the LRU order.
            std::thread::sleep(Duration::from_millis(1100));
            core.handle(Command::PlayPlaylist(vec![yt("second", "ytMockSong6")], 0));
            assert_eq!(run(&mut core), ["second"]);
            let cached = || -> Vec<String> { std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".audio")).collect() };
            // The download thread evicts after it has handed over the last bytes, so the song can
            // end first.
            let end = Instant::now() + Duration::from_secs(10);
            while cached().len() > 1 && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            let names = cached();
            assert_eq!(names.len(), 1, "{names:?}");
            assert!(names[0].contains("ytMockSong6"), "the older song was evicted: {names:?}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn without_a_resolver_youtube_songs_are_skipped() {
            let (cache, dir) = temp_cache("noresolver", 1 << 30, true);
            let mut core = core_with(cache);
            core.handle(Command::PlayPlaylist(vec![yt("a", "ytMockSong1"), spec("t02.flac", None)], 0));
            assert_eq!(run(&mut core), ["t02.flac"]);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
