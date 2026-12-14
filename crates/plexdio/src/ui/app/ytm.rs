//! YouTube Music in the app: the Settings card, the sign-in (paste dialog on desktop, a WebView
//! on Android with paste as the fallback), the expired-sign-in banner, and switching the feature
//! on and off at runtime.
//!
//! While the feature is off nothing here runs: there is no worker thread, no resolver on the
//! audio cache and no request to YouTube.

use super::{setting_row, Msg, PlexdioApp};
use crate::secure_store::SecretStore;
use crate::ui::theme;
use crate::ytm::client::{Endpoints, YtClient};
use crate::ytm::service::{Request, Response, Service};
use crate::ytm::{auth, YtError};
use egui::RichText;
use std::sync::Arc;

/// The banner shown when a signed-in call comes back signed out.
pub const EXPIRED_TEXT: &str = "Your YouTube Music sign-in has expired.";
/// Secure store name of the cookie.
pub const STORE_NAME: &str = "plexdio-ytm";
const MUSIC_URL: &str = "https://music.youtube.com";

#[derive(Debug, Clone, PartialEq)]
pub enum YtStatus {
    /// The feature is turned off.
    Off,
    SignedOut,
    /// Checking a stored sign-in.
    Checking,
    SignedIn(String),
    /// YouTube no longer accepts the stored cookie.
    Expired,
    /// Signed in, but YouTube could not be reached to confirm it.
    Unreachable(String),
}

/// The paste dialog.
#[derive(Debug, Default)]
pub struct SignInDialog {
    pub text: String,
    pub error: Option<String>,
    /// Waiting for YouTube to confirm the cookie.
    pub busy: bool,
}

pub struct YtState {
    pub endpoints: Endpoints,
    pub store: Arc<dyn SecretStore>,
    pub service: Option<Service>,
    pub status: YtStatus,
    pub sign_in: Option<SignInDialog>,
    /// Bumped per sign-in attempt; stale validations are ignored.
    attempt: u64,
}

impl YtState {
    /// `url` overrides YouTube's addresses (`--ytm-url`, mockplex).
    pub fn new(url: Option<&str>) -> Self {
        let endpoints = url.map(Endpoints::single).unwrap_or_else(Endpoints::live);
        Self { endpoints, store: Arc::from(crate::secure_store::default_store(STORE_NAME)), service: None, status: YtStatus::Off, sign_in: None, attempt: 0 }
    }

    pub fn enabled(&self) -> bool {
        self.service.is_some()
    }
}

/// The Settings status line (title, description) of a sign-in state.
pub fn ytm_status_text(status: &YtStatus) -> (String, String) {
    match status {
        YtStatus::SignedIn(name) => (format!("Signed in as {name}"), "Your library, likes and playlists show in the tab".into()),
        YtStatus::Checking => ("Checking your sign-in…".into(), String::new()),
        YtStatus::Expired => ("Sign-in expired".into(), "YouTube no longer accepts the saved sign-in".into()),
        YtStatus::Unreachable(e) => ("Signed in (not confirmed)".into(), e.clone()),
        YtStatus::SignedOut | YtStatus::Off => ("Signed out".into(), "Home and search work without an account; sign in for your library".into()),
    }
}

impl PlexdioApp {
    /// Empty the YouTube page/song cache (with the library cache). The worker owns the open
    /// database while the feature is on; otherwise the files are simply removed.
    pub(super) fn ytm_clear_cache(&mut self) {
        match &self.ytm.service {
            Some(s) => s.request(Request::ClearCache),
            None => {
                let db = catalog_db_path();
                for ext in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
                }
            }
        }
        if let Some(lib) = self.library.as_mut() {
            lib.ext.clear();
        }
    }
}

/// Path of the YouTube page/song cache (cleared with the rest of the cache).
pub fn catalog_db_path() -> std::path::PathBuf {
    crate::paths::cache_dir().join("ytm.sqlite")
}

impl PlexdioApp {
    /// Settings toggle: start or stop YouTube Music without a restart.
    pub fn set_ytm_enabled(&mut self, on: bool) {
        if self.config.ytm_enabled != on {
            self.config.ytm_enabled = on;
            self.save_config();
        }
        if on {
            self.ytm_attach();
        } else {
            self.ytm_detach();
        }
    }

    /// Start the worker, give the audio cache its resolver, check a stored sign-in.
    pub(super) fn ytm_attach(&mut self) {
        if self.ytm.service.is_some() {
            return;
        }
        let cookie = self.ytm.store.get();
        let (tx, ctx) = self.jobs.sender();
        let service = Service::start(self.ytm.endpoints.clone(), cookie.clone(), Some(catalog_db_path()), move |r| {
            let _ = tx.send(Msg::Ytm(r));
            ctx.request_repaint();
        });
        self.audio_cache.set_resolver(Some(service.resolver()));
        self.ytm.status = if cookie.is_some() {
            service.request(Request::Account);
            YtStatus::Checking
        } else {
            YtStatus::SignedOut
        };
        self.ytm.service = Some(service);
        log::info!("YouTube Music on ({})", if cookie.is_some() { "checking the stored sign-in" } else { "signed out" });
    }

    /// Stop the worker and drop everything YouTube from the library model.
    fn ytm_detach(&mut self) {
        if self.ytm.service.take().is_some() {
            log::info!("YouTube Music off");
        }
        self.audio_cache.set_resolver(None);
        self.ytm.status = YtStatus::Off;
        self.ytm.sign_in = None;
        if let Some(lib) = self.library.as_mut() {
            lib.ext.clear();
            self.library_ver += 1;
        }
        if self.banner.as_ref().is_some_and(|(t, _)| t == EXPIRED_TEXT) {
            self.banner = None;
        }
    }

    /// A result from the worker.
    pub(super) fn ytm_handle(&mut self, r: Response) {
        if self.ytm.service.is_none() {
            return; // turned off since it was asked
        }
        if r.signed_out() {
            self.ytm_expired();
            return;
        }
        if let Response::Account(res) = r {
            self.ytm.status = match res {
                Ok(name) => YtStatus::SignedIn(name),
                Err(YtError::NeedsSignIn) => YtStatus::SignedOut,
                Err(e) => YtStatus::Unreachable(e.to_string()),
            };
        }
    }

    /// The stored cookie stopped working: say so and offer to sign in again.
    fn ytm_expired(&mut self) {
        if self.ytm.status != YtStatus::Expired {
            log::warn!("YouTube Music sign-in expired");
        }
        self.ytm.status = YtStatus::Expired;
        self.banner = Some((EXPIRED_TEXT.into(), true));
    }

    /// Open the sign-in: Android's WebView when there is one, else (and as a fallback) the paste dialog.
    pub fn ytm_open_sign_in(&mut self, paste: bool) {
        if !paste && crate::platform::start_ytm_login() {
            return;
        }
        self.ytm.sign_in = Some(SignInDialog::default());
    }

    /// Check a pasted cookie (raw value, header block or cURL) with YouTube before keeping it.
    pub fn ytm_submit_cookie(&mut self, pasted: &str) {
        let cookie = match auth::parse_cookie(pasted) {
            Ok(c) => c,
            Err(e) => {
                let d = self.ytm.sign_in.get_or_insert_with(SignInDialog::default);
                d.error = Some(e.to_string());
                d.busy = false;
                return;
            }
        };
        self.ytm.attempt += 1;
        let attempt = self.ytm.attempt;
        let d = self.ytm.sign_in.get_or_insert_with(SignInDialog::default);
        d.busy = true;
        d.error = None;
        let endpoints = self.ytm.endpoints.clone();
        self.jobs.spawn("ytm-sign-in", move || {
            let res = YtClient::new(endpoints, Some(cookie.clone())).account_name();
            Msg::YtmSignedIn(attempt, cookie, res)
        });
    }

    pub(super) fn ytm_signed_in(&mut self, attempt: u64, cookie: String, res: Result<String, YtError>) {
        if attempt != self.ytm.attempt || self.ytm.service.is_none() {
            return;
        }
        match res {
            Ok(name) => {
                if let Err(e) = self.ytm.store.set(&cookie) {
                    log::error!("could not store the YouTube sign-in: {e}");
                    self.banner = Some(("Could not save the YouTube Music sign-in.".into(), true));
                }
                if let Some(s) = &self.ytm.service {
                    s.client.set_cookie(Some(cookie));
                }
                log::info!("signed in to YouTube Music (stored in {})", self.ytm.store.describe());
                self.ytm.status = YtStatus::SignedIn(name);
                self.ytm.sign_in = None;
                if self.banner.as_ref().is_some_and(|(t, _)| t == EXPIRED_TEXT) {
                    self.banner = None;
                }
            }
            Err(e) => {
                let msg = match e {
                    YtError::SignedOut | YtError::NeedsSignIn => {
                        "YouTube didn't accept this as a signed-in session. Copy the headers again from a music.youtube.com tab where you are signed in.".to_string()
                    }
                    other => format!("Could not check the sign-in: {other}"),
                };
                let d = self.ytm.sign_in.get_or_insert_with(SignInDialog::default);
                d.busy = false;
                d.error = Some(msg);
            }
        }
    }

    pub fn ytm_sign_out(&mut self) {
        if let Err(e) = self.ytm.store.delete() {
            log::warn!("could not remove the YouTube sign-in: {e}");
        }
        crate::platform::clear_ytm_login();
        if let Some(s) = &self.ytm.service {
            s.client.set_cookie(None);
        }
        if self.ytm.service.is_some() {
            self.ytm.status = YtStatus::SignedOut;
        }
        if let Some(lib) = self.library.as_mut() {
            // The account's library and playlists go; public pages are fetched again as needed.
            lib.ext.clear();
            self.library_ver += 1;
        }
        if self.banner.as_ref().is_some_and(|(t, _)| t == EXPIRED_TEXT) {
            self.banner = None;
        }
        log::info!("signed out of YouTube Music");
    }

    /// Per frame: a cookie the Android sign-in captured.
    pub(super) fn ytm_poll(&mut self) {
        if let Some(cookie) = crate::platform::take_ytm_cookie() {
            if self.ytm.service.is_some() {
                self.ytm_submit_cookie(&cookie);
            }
        }
    }

    pub(super) fn settings_ytm(&mut self, ui: &mut egui::Ui) {
        let mut on = self.config.ytm_enabled;
        setting_row(ui, "YouTube Music", Some("Adds a YouTube Music tab; its songs play in the same queue and playlists as Plex"), |ui| {
            if theme::toggle(ui, &mut on).changed() {
                // Applied after the row (needs &mut self).
            }
        });
        if on != self.config.ytm_enabled {
            self.set_ytm_enabled(on);
        }
        if !self.config.ytm_enabled {
            return;
        }
        let (title, desc) = ytm_status_text(&self.ytm.status);
        let mut action = None;
        let signed = matches!(self.ytm.status, YtStatus::SignedIn(_) | YtStatus::Unreachable(_) | YtStatus::Checking);
        setting_row(ui, &title, (!desc.is_empty()).then_some(desc.as_str()), |ui| {
            if signed {
                if theme::secondary_button(ui, "Sign out").clicked() {
                    action = Some(false);
                }
            } else {
                let label = if self.ytm.status == YtStatus::Expired { "Sign in again" } else { "Sign in" };
                if theme::primary_button(ui, label).clicked() {
                    action = Some(true);
                }
            }
        });
        match action {
            Some(true) => self.ytm_open_sign_in(false),
            Some(false) => self.ytm_sign_out(),
            None => {}
        }
        if !cfg!(target_os = "android") {
            let found = crate::ytm::stream::ytdlp::path().is_some();
            setting_row(ui, "yt-dlp", Some("Only used as a fallback when YouTube changes how songs stream"), |ui| {
                ui.label(RichText::new(if found { "found" } else { "not found" }).color(if found { theme::TEXT } else { theme::TEXT_DIM }));
            });
        }
    }

    /// The paste sign-in dialog (desktop, and Android's fallback).
    pub(super) fn ytm_sign_in_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ytm.sign_in.take() else { return };
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(20)).corner_radius(theme::RADIUS);
        let touch = self.is_touch();
        let width = if touch { (ctx.content_rect().width() - 64.0).clamp(200.0, 560.0) } else { 520.0 };
        let mut submit = false;
        let mut cancel = false;
        let mut open_site = false;
        let store = self.ytm.store.describe();
        let modal = egui::Modal::new(egui::Id::unique("ytm-sign-in")).frame(frame).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(RichText::new("Sign in to YouTube Music").size(18.0).strong());
            ui.label(RichText::new("Plexdio uses your browser's YouTube session. Google has no sign-in for apps like this one, so it is copied once:").color(theme::TEXT_DIM));
            let steps = [
                "Open music.youtube.com in your browser and sign in.",
                "Open the developer tools (F12), go to Network, and click something on the page.",
                "Right-click a request to music.youtube.com (“browse” works) and copy its request headers, or “Copy as cURL”.",
                "Paste it below.",
            ];
            for (i, s) in steps.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).strong());
                    ui.label(*s);
                });
            }
            if theme::secondary_button(ui, "Open music.youtube.com").clicked() {
                open_site = true;
            }
            ui.add(
                egui::TextEdit::multiline(&mut d.text)
                    .hint_text("Request headers, the Cookie value, or a cURL command")
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            let place = match store {
                "file" => "a file only you can read",
                other => other,
            };
            ui.label(RichText::new(format!("Only the cookie is saved (in {place}), and it is only ever sent to YouTube.")).size(12.0).color(theme::TEXT_DIM));
            if let Some(e) = &d.error {
                ui.add(egui::Label::new(RichText::new(e).color(theme::ERROR)).wrap());
            }
            ui.horizontal(|ui| {
                let ok = !d.text.trim().is_empty() && !d.busy;
                let b = egui::Button::new(RichText::new("Sign in").color(theme::ON_ACCENT).strong()).fill(theme::ACCENT).stroke(egui::Stroke::new(1.0, theme::ACCENT)).corner_radius(theme::RADIUS);
                if ui.add_enabled(ok, b).clicked() {
                    submit = true;
                }
                if ui.add(egui::Button::new("Cancel").corner_radius(theme::RADIUS)).clicked() {
                    cancel = true;
                }
                if d.busy {
                    theme::spinner(ui, 16.0);
                    ui.label(RichText::new("Checking with YouTube…").color(theme::TEXT_DIM));
                }
            });
        });
        if open_site && !crate::win::open_url(MUSIC_URL) {
            d.error = Some(format!("Could not open a browser. Go to {MUSIC_URL} yourself."));
        }
        if cancel || (modal.should_close() && !d.busy) {
            return;
        }
        let text = submit.then(|| d.text.clone());
        self.ytm.sign_in = Some(d);
        if let Some(t) = text {
            self.ytm_submit_cookie(&t);
        }
    }
}
