//! YouTube Music in the app: the Settings card, the sign-in (paste dialog on desktop, a WebView
//! on Android with paste as the fallback), the expired-sign-in banner, and switching the feature
//! on and off at runtime.
//!
//! While the feature is off nothing here runs: there is no worker thread, no resolver on the
//! audio cache and no request to YouTube.

use super::{setting_row, Msg, PlexdioApp};
use crate::secure_store::SecretStore;
use crate::ui::theme;
use crate::ui::views::common::Route;
use crate::ui::views::youtube::{self as yview, PageState};
use crate::ytm::client::{Endpoints, YtClient};
use crate::ytm::service::{Request, Response, Service};
use crate::ytm::{auth, YtError};
use egui::RichText;
use std::collections::HashMap;
use std::sync::Arc;

/// Continuation pages fetched at most for one long list (liked songs).
const MAX_MORE_PAGES: u32 = 40;

/// The banner shown when a signed-in call comes back signed out.
pub const EXPIRED_TEXT: &str = "Your YouTube Music sign-in has expired.";
/// The same when Google rejected the session itself (it was rotated somewhere else).
pub const EXPIRED_ELSEWHERE_TEXT: &str = "Your YouTube Music sign-in has expired: the browser session it was copied from was probably used again. Copy it from a private window and close that window.";
/// Hint in the sign-in dialog after such an expiry.
pub const ELSEWHERE_HINT: &str = "The last sign-in ended because its browser session was used again. Copy it from a private window this time, and close that window afterwards.";

/// Is this banner text one of the expired-sign-in banners?
pub fn is_expired_banner(text: &str) -> bool {
    text == EXPIRED_TEXT || text == EXPIRED_ELSEWHERE_TEXT
}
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
    /// The attempt that re-checks Android's WebView cookie without a dialog.
    silent: Option<u64>,
    /// The last sign-in was lost because Google rejected the session (rotated elsewhere).
    pub rotated_elsewhere: bool,
    /// Pages of the tab and of opened albums/artists/playlists, by browse id (`search:<q>` for
    /// searches).
    pub pages: HashMap<String, PageState>,
    /// The tab's search box.
    pub search: String,
    /// The search shown instead of the sub-tab.
    pub query: Option<String>,
    /// Continuation pages fetched per list.
    more: HashMap<String, u32>,
    /// Settings → yt-dlp: what is installed, and the Install/Update job.
    pub ytdlp: Arc<std::sync::Mutex<YtdlpState>>,
}

/// The yt-dlp row of Settings (desktop). Filled by background threads.
#[derive(Debug, Default)]
pub struct YtdlpState {
    /// The version check has been started.
    pub checked: bool,
    /// Path and `--version` of the yt-dlp the fallback would run (outer `None`: not known yet).
    pub found: Option<Option<(std::path::PathBuf, Option<String>)>>,
    /// Downloading: (bytes done, total or 0).
    pub progress: Option<(u64, u64)>,
    /// Result of the last Install/Update.
    pub result: Option<Result<String, String>>,
}

impl YtState {
    /// `url` overrides YouTube's addresses (`--ytm-url`, mockplex).
    pub fn new(url: Option<&str>) -> Self {
        let endpoints = url.map(Endpoints::single).unwrap_or_else(Endpoints::live);
        Self {
            endpoints,
            store: Arc::from(crate::secure_store::default_store(STORE_NAME)),
            service: None,
            status: YtStatus::Off,
            sign_in: None,
            attempt: 0,
            silent: None,
            rotated_elsewhere: false,
            pages: HashMap::new(),
            search: String::new(),
            query: None,
            more: HashMap::new(),
            ytdlp: Default::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.service.is_some()
    }

    /// The library tabs can load (signed in, or the stored sign-in is being checked).
    pub fn signed_in(&self) -> bool {
        matches!(
            self.status,
            YtStatus::SignedIn(_) | YtStatus::Unreachable(_) | YtStatus::Checking
        )
    }

    /// Forget fetched pages (another account, or signed out).
    fn reset_pages(&mut self) {
        self.pages.clear();
        self.more.clear();
        self.query = None;
    }
}

/// The page key that loads a YouTube id's page (liked songs come from the library list).
fn page_key(yt: &str) -> &str {
    if yt == crate::ytm::catalog::LIKED {
        yview::LIKED_SONGS
    } else {
        yt
    }
}

/// Is this a page of a YouTube album, artist or playlist (negative id)?
pub fn yt_detail(route: &Route) -> Option<crate::library_model::Id> {
    match route {
        Route::Album(id) | Route::Artist(id) | Route::Playlist(id)
            if crate::ytm::catalog::is_yt(*id) =>
        {
            Some(*id)
        }
        _ => None,
    }
}

/// The Settings status line (title, description) of a sign-in state.
pub fn ytm_status_text(status: &YtStatus) -> (String, String) {
    match status {
        YtStatus::SignedIn(name) => (
            format!("Signed in as {name}"),
            "Your library, likes and playlists show in the tab".into(),
        ),
        YtStatus::Checking => ("Checking your sign-in…".into(), String::new()),
        YtStatus::Expired => (
            "Sign-in expired".into(),
            "YouTube no longer accepts the saved sign-in".into(),
        ),
        YtStatus::Unreachable(e) => ("Signed in (not confirmed)".into(), e.clone()),
        YtStatus::SignedOut | YtStatus::Off => (
            "Signed out".into(),
            "Home and search work without an account; sign in for your library".into(),
        ),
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
        // Their covers too: on disk, queued and as textures.
        if let Some(lib) = self.library.as_mut() {
            let thumbs = lib.ext.thumbs();
            lib.ext.clear();
            let removed = self.art.purge(&thumbs);
            log::info!("youtube cache cleared ({removed} cover files)");
        }
        self.ytm.reset_pages();
    }
}

/// A short reason for a page that failed.
fn page_error(e: &YtError) -> String {
    match e {
        YtError::SignedOut => "your sign-in has expired".into(),
        other => other.to_string(),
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
        // The worker reads the latest saved cookie and saves every rotation back itself.
        let service = Service::start(
            self.ytm.endpoints.clone(),
            self.ytm.store.clone(),
            Some(catalog_db_path()),
            move |r| {
                let _ = tx.send(Msg::Ytm(r));
                ctx.request_repaint();
            },
        );
        self.audio_cache.set_resolver(Some(service.resolver()));
        self.ytm.status = if cookie.is_some() {
            service.request(Request::Account);
            YtStatus::Checking
        } else {
            YtStatus::SignedOut
        };
        self.ytm.service = Some(service);
        // YouTube songs kept in Plex playlists.
        self.overlay_ingest();
        log::info!(
            "YouTube Music on ({})",
            if cookie.is_some() {
                "checking the stored sign-in"
            } else {
                "signed out"
            }
        );
    }

    /// Stop the worker and drop everything YouTube from the library model.
    fn ytm_detach(&mut self) {
        if self.ytm.service.take().is_some() {
            log::info!("YouTube Music off");
        }
        self.audio_cache.set_resolver(None);
        self.ytm.status = YtStatus::Off;
        self.ytm.sign_in = None;
        self.ytm.reset_pages();
        // No more YouTube artwork either.
        if let Some(lib) = self.library.as_ref() {
            self.art.forget(&lib.ext.thumbs());
        }
        // Nothing YouTube is left to show: leave its pages.
        let on_yt = |r: &Route| matches!(r, Route::YouTube(_)) || yt_detail(r).is_some();
        self.history.retain(|r| !on_yt(r));
        if on_yt(&self.route) {
            self.route = Route::Home;
        }
        self.drop_yt_tab_saves();
        if let Some(lib) = self.library.as_mut() {
            lib.ext.clear();
            self.library_ver += 1;
        }
        if self.banner.as_ref().is_some_and(|(t, _)| is_expired_banner(t)) {
            self.banner = None;
        }
    }

    /// A result from the worker.
    pub(super) fn ytm_handle(&mut self, r: Response) {
        if self.ytm.service.is_none() {
            return; // turned off since it was asked
        }
        if r.signed_out() {
            self.ytm_signed_out();
        }
        match r {
            Response::Cookie(c) => {
                // Google rotated the session and the worker saved it: keep Android's sign-in
                // WebView in step (nothing to do elsewhere).
                crate::platform::sync_ytm_cookie(&c.0);
            }
            Response::Lost { rotated_elsewhere } => {
                self.ytm.rotated_elsewhere = rotated_elsewhere;
            }
            Response::Account(res) => {
                if !matches!(res, Err(YtError::SignedOut)) {
                    if res.is_ok() {
                        // Working again (a later refresh succeeded): the old banner goes.
                        self.ytm.rotated_elsewhere = false;
                        if self.banner.as_ref().is_some_and(|(t, _)| is_expired_banner(t)) {
                            self.banner = None;
                        }
                    }
                    self.ytm.status = match res {
                        Ok(name) => YtStatus::SignedIn(name),
                        Err(YtError::NeedsSignIn) => YtStatus::SignedOut,
                        Err(e) => YtStatus::Unreachable(e.to_string()),
                    };
                }
            }
            Response::Page { key, result } => match result {
                Ok(page) => {
                    let Some(lib) = self.library.as_mut() else {
                        // Arrived before the library (Plex Home asks at startup): ask again
                        // once there is one, instead of staying "loading".
                        self.ytm.pages.remove(&key);
                        return;
                    };
                    // Not a library_ver bump: that rebuilds Plex-side indexes (search, similar
                    // artists); YouTube pages are drawn straight from the catalog.
                    let view = lib.ext.ingest(&key, &page);
                    // Long lists (liked songs) come in parts: fetch the rest.
                    if let (Some(token), Some(s)) = (view.continuation.clone(), &self.ytm.service) {
                        self.ytm.more.insert(key.clone(), 1);
                        s.request(Request::More {
                            key: key.clone(),
                            token,
                        });
                    }
                    self.ytm.pages.insert(key, PageState::Ready(view));
                }
                Err(e) => {
                    self.ytm
                        .pages
                        .insert(key, PageState::Failed(page_error(&e)));
                }
            },
            Response::More { key, result } => {
                let Ok(page) = result else { return };
                let Some(lib) = self.library.as_mut() else {
                    return;
                };
                lib.ext.extend_playlist(&key, &page);
                let n = self.ytm.more.entry(key.clone()).or_default();
                *n += 1;
                if let (Some(token), true, Some(s)) = (
                    page.continuation.clone(),
                    *n < MAX_MORE_PAGES,
                    &self.ytm.service,
                ) {
                    s.request(Request::More { key, token });
                }
            }
            Response::Search { query, result } => {
                let key = yview::search_key(&query);
                match result {
                    Ok(page) => {
                        let Some(lib) = self.library.as_mut() else {
                            self.ytm.pages.remove(&key);
                            return;
                        };
                        let view = lib.ext.ingest(&key, &page);
                        self.ytm.pages.insert(key, PageState::Ready(view));
                    }
                    Err(e) => {
                        self.ytm
                            .pages
                            .insert(key, PageState::Failed(page_error(&e)));
                    }
                }
            }
        }
    }

    /// Ask the worker for a page unless it is loaded, loading or failed (`force`: also then).
    pub(super) fn ytm_request(&mut self, key: &str, force: bool) {
        let Some(s) = &self.ytm.service else { return };
        if !force && self.ytm.pages.contains_key(key) {
            return;
        }
        self.ytm.pages.insert(key.to_string(), PageState::Loading);
        match key.strip_prefix("search:") {
            Some(q) => s.request(Request::Search(q.to_string())),
            None => s.request(Request::Page(key.to_string())),
        }
    }

    /// Before drawing: fetch what the current page shows.
    pub(super) fn ytm_prepare(&mut self) {
        // Pages are kept in the library model: nothing to ask for before there is one.
        if self.ytm.service.is_none() || self.library.is_none() {
            return;
        }
        match self.route.clone() {
            Route::YouTube(tab) => {
                if let Some(q) = self.ytm.query.clone() {
                    self.ytm_request(&yview::search_key(&q), false);
                } else if tab == crate::ui::views::common::YtTab::Home || self.ytm.signed_in() {
                    self.ytm_request(yview::tab_key(tab), false);
                }
            }
            // The YouTube Music section of the Plex Home page (from the same page cache as the
            // tab; the worker fetches it while Plex Home draws).
            Route::Home => self.ytm_request(yview::HOME, false),
            Route::Playlists if self.ytm.signed_in() => {
                // The account's playlists join the Plex ones.
                self.ytm_request(yview::LIB_PLAYLISTS, false);
                self.ytm_request(yview::LIKED_SONGS, false);
            }
            r => {
                if let Some(key) = self.ytm_detail_key(&r) {
                    self.ytm_request(&key, false);
                }
            }
        }
    }

    /// The signed-in account's YouTube playlists for the Playlists page: Liked songs, then the
    /// library's playlists (as far as they have been fetched).
    pub fn ytm_library_playlists(&self) -> Vec<crate::library_model::Id> {
        let (Some(lib), true) = (self.library.as_ref(), self.ytm.enabled() && self.ytm.signed_in()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let liked = crate::ytm::catalog::raw_id(crate::ytm::catalog::LIKED);
        if lib.playlist(liked).is_some() {
            out.push(liked);
        }
        if let Some(PageState::Ready(v)) = self.ytm.pages.get(yview::LIB_PLAYLISTS) {
            for e in v.sections.iter().flat_map(|s| s.entries.iter()) {
                if let crate::ytm::catalog::Entry::Playlist(id) = e {
                    if !out.contains(id) {
                        out.push(*id);
                    }
                }
            }
        }
        out
    }

    /// The page key behind a YouTube album/artist/playlist route.
    pub(super) fn ytm_detail_key(&self, route: &Route) -> Option<String> {
        let id = yt_detail(route)?;
        let yt = self.library.as_ref()?.ext.yt_id(id)?;
        Some(page_key(yt).to_string())
    }

    /// Search, or (empty) back to the tab.
    pub(super) fn ytm_search(&mut self, q: String) {
        if self.ytm.service.is_none() {
            return;
        }
        if q.trim().is_empty() {
            self.ytm.query = None;
            return;
        }
        let q = q.trim().to_string();
        self.ytm.search = q.clone();
        self.ytm_request(&yview::search_key(&q), false);
        self.ytm.query = Some(q);
        if !matches!(self.route, Route::YouTube(_)) {
            self.navigate(Route::YouTube(crate::ui::views::common::YtTab::Home));
        }
    }

    /// The worker found the session signed out even after refreshing and re-checking it. On
    /// Android the sign-in WebView may still hold a working session: re-read it silently and
    /// check that first; only then is the sign-in expired.
    fn ytm_signed_out(&mut self) {
        let current = self.ytm.service.as_ref().and_then(|s| s.client.cookie());
        let reread = crate::platform::reread_ytm_cookie()
            .and_then(|c| auth::parse_cookie(&c).ok())
            .filter(|c| Some(c) != current.as_ref());
        match reread {
            Some(cookie) if self.ytm.silent.is_none() => {
                log::info!("youtube: checking the sign-in WebView's session before giving up");
                self.ytm.attempt += 1;
                let attempt = self.ytm.attempt;
                self.ytm.silent = Some(attempt);
                let endpoints = self.ytm.endpoints.clone();
                self.jobs.spawn("ytm-sign-in", move || {
                    let res = YtClient::new(endpoints, Some(cookie.clone())).account_name();
                    Msg::YtmSignedIn(attempt, cookie, res)
                });
            }
            _ => self.ytm_expired(),
        }
    }

    /// The stored cookie stopped working: say so and offer to sign in again.
    fn ytm_expired(&mut self) {
        if self.ytm.status != YtStatus::Expired {
            log::warn!("YouTube Music sign-in expired");
        }
        self.ytm.status = YtStatus::Expired;
        let text = if self.ytm.rotated_elsewhere { EXPIRED_ELSEWHERE_TEXT } else { EXPIRED_TEXT };
        self.banner = Some((text.into(), true));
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

    pub(super) fn ytm_signed_in(
        &mut self,
        attempt: u64,
        cookie: String,
        res: Result<String, YtError>,
    ) {
        if attempt != self.ytm.attempt || self.ytm.service.is_none() {
            return;
        }
        let silent = self.ytm.silent.take() == Some(attempt);
        if silent && res.is_err() {
            // The WebView's session is gone too (network errors: try again next time).
            if matches!(res, Err(YtError::SignedOut | YtError::NeedsSignIn)) {
                self.ytm_expired();
            }
            return;
        }
        match res {
            Ok(name) => {
                // Stored and handed to the worker as one step, so a save of the old, rotated
                // cookie can't overwrite it.
                let stored = match &self.ytm.service {
                    Some(s) => s.client.adopt(cookie, &*self.ytm.store),
                    None => self.ytm.store.set(&cookie),
                };
                if let Err(e) = stored {
                    log::error!("could not store the YouTube sign-in: {e}");
                    self.banner = Some(("Could not save the YouTube Music sign-in.".into(), true));
                }
                self.ytm.rotated_elsewhere = false;
                log::info!(
                    "signed in to YouTube Music (stored in {})",
                    self.ytm.store.describe()
                );
                self.ytm.status = YtStatus::SignedIn(name);
                self.ytm.reset_pages();
                self.ytm.sign_in = None;
                if self.banner.as_ref().is_some_and(|(t, _)| is_expired_banner(t)) {
                    self.banner = None;
                }
            }
            Err(e) => {
                let msg = match e {
                    YtError::SignedOut | YtError::NeedsSignIn => {
                        "YouTube didn't accept this as a signed-in session. Copy the headers again from a music.youtube.com tab in a private window where you are signed in.".to_string()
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
        // Forgotten and deleted as one step: the worker can't save the cookie back afterwards.
        let deleted = match &self.ytm.service {
            Some(s) => s.client.sign_out(&*self.ytm.store),
            None => self.ytm.store.delete(),
        };
        if let Err(e) = deleted {
            log::warn!("could not remove the YouTube sign-in: {e}");
        }
        crate::platform::clear_ytm_login();
        self.ytm.rotated_elsewhere = false;
        if self.ytm.service.is_some() {
            self.ytm.status = YtStatus::SignedOut;
            self.ytm.reset_pages();
        }
        if let Some(lib) = self.library.as_mut() {
            // The account's library and playlists go; public pages are fetched again as needed.
            lib.ext.clear();
            self.library_ver += 1;
        }
        if self.banner.as_ref().is_some_and(|(t, _)| is_expired_banner(t)) {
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
        setting_row(
            ui,
            "YouTube Music",
            Some(
                "Adds a YouTube Music tab; its songs play in the same queue and playlists as Plex",
            ),
            |ui| {
                if theme::toggle(ui, &mut on).changed() {
                    // Applied after the row (needs &mut self).
                }
            },
        );
        if on != self.config.ytm_enabled {
            self.set_ytm_enabled(on);
        }
        if !self.config.ytm_enabled {
            return;
        }
        let (title, desc) = ytm_status_text(&self.ytm.status);
        let mut action = None;
        let signed = matches!(
            self.ytm.status,
            YtStatus::SignedIn(_) | YtStatus::Unreachable(_) | YtStatus::Checking
        );
        setting_row(
            ui,
            &title,
            (!desc.is_empty()).then_some(desc.as_str()),
            |ui| {
                if signed {
                    if theme::secondary_button(ui, "Sign out").clicked() {
                        action = Some(false);
                    }
                } else {
                    let label = if self.ytm.status == YtStatus::Expired {
                        "Sign in again"
                    } else {
                        "Sign in"
                    };
                    if theme::primary_button(ui, label).clicked() {
                        action = Some(true);
                    }
                }
            },
        );
        match action {
            Some(true) => self.ytm_open_sign_in(false),
            Some(false) => self.ytm_sign_out(),
            None => {}
        }
        let mut q = self.config.ytm_quality;
        setting_row(
            ui,
            "Stream quality",
            Some("High is about 128 kb/s AAC, Low about 48 kb/s. Applies from the next song (songs already cached play as cached)"),
            |ui| {
                egui::ComboBox::from_id_salt("ytm-quality")
                    .selected_text(q.label())
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for v in crate::ytm::stream::YtQuality::ALL {
                            ui.selectable_value(&mut q, v, v.label());
                        }
                    });
            },
        );
        if q != self.config.ytm_quality {
            self.config.ytm_quality = q;
            crate::ytm::stream::set_quality(q);
            self.save_config();
        }
        if crate::ytm::ytdlp_install::asset_name().is_some() {
            self.settings_ytdlp(ui);
        }
    }

    /// Look up the yt-dlp the fallback would run, and its version, off the UI thread.
    fn ytdlp_check(&self, ctx: &egui::Context) {
        let st = self.ytm.ytdlp.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let found = crate::ytm::stream::ytdlp::path()
                .map(|p| {
                    let v = crate::ytm::ytdlp_install::version(&p);
                    (p, v)
                });
            if let Ok(mut s) = st.lock() {
                s.found = Some(found);
            }
            ctx.request_repaint();
        });
    }

    /// Settings → YouTube Music → yt-dlp: status, Install/Update, progress, result.
    fn settings_ytdlp(&mut self, ui: &mut egui::Ui) {
        let (start_check, desc, busy, installed, progress, result) = {
            let Ok(mut s) = self.ytm.ytdlp.lock() else { return };
            let start = !s.checked;
            s.checked = true;
            let installed = crate::ytm::ytdlp_install::installed().is_some();
            let desc = match &s.found {
                None => "Checking…".to_string(),
                Some(Some((p, v))) => {
                    let v = v.as_deref().unwrap_or("version unknown");
                    if installed {
                        format!("{v}, installed by Plexdio ({})", p.display())
                    } else {
                        format!("{v}, on the PATH ({})", p.display())
                    }
                }
                Some(None) => "Not installed. Only used as a fallback when YouTube changes how songs stream".to_string(),
            };
            (start, desc, s.progress.is_some(), installed, s.progress, s.result.clone())
        };
        if start_check {
            self.ytdlp_check(ui.ctx());
        }
        let mut go = false;
        setting_row(ui, "yt-dlp", Some(&desc), |ui| {
            if busy {
                let (done, total) = progress.unwrap_or((0, 0));
                if total > 0 {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_width(120.0).show_percentage());
                } else {
                    theme::spinner(ui, 16.0);
                    ui.label(RichText::new(format!("{:.1} MB", done as f64 / 1e6)).color(theme::TEXT_DIM));
                }
            } else {
                let label = if installed { "Update yt-dlp" } else { "Install yt-dlp" };
                if theme::secondary_button(ui, label).clicked() {
                    go = true;
                }
            }
        });
        match &result {
            Some(Ok(v)) if !busy => {
                ui.label(RichText::new(format!("yt-dlp {v} installed and verified against SHA2-256SUMS.")).size(12.0).color(theme::TEXT_DIM));
            }
            Some(Err(e)) if !busy => {
                ui.add(egui::Label::new(RichText::new(format!("yt-dlp: {e}")).size(12.0).color(theme::ERROR)).wrap());
            }
            _ => {}
        }
        if go {
            let st = self.ytm.ytdlp.clone();
            if let Ok(mut s) = st.lock() {
                s.progress = Some((0, 0));
                s.result = None;
            }
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let mut last = std::time::Instant::now();
                let r = crate::ytm::ytdlp_install::install(&mut |done, total| {
                    if last.elapsed().as_millis() > 100 {
                        last = std::time::Instant::now();
                        if let Ok(mut s) = st.lock() {
                            s.progress = Some((done, total));
                        }
                        ctx.request_repaint();
                    }
                });
                if let Ok(mut s) = st.lock() {
                    s.progress = None;
                    s.result = Some(r);
                    s.checked = false; // look again (path and version)
                    s.found = None;
                }
                ctx.request_repaint();
            });
        }
    }

    /// The paste sign-in dialog (desktop, and Android's fallback).
    pub(super) fn ytm_sign_in_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ytm.sign_in.take() else {
            return;
        };
        let frame = egui::Frame::popup(&ctx.global_style())
            .inner_margin(egui::Margin::same(20))
            .corner_radius(theme::RADIUS);
        let touch = self.is_touch();
        // Never wider than the window, whatever is pasted.
        let screen_w = ctx.content_rect().width();
        let width = if touch {
            (screen_w - 64.0).clamp(200.0, 560.0)
        } else {
            (screen_w - 80.0).clamp(200.0, 520.0)
        };
        let mut submit = false;
        let mut cancel = false;
        let mut open_site = false;
        let store = self.ytm.store.describe();
        let modal = egui::Modal::new(egui::Id::unique("ytm-sign-in")).frame(frame).show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(RichText::new("Sign in to YouTube Music").size(18.0).strong());
            ui.label(RichText::new("Plexdio uses a browser session of yours. Google has no sign-in for apps like this one, so it is copied once:").color(theme::TEXT_DIM));
            let steps = [
                "Open a private window (Firefox: Ctrl+Shift+P, Chrome: Ctrl+Shift+N), go to music.youtube.com and sign in.",
                "Open the developer tools (F12), go to Network, and click something on the page.",
                "Right-click a request to music.youtube.com (“browse” works) and copy its request headers, or “Copy as cURL”.",
                "Paste it below, then close the private window and don't use it again.",
            ];
            for (i, s) in steps.iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).strong());
                    ui.label(*s);
                });
            }
            ui.label(RichText::new("Why private: your everyday browser keeps renewing its session, and then the copy in Plexdio stops working.").size(12.0).color(theme::TEXT_DIM));
            if self.ytm.rotated_elsewhere {
                ui.add(egui::Label::new(RichText::new(ELSEWHERE_HINT).size(12.0).color(theme::ERROR)).wrap());
            }
            if theme::secondary_button(ui, "Open music.youtube.com").clicked() {
                open_site = true;
            }
            // A fixed-size box: long pastes (a cURL command is often 10-20 KB, the cookie one
            // unbroken line) wrap at its width and scroll inside it.
            let box_h = if touch { 110.0 } else { 120.0 };
            egui::Frame::NONE
                .stroke(ui.visuals().widgets.inactive.bg_stroke)
                .corner_radius(theme::RADIUS)
                .show(ui, |ui| {
                    ui.set_width(width);
                    egui::ScrollArea::vertical()
                        .id_salt("ytm-paste")
                        .max_height(box_h)
                        .min_scrolled_height(box_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut d.text)
                                    .hint_text("Request headers, the Cookie value, or a cURL command")
                                    .desired_rows(5)
                                    .desired_width(width - 16.0)
                                    .frame(egui::Frame::NONE)
                                    .layouter(&mut |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                                        // Break anywhere, so an unbroken cookie still wraps.
                                        let mut job = egui::text::LayoutJob::simple(
                                            text.as_str().to_owned(),
                                            egui::TextStyle::Monospace.resolve(ui.style()),
                                            ui.visuals().widgets.inactive.text_color(),
                                            wrap_width,
                                        );
                                        job.wrap.break_anywhere = true;
                                        ui.ctx().fonts_mut(|f| f.layout_job(job))
                                    }),
                            );
                        });
                });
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
            d.error = Some(format!(
                "Could not open a browser. Go to {MUSIC_URL} yourself."
            ));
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
