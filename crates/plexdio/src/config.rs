//! User settings persisted as JSON in the config dir.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

/// Streaming quality: original file (direct play) or a transcoded bitrate cap in kbps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StreamQuality {
    #[default]
    Original,
    Kbps(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Persistent X-Plex-Client-Identifier.
    pub client_id: String,
    /// Override for plex.tv (used with the mock server).
    pub plex_tv_url: Option<String>,
    pub last_server_id: Option<String>,
    pub last_section_key: Option<String>,
    pub last_connection_uri: Option<String>,
    /// Slider position 0..=1; the engine maps it onto gain with a perceptual curve.
    pub volume: f32,
    /// 0 = `volume` was saved by a version that applied it as linear gain; converted on load.
    #[serde(default)]
    pub volume_curve: u8,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub crossfade_secs: f32,
    pub normalization: bool,
    pub autoplay: bool,
    /// Silent play: send nothing about playback to the Plex server (no timeline, so no Now
    /// Playing on the server, and no scrobbles, so no play history or play counts there).
    pub silent_play: bool,
    pub quality: StreamQuality,
    pub image_cache_mb: u64,
    pub audio_cache_enabled: bool,
    pub audio_cache_mb: u64,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub start_with_windows: bool,
    /// Show the playing track on Discord (Rich Presence). Off by default: it shares activity.
    pub discord_presence: bool,
    /// The user's own Discord application ID (Developer Portal); empty uses the built-in one.
    pub discord_client_id: String,
    /// Show the album cover (looked up on Deezer/iTunes) instead of the app logo.
    pub discord_covers: bool,
    /// Equaliser on/off and gain per band in dB (see `audio::eq::BANDS`).
    pub eq_enabled: bool,
    pub eq_gains: [f32; crate::audio::eq::BAND_COUNT],
    /// Output device name; `None` follows the Windows default device.
    pub output_device: Option<String>,
    pub window_size: Option<[f32; 2]>,
    /// Library tab sorts and filter chips.
    pub library: crate::ui::views::library::LibraryPrefs,
    /// Interface zoom (1.0 = 100 %), 0.8..=1.5.
    pub zoom: f32,
    /// Visualiser in the now-playing bar and the mini-player.
    pub visualiser: crate::ui::visualiser::VisMode,
    /// Download songs for offline listening only over a local (home network) connection.
    pub downloads_lan_only: bool,
    /// The Now playing page's retro visualiser.
    pub retro: crate::ui::retrovis::RetroPrefs,
    /// Ride (the game on the Now playing page).
    pub ride: crate::game::RidePrefs,
    /// Check plexdio.kruxsys.com for a new version once a day (Settings → About).
    pub update_check: bool,
    pub update_channel: crate::update::Channel,
    /// Unix time of the last successful update check.
    pub last_update_check: Option<u64>,
    /// What that check found, as shown in About ("Up to date (0.1.0)").
    pub last_update_result: Option<String>,
    /// A newer release that check found, so the banner survives a restart (the next check is a
    /// day later). Dropped once it is no longer newer than the running version.
    pub pending_update: Option<crate::update::PendingUpdate>,
    /// YouTube Music tab (Settings → YouTube Music). Off by default: with it off there is no tab,
    /// no badges and no request to YouTube.
    pub ytm_enabled: bool,
    /// YouTube Music stream quality; applies from the next song that starts.
    pub ytm_quality: crate::ytm::stream::YtQuality,
    /// YouTube Music songs played lately, newest first (at most [`YTM_RECENT_MAX`]): the tab's
    /// "Recently played" and the seed of its suggestions when nothing YouTube is playing.
    pub ytm_recent: Vec<crate::ytm::Song>,
}

/// Songs kept in [`Config::ytm_recent`].
pub const YTM_RECENT_MAX: usize = 30;

impl Default for Config {
    fn default() -> Self {
        Self {
            client_id: uuid::Uuid::new_v4().to_string(),
            plex_tv_url: None,
            last_server_id: None,
            last_section_key: None,
            last_connection_uri: None,
            volume: 0.8,
            volume_curve: 1,
            muted: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            crossfade_secs: 0.0,
            normalization: true,
            autoplay: true,
            silent_play: false,
            quality: StreamQuality::Original,
            image_cache_mb: 200,
            audio_cache_enabled: true,
            audio_cache_mb: 500,
            minimize_to_tray: false,
            close_to_tray: false,
            start_with_windows: false,
            discord_presence: false,
            discord_client_id: String::new(),
            discord_covers: true,
            eq_enabled: false,
            eq_gains: [0.0; crate::audio::eq::BAND_COUNT],
            output_device: None,
            window_size: None,
            library: Default::default(),
            zoom: 1.0,
            visualiser: Default::default(),
            downloads_lan_only: false,
            retro: Default::default(),
            ride: Default::default(),
            update_check: true,
            update_channel: Default::default(),
            last_update_check: None,
            last_update_result: None,
            pending_update: None,
            ytm_enabled: false,
            ytm_quality: Default::default(),
            ytm_recent: Vec::new(),
        }
    }
}

/// Zoom limits and step (10 %).
pub const ZOOM_MIN: f32 = 0.8;
pub const ZOOM_MAX: f32 = 1.5;

/// Keep a zoom factor in range, on a 10 % step.
pub fn clamp_zoom(z: f32) -> f32 {
    if !z.is_finite() {
        return 1.0;
    }
    ((z * 10.0).round() / 10.0).clamp(ZOOM_MIN, ZOOM_MAX)
}

impl Config {
    pub fn path() -> PathBuf {
        crate::paths::config_dir().join("config.json")
    }

    /// Load config; on a missing or corrupt file, return defaults (and persist them so the
    /// client id stays stable).
    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Config>(&bytes) {
                Ok(mut c) => {
                    c.sanitize();
                    return c;
                }
                Err(e) => log::warn!("config at {} is invalid ({e}); using defaults", path.display()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("cannot read config {}: {e}", path.display()),
        }
        let c = Config::default();
        if let Err(e) = c.save() {
            log::warn!("cannot write config: {e}");
        }
        c
    }

    fn sanitize(&mut self) {
        if self.client_id.trim().is_empty() {
            self.client_id = uuid::Uuid::new_v4().to_string();
        }
        self.volume = self.volume.clamp(0.0, 1.0);
        if self.volume_curve < 1 {
            // Keep the loudness the user had: old gain g = new position p³.
            self.volume = crate::audio::engine::volume_from_gain(self.volume);
            self.volume_curve = 1;
        }
        self.crossfade_secs = self.crossfade_secs.clamp(0.0, 12.0);
        self.image_cache_mb = self.image_cache_mb.clamp(10, 10_000);
        self.audio_cache_mb = self.audio_cache_mb.clamp(50, 50_000);
        crate::audio::eq::sanitize(&mut self.eq_gains);
        self.zoom = clamp_zoom(self.zoom);
    }

    /// Atomically write the config (write temp file, then rename).
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_from_before_youtube_music_loads_with_it_off() {
        // A 0.2.5 config file: every field it had, and no `ytm_enabled`.
        let mut old = serde_json::to_value(Config { volume: 0.5, ..Config::default() }).unwrap();
        old.as_object_mut().unwrap().remove("ytm_enabled");
        old.as_object_mut().unwrap().remove("ytm_quality");
        let c: Config = serde_json::from_value(old).unwrap();
        assert!(!c.ytm_enabled);
        assert_eq!(c.ytm_quality, crate::ytm::stream::YtQuality::High);
        assert_eq!(c.volume, 0.5, "the rest of the file still loads");
        assert!(!Config::default().ytm_enabled, "off by default");
        let on = Config { ytm_enabled: true, ..Config::default() };
        let back: Config = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.ytm_enabled);
    }

    #[test]
    fn partial_json_fills_defaults_and_sanitizes() {
        let mut c: Config = serde_json::from_str(r#"{"volume": 3.0, "crossfade_secs": 40}"#).unwrap();
        c.sanitize();
        assert_eq!(c.volume, 1.0);
        assert_eq!(c.crossfade_secs, 12.0);
        assert_eq!(c.volume_curve, 1);
        assert!(c.normalization);
        assert!(!c.client_id.is_empty());
    }

    #[test]
    fn linear_volume_from_old_config_keeps_its_loudness() {
        let mut c: Config = serde_json::from_str(r#"{"volume": 0.125}"#).unwrap();
        c.sanitize();
        assert!((c.volume - 0.5).abs() < 1e-4, "{}", c.volume);
        // Already converted: left alone.
        let mut c: Config = serde_json::from_str(r#"{"volume": 0.5, "volume_curve": 1}"#).unwrap();
        c.sanitize();
        assert_eq!(c.volume, 0.5);
        assert_eq!(Config::default().volume_curve, 1);
    }

    #[test]
    fn repeat_cycles() {
        assert_eq!(RepeatMode::Off.cycle(), RepeatMode::All);
        assert_eq!(RepeatMode::All.cycle(), RepeatMode::One);
        assert_eq!(RepeatMode::One.cycle(), RepeatMode::Off);
    }
}
