//! The Android media session: the lock-screen and notification controls (PlaybackService.java)
//! and the commands they send back.
//!
//! The app pushes its playback state here; a state change or a track change is sent to Java at
//! once, and a running track only refreshes the reported position every few seconds (the media
//! session extrapolates from the playback speed, so this stays smooth).

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A command from the notification, the lock screen or a media key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Toggle,
    Play,
    Pause,
    Next,
    Prev,
    Seek(u64),
}

static COMMANDS: Mutex<Vec<Command>> = Mutex::new(Vec::new());
static LAST: Mutex<Option<Last>> = Mutex::new(None);

const REFRESH: Duration = Duration::from_secs(5);

struct Last {
    title: String,
    artist: String,
    playing: bool,
    position_ms: u64,
    /// Sent again when it changes (a YouTube song's length can arrive after it starts).
    duration_ms: u64,
    at: Instant,
}

/// From `NativeBridge.onMediaCommand` (the Java UI thread).
pub fn push(text: &str) {
    let cmd = match text {
        "toggle" => Command::Toggle,
        "play" => Command::Play,
        "pause" | "stop" => Command::Pause,
        "next" => Command::Next,
        "prev" => Command::Prev,
        other => match other.strip_prefix("seek:") {
            Some(ms) => Command::Seek(ms.parse().unwrap_or(0)),
            None => {
                log::warn!("unknown media command {other:?}");
                return;
            }
        },
    };
    if let Ok(mut q) = COMMANDS.lock() {
        q.push(cmd);
    }
    crate::ui::runner::wake();
}

/// Take the commands that arrived since the last frame.
pub fn drain() -> Vec<Command> {
    COMMANDS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Tell Java about the current track and playback state, if it is worth an update.
pub fn update(title: &str, artist: &str, album: &str, position_ms: u64, duration_ms: u64, playing: bool) {
    let Ok(mut last) = LAST.lock() else { return };
    let now = Instant::now();
    let send = match last.as_ref() {
        None => true,
        Some(l) => {
            l.title != title
                || l.artist != artist
                || l.playing != playing
                || l.duration_ms != duration_ms
                || (playing && now.duration_since(l.at) >= REFRESH)
                || (!playing && l.position_ms.abs_diff(position_ms) > 1500)
        }
    };
    if !send {
        return;
    }
    let ok = super::jni_call::update_playback(title, artist, album, position_ms, duration_ms, playing);
    if ok {
        *last = Some(Last { title: title.to_string(), artist: artist.to_string(), playing, position_ms, duration_ms, at: now });
    } else {
        // The activity was not there yet (or the call failed): try again on the next frame.
        *last = None;
    }
}

/// Playback is being cleared (e.g. at app shutdown): drop the notification.
pub fn stop() {
    let had = LAST.lock().map(|mut l| l.take().is_some()).unwrap_or(false);
    if had {
        super::jni_call::stop_playback();
    }
}
