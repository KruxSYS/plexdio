//! YouTube Music in the app: the Settings card and switching the feature on and off at runtime.
//! There is no account: Home, search, album/artist/playlist pages and playback all work
//! anonymously.
//!
//! While the feature is off nothing here runs: there is no worker thread, no resolver on the
//! audio cache and no request to YouTube.

use super::{setting_row, PlexdioApp};
use crate::library_model::Id;
use crate::ui::theme;
use crate::ui::views::common::Route;
use crate::ui::views::youtube::{self as yview, PageState};
use crate::ytm::client::Endpoints;
use crate::ytm::service::{Request, Response, Service};
use egui::RichText;
use std::collections::HashMap;
use std::sync::Arc;

/// Continuation pages fetched at most for one long list: YouTube playlists hold up to 5,000
/// songs, 100 to a page.
const MAX_MORE_PAGES: u32 = 60;

/// A long playlist whose songs are not all loaded.
struct More {
    /// Token of the next page.
    token: String,
    /// Pages asked for so far.
    pages: u32,
    state: MoreState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MoreState {
    Loading,
    /// The page could not be loaded; adding the whole playlist tries again.
    Failed,
    /// [`MAX_MORE_PAGES`] reached.
    Capped,
}

/// A whole YouTube playlist to add once its songs are loaded.
struct PendingAdd {
    source: Id,
    /// The playlist it goes to; `None` for a new one.
    target: Option<Id>,
}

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
    /// Lists that are not loaded to their end, by page key.
    more: HashMap<String, More>,
    /// Whole playlists waiting for their songs, in the order asked.
    adds: Vec<PendingAdd>,
    /// Settings → yt-dlp: what is installed, and the Install/Update job.
    pub ytdlp: Arc<std::sync::Mutex<YtdlpState>>,
    /// `Config::ytm_recent` as library ids (refreshed while the tab shows).
    pub recent_ids: Vec<crate::library_model::Id>,
    /// The song the suggestions are based on: video id and title (the YouTube song playing,
    /// else the last one played).
    pub seed: Option<(String, String)>,
    /// The last track noted in "Recently played".
    noted: Option<crate::library_model::Id>,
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
            adds: Vec::new(),
            ytdlp: Default::default(),
            recent_ids: Vec::new(),
            seed: None,
            noted: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.service.is_some()
    }

    /// Forget fetched pages, and whole playlists waiting to be added.
    pub(super) fn reset_pages(&mut self) {
        self.pages.clear();
        self.more.clear();
        self.adds.clear();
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
        // YouTube songs kept in Plex playlists, and those of playlists on this device.
        self.overlay_ingest();
        self.local_refresh();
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
        self.local_refresh();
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
                    // Long playlists come in parts: fetch the rest.
                    self.ytm.more.remove(&key);
                    if let Some(token) = view.continuation.clone() {
                        self.ytm_more(&key, token, 1);
                    }
                    self.ytm.pages.insert(key, PageState::Ready(view));
                }
                Err(e) => {
                    self.ytm.pages.insert(key, PageState::Failed(e.to_string()));
                }
            },
            Response::More { key, token, result } => {
                // Only the page being waited for: the list may have been loaded anew since.
                let Some(more) = self.ytm.more.get_mut(&key).filter(|m| m.state == MoreState::Loading && m.token == token) else {
                    return;
                };
                let (Ok(page), Some(lib)) = (result, self.library.as_mut()) else {
                    more.state = MoreState::Failed;
                    return;
                };
                let pages = more.pages;
                lib.ext.extend_playlist(&key, &page);
                match page.continuation {
                    Some(token) => self.ytm_more(&key, token, pages + 1),
                    None => {
                        self.ytm.more.remove(&key);
                    }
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

    /// Fetch page number `pages` of a long list, unless that is one too many.
    fn ytm_more(&mut self, key: &str, token: String, pages: u32) {
        let state = if pages > MAX_MORE_PAGES { MoreState::Capped } else { MoreState::Loading };
        if let (MoreState::Loading, Some(s)) = (state, &self.ytm.service) {
            s.request(Request::More { key: key.to_string(), token: token.clone() });
        }
        self.ytm.more.insert(key.to_string(), More { token, pages, state });
    }

    /// Add a whole YouTube playlist to `target` (`None`: a new playlist). Songs not loaded yet are
    /// fetched first, also when that failed before.
    pub(super) fn ytm_add_playlist(&mut self, target: Option<Id>, source: Id) {
        let Some(key) = self.library.as_ref().and_then(|l| l.ext.yt_id(source)).map(str::to_string) else { return };
        if let Some(m) = self.ytm.more.get(&key) {
            if m.state == MoreState::Failed {
                let (token, pages) = (m.token.clone(), m.pages);
                self.ytm_more(&key, token, pages);
            }
            if self.ytm.more[&key].state == MoreState::Loading {
                self.banner = Some(("Loading the rest of the playlist…".into(), false));
            }
        }
        self.ytm.adds.push(PendingAdd { source, target });
        self.ytm_finish_adds();
    }

    /// Add the next waiting playlist that is loaded (or can't be, any further). Adding can ask
    /// something, so an open dialog is answered first.
    pub(super) fn ytm_finish_adds(&mut self) {
        if self.ytm.adds.is_empty() || self.dialog.is_some() {
            return;
        }
        let Some(lib) = self.library.as_ref() else { return };
        let more = |a: &PendingAdd| lib.ext.yt_id(a.source).and_then(|k| self.ytm.more.get(k));
        let Some(i) = self.ytm.adds.iter().position(|a| more(a).is_none_or(|m| m.state != MoreState::Loading)) else { return };
        let incomplete = more(&self.ytm.adds[i]).is_some();
        let PendingAdd { source, target } = self.ytm.adds.remove(i);
        let Some(p) = self.library.as_ref().and_then(|l| l.playlist(source)) else { return };
        let ids = p.items.clone();
        let note = incomplete.then(|| format!("Only the first {} of “{}” could be loaded.", super::plural_s(ids.len(), "song", "songs"), p.title));
        if ids.is_empty() {
            return;
        }
        // "Loading…" is over, also when a dialog comes next.
        self.banner = None;
        match target {
            Some(pl) => self.add_to_playlist(pl, ids, None, note),
            None => self.ask_new_playlist(ids, note),
        }
    }

    /// Ask the worker for a page unless it is loaded, loading or failed (`force`: also then).
    pub(super) fn ytm_request(&mut self, key: &str, force: bool) {
        let Some(s) = &self.ytm.service else { return };
        if !force && self.ytm.pages.contains_key(key) {
            return;
        }
        self.ytm.pages.insert(key.to_string(), PageState::Loading);
        if let Some(q) = key.strip_prefix("search:") {
            s.request(Request::Search(q.to_string()));
        } else if let Some(vid) = key.strip_prefix("radio:") {
            s.request(Request::Radio(vid.to_string()));
        } else {
            s.request(Request::Page(key.to_string()));
        }
    }

    /// Every frame: a YouTube song that started playing goes to the front of "Recently played"
    /// (saved with the config, so it is there after a restart).
    pub(super) fn ytm_note_played(&mut self) {
        let Some(id) = self.playback.track.as_ref().map(|t| t.id) else { return };
        if self.ytm.noted == Some(id)
            || !crate::ytm::catalog::is_yt(id)
            || self.playback.state != crate::audio::engine::PlayState::Playing
        {
            return;
        }
        self.ytm.noted = Some(id);
        let Some(lib) = self.library.as_ref() else { return };
        let Some(t) = lib.track(id) else { return };
        let Some(vid) = crate::ytm::catalog::video_id(t) else { return };
        let link = |name: &str, id: crate::library_model::Id| {
            (!name.is_empty()).then(|| crate::ytm::Link {
                name: name.to_string(),
                id: lib.ext.yt_id(id).map(str::to_string),
            })
        };
        let song = crate::ytm::Song {
            video_id: vid.to_string(),
            title: t.title.to_string(),
            artists: link(&t.artist, t.artist_id).into_iter().collect(),
            album: link(&t.album, t.album_id),
            duration_ms: t.duration_ms.max(self.playback.duration_ms.min(u32::MAX as u64) as u32),
            thumb: t.thumb.as_deref().map(str::to_string),
        };
        let recent = &mut self.config.ytm_recent;
        recent.retain(|s| s.video_id != song.video_id);
        recent.insert(0, song);
        recent.truncate(crate::config::YTM_RECENT_MAX);
        self.save_config();
    }

    /// The tab's own shelves: "Recently played" as library ids, and the radio of the seed song.
    fn ytm_prepare_suggestions(&mut self) {
        let Some(lib) = self.library.as_mut() else { return };
        self.ytm.recent_ids = self
            .config
            .ytm_recent
            .iter()
            .map(|s| {
                let id = lib.ext.id(&s.video_id);
                if lib.track(id).is_none() {
                    lib.ext.add_song(s);
                }
                id
            })
            .collect();
        let playing = self
            .playback
            .track
            .as_ref()
            .filter(|t| crate::ytm::catalog::is_yt(t.id))
            .and_then(|t| lib.track(t.id))
            .and_then(|t| Some((crate::ytm::catalog::video_id(t)?.to_string(), t.title.to_string())));
        self.ytm.seed = playing.or_else(|| {
            self.config.ytm_recent.first().map(|s| (s.video_id.clone(), s.title.clone()))
        });
        if let Some((vid, _)) = self.ytm.seed.clone() {
            self.ytm_request(&crate::ytm::service::radio_key(&vid), false);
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
                None => {
                    self.ytm_request(yview::tab_key(tab), false);
                    self.ytm_prepare_suggestions();
                }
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
