//! YouTube Music in the app: the Settings card and switching the feature on and off at runtime.
//! There is no account: Home, search, album/artist/playlist pages and playback all work
//! anonymously.
//!
//! While the feature is off nothing here runs: there is no worker thread, no resolver on the
//! audio cache and no request to YouTube.

use super::{setting_row, PlexdioApp};
use crate::ui::theme;
use crate::ui::views::common::Route;
use crate::ui::views::youtube::{self as yview, PageState};
use crate::ytm::client::Endpoints;
use crate::ytm::service::{Request, Response, Service};
use egui::RichText;
use std::collections::HashMap;
use std::sync::Arc;

/// Continuation pages fetched at most for one long list (a long playlist).
const MAX_MORE_PAGES: u32 = 40;

/// Secure store name of the YouTube cookie that 0.4.x kept (removed at start-up, see
/// [`forget_old_sign_in`]).
pub const STORE_NAME: &str = "plexdio-ytm";

pub struct YtState {
    pub endpoints: Endpoints,
    pub service: Option<Service>,
    /// Pages of the tab and of opened albums/artists/playlists, by browse id (`search:<q>` for
    /// searches).
    pub pages: HashMap<String, PageState>,
    /// The tab's search box.
    pub search: String,
    /// The search shown instead of the tab's Home, if any.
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

/// Earlier versions (0.4.x) had a YouTube sign-in: a Google cookie in the secure store and, on
/// Android, a Google session in the sign-in WebView. Plexdio no longer uses either, so both are
/// removed (once: afterwards there is nothing left to find). `true` when something was removed.
pub fn forget_old_sign_in() -> bool {
    let store = crate::secure_store::default_store(STORE_NAME);
    if store.get().is_none() {
        return false;
    }
    match store.delete() {
        Ok(()) => log::info!("removed the YouTube Music sign-in saved by an earlier version (no account is used any more)"),
        Err(e) => log::warn!("could not remove the old YouTube Music sign-in: {e}"),
    }
    crate::platform::clear_ytm_login();
    true
}

impl YtState {
    /// `url` overrides YouTube's addresses (`--ytm-url`, mockplex).
    pub fn new(url: Option<&str>) -> Self {
        forget_old_sign_in();
        let endpoints = url.map(Endpoints::single).unwrap_or_else(Endpoints::live);
        Self {
            endpoints,
            service: None,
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

    /// Forget fetched pages.
    fn reset_pages(&mut self) {
        self.pages.clear();
        self.more.clear();
        self.query = None;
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

    /// Start the worker and give the audio cache its resolver.
    pub(super) fn ytm_attach(&mut self) {
        if self.ytm.service.is_some() {
            return;
        }
        let (tx, ctx) = self.jobs.sender();
        let service = Service::start(self.ytm.endpoints.clone(), Some(catalog_db_path()), move |r| {
            let _ = tx.send(super::Msg::Ytm(r));
            ctx.request_repaint();
        });
        self.audio_cache.set_resolver(Some(service.resolver()));
        self.ytm.service = Some(service);
        // YouTube songs kept in Plex playlists.
        self.overlay_ingest();
        log::info!("YouTube Music on");
    }

    /// Stop the worker and drop everything YouTube from the library model.
    fn ytm_detach(&mut self) {
        if self.ytm.service.take().is_some() {
            log::info!("YouTube Music off");
        }
        self.audio_cache.set_resolver(None);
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
    }

    /// A result from the worker.
    pub(super) fn ytm_handle(&mut self, r: Response) {
        if self.ytm.service.is_none() {
            return; // turned off since it was asked
        }
        match r {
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
                    // Long lists come in parts: fetch the rest.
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
                    self.ytm.pages.insert(key, PageState::Failed(e.to_string()));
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
                        self.ytm.pages.insert(key, PageState::Failed(e.to_string()));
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
            Route::YouTube(tab) => match self.ytm.query.clone() {
                Some(q) => self.ytm_request(&yview::search_key(&q), false),
                None => self.ytm_request(yview::tab_key(tab), false),
            },
            // The YouTube Music section of the Plex Home page (from the same page cache as the
            // tab; the worker fetches it while Plex Home draws).
            Route::Home => self.ytm_request(yview::HOME, false),
            r => {
                if let Some(key) = self.ytm_detail_key(&r) {
                    self.ytm_request(&key, false);
                }
            }
        }
    }

    /// The page key behind a YouTube album/artist/playlist route.
    pub(super) fn ytm_detail_key(&self, route: &Route) -> Option<String> {
        let id = yt_detail(route)?;
        Some(self.library.as_ref()?.ext.yt_id(id)?.to_string())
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

    pub(super) fn settings_ytm(&mut self, ui: &mut egui::Ui) {
        let mut on = self.config.ytm_enabled;
        setting_row(
            ui,
            "YouTube Music",
            Some(
                "Adds a YouTube Music tab (Home and search, no account needed); its songs play in the same queue and playlists as Plex",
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
}
