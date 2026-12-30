//! Shared building blocks for library views: routes, actions, the virtualised track table and
//! the art card grids.

use crate::library_model::{Id, LibraryModel, Playlist};
use crate::local_playlists::is_local;
use crate::ui::art::{ArtCache, Shape};
use crate::ui::icons::{self, Icon};
use crate::ui::layout;
use crate::ui::theme;
use egui::{Align2, Color32, FontId, Rect, RichText, Sense};
use std::sync::Arc;

/// Where playlists of [`crate::local_playlists`] are, as badges, menus and pages call it.
pub const ON_THIS_DEVICE: &str = "On this device";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibTab {
    Artists,
    Albums,
    Tracks,
    Genres,
}

/// Sub-tabs of the YouTube Music tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YtTab {
    /// YouTube Music's Home (the only page: there is no account, so no library tabs).
    Home,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Home,
    Search,
    Library(LibTab),
    Playlists,
    Artist(Id),
    Album(Id),
    Playlist(Id),
    Genre(Arc<str>),
    /// A "Made for you" mix, by [`crate::player::mixes::Mix::key`].
    Mix(String),
    /// The station started last (kept in [`RadioStation`] on the app).
    Radio,
    /// Full-screen Now playing page with the retro visualiser.
    NowPlaying,
    Settings,
    /// YouTube Music (only while it is turned on). Its albums, artists and playlists open in the
    /// ordinary album/artist/playlist pages, with negative ids.
    YouTube(YtTab),
}

/// A started radio station, shown as its own page (like Spotify's radio playlists).
#[derive(Debug, Clone, Default)]
pub struct RadioStation {
    /// Name of the seed (track, album or artist title).
    pub name: String,
    pub thumb: Option<String>,
    /// Round art for artist seeds.
    pub round: bool,
    /// Station tracks in play order; empty while `loading`.
    pub ids: Vec<Id>,
    /// The similar-tracks lookup is still running.
    pub loading: bool,
}

/// Where a radio station starts from.
#[derive(Debug, Clone, PartialEq)]
pub enum RadioSeed {
    Track(Id),
    Album(Id),
    Artist(Id),
}

/// Things views ask the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum UiAction {
    Navigate(Route),
    /// Replace the queue with `ids` and start at `start`.
    Play(Vec<Id>, usize),
    PlayShuffled(Vec<Id>),
    PlayNext(Vec<Id>),
    AddToQueue(Vec<Id>),
    Radio(RadioSeed),
    /// Rating 0..=10 (0 clears).
    Rate(Id, u8),
    /// Ask for a name, then create a playlist holding these tracks (may be empty).
    NewPlaylist(Vec<Id>),
    /// Append tracks to a playlist (asks first when some are already in it).
    AddToPlaylist(Id, Vec<Id>),
    /// Add all songs of a YouTube playlist (the second id) to a playlist, or to a new one. Those
    /// not loaded yet are fetched first.
    AddYtPlaylist(Option<Id>, Id),
    /// Remove entries from a playlist, by playlist page table row.
    RemoveFromPlaylist(Id, Vec<usize>),
    /// Move a playlist entry from one table row to another.
    MovePlaylistItem(Id, usize, usize),
    /// Ask for a new name.
    RenamePlaylist(Id),
    /// Ask for confirmation, then delete.
    DeletePlaylist(Id),
    /// Show the Track info dialog.
    TrackInfo(Id),
    /// Keep (or stop keeping) albums, playlists or songs downloaded.
    SetOffline(Vec<crate::cache::offline::Pin>, bool),
    /// Try failed downloads again.
    RetryDownloads,
    /// Search YouTube Music (an empty query goes back to the tab).
    YtSearch(String),
    /// Fetch a YouTube Music page again (after an error).
    YtRetry(String),
}

/// Selected rows of one track list (click, Ctrl+click, Shift+click, Ctrl+A).
#[derive(Debug, Default, Clone)]
pub struct Selection {
    /// Salt of the list the rows belong to.
    pub list: String,
    /// Selected rows, ascending.
    pub rows: std::collections::BTreeSet<usize>,
    /// Track id of each selected row, in row order.
    pub ids: Vec<Id>,
    /// Row Shift+click extends from.
    anchor: Option<usize>,
    /// The list is this playlist (selection can be removed from it).
    pub playlist: Option<Id>,
    /// Touch multi-select mode (entered by a long press): taps toggle rows, the selection bar
    /// shows even for one row, Back leaves it.
    pub mode: bool,
}

impl Selection {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn contains(&self, list: &str, row: usize) -> bool {
        self.list == list && self.rows.contains(&row)
    }

    /// More than one row selected: menus and the selection bar act on all of them.
    pub fn is_multi(&self) -> bool {
        self.rows.len() > 1
    }

    /// Touch: a long press on `row` starts multi-select with that row.
    pub fn start_mode(&mut self, list: &str, row: usize, ids: &[Id], playlist: Option<Id>) {
        self.click(list, row, ids, false, false, playlist);
        self.mode = true;
    }

    /// Touch: a tap in multi-select toggles the row; the mode ends with the last row.
    pub fn toggle_in_mode(&mut self, list: &str, row: usize, ids: &[Id], playlist: Option<Id>) {
        self.click(list, row, ids, true, false, playlist);
        if self.rows.is_empty() {
            self.clear();
        }
    }

    /// Apply a click on `row` of `list` (`toggle` = Ctrl, `range` = Shift).
    pub fn click(&mut self, list: &str, row: usize, ids: &[Id], toggle: bool, range: bool, playlist: Option<Id>) {
        if self.list != list {
            self.clear();
            self.list = list.to_string();
        }
        self.playlist = playlist;
        match (range, self.anchor) {
            (true, Some(a)) => {
                self.rows = (a.min(row)..=a.max(row)).collect();
            }
            _ if toggle => {
                if !self.rows.remove(&row) {
                    self.rows.insert(row);
                }
                self.anchor = Some(row);
            }
            _ => {
                self.rows = [row].into();
                self.anchor = Some(row);
            }
        }
        self.sync_ids(ids);
    }

    pub fn select_all(&mut self, list: &str, ids: &[Id], playlist: Option<Id>) {
        self.list = list.to_string();
        self.playlist = playlist;
        self.rows = (0..ids.len()).collect();
        self.anchor = Some(0);
        self.sync_ids(ids);
    }

    fn sync_ids(&mut self, ids: &[Id]) {
        self.ids = self.rows.iter().filter_map(|&r| ids.get(r).copied()).collect();
    }

    /// Forget the selection when `list` no longer shows the selected tracks at those rows
    /// (re-sorted, filtered or edited).
    fn validate(&mut self, list: &str, ids: &[Id]) {
        if self.list != list || self.rows.is_empty() {
            return;
        }
        let ok = self.rows.len() == self.ids.len() && self.rows.iter().zip(&self.ids).all(|(&r, &id)| ids.get(r) == Some(&id));
        if !ok {
            self.clear();
        }
    }

    /// Ctrl+A selects the whole list, Esc clears (unless a text field has the keyboard).
    fn keys(&mut self, ui: &egui::Ui, list: &str, ids: &[Id], playlist: Option<Id>) {
        if ui.ctx().egui_wants_keyboard_input() || !(self.list.is_empty() || self.list == list) {
            return;
        }
        let (all, esc) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, egui::Key::A), i.key_pressed(egui::Key::Escape)));
        if all {
            self.select_all(list, ids, playlist);
        } else if esc {
            self.clear();
        }
    }
}

/// Everything a view needs for one frame.
pub struct ViewCtx<'a> {
    pub lib: &'a LibraryModel,
    pub art: &'a mut ArtCache,
    pub actions: &'a mut Vec<UiAction>,
    pub now_playing: Option<Id>,
    /// Home mixes, refreshed after syncs and plays.
    pub mixes: &'a crate::player::mixes::Mixes,
    /// Similar artists looked up so far ("Fans also like"), by artist id.
    pub similar: &'a std::collections::HashMap<Id, Vec<Id>>,
    /// Selected rows of the current page's track list.
    pub selection: &'a mut Selection,
    /// Downloads for offline listening.
    pub offline: &'a crate::cache::offline::OfflineState,
    /// Songs fully in the streamed-audio cache.
    pub cached: &'a std::collections::HashSet<Id>,
    /// Touch layout state; `None` in the desktop layout.
    pub touch: Option<&'a mut TouchView>,
    /// YouTube entries of the Plex playlist being shown (its local overlay; empty while
    /// YouTube Music is off).
    pub overlay: &'a [crate::ytm::overlay::Entry],
    /// YouTube songs (count, duration ms) each Plex playlist holds in its overlay, for the
    /// Playlists page's counts (empty while YouTube Music is off).
    pub overlay_totals: &'a std::collections::HashMap<Id, (u32, u64)>,
    /// Why the playlists on this device could not be read, if so.
    pub local_notice: Option<&'a str>,
}

/// What the touch layout's views share with the shell.
#[derive(Debug, Default)]
pub struct TouchView {
    /// The ⋮ action sheet to show.
    pub sheet: Option<MenuSheet>,
    /// The playlist in Edit mode (remove buttons and drag handles on its rows).
    pub edit: Option<Id>,
    /// The page scrolls as a whole: track tables draw inline instead of in their own scroll area.
    pub inline: bool,
}

/// Content of the touch action sheet: the same menus the desktop shows on right-click.
#[derive(Debug, Clone, PartialEq)]
pub enum MenuSheet {
    Track { id: Id, ids: Vec<Id>, row: usize, playlist: Option<Id> },
    /// The multi-selection (`selection_menu`).
    Selection,
    /// Rename/delete a playlist (its page's ⋮).
    Playlist(Id),
}

impl ViewCtx<'_> {
    pub fn is_touch(&self) -> bool {
        self.touch.is_some()
    }

    /// The playlist page in touch Edit mode, if any.
    pub fn editing(&self) -> Option<Id> {
        self.touch.as_ref().and_then(|t| t.edit)
    }

    pub fn open_sheet(&mut self, sheet: MenuSheet) {
        if let Some(t) = self.touch.as_deref_mut() {
            t.sheet = Some(sheet);
        }
    }
}

pub fn fmt_duration(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn fmt_long_duration(ms: u64) -> String {
    let m = ms / 60_000;
    if ms < 60_000 {
        format!("{} sec", ms / 1000)
    } else if m >= 60 {
        format!("{} h {} min", m / 60, m % 60)
    } else {
        format!("{m} min")
    }
}

/// Sub-heading used inside scrollable pages.
pub fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(title).size(20.0).strong());
    ui.add_space(6.0);
}

/// "1 track" / "24 tracks".
pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Text that is clipped with an ellipsis to `width`.
/// The small square "YouTube" label (Playlists cards, YouTube rows of a Plex playlist), drawn
/// with its left edge at `left` and centred on `left.y`. Returns its width.
pub fn badge_chip(ui: &egui::Ui, left: egui::Pos2, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(11.0), theme::TEXT);
    let size = galley.size() + egui::vec2(10.0, 4.0);
    let chip = Rect::from_min_size(egui::pos2(left.x, left.y - size.y / 2.0), size);
    ui.painter().rect(chip, 0.0, theme::SIDEBAR, egui::Stroke::new(1.0, theme::LINE_2), egui::StrokeKind::Inside);
    ui.painter().galley(chip.min + egui::vec2(5.0, 2.0), galley, theme::TEXT);
    size.x
}

/// A YouTube Music song shown among Plex entries (a Plex playlist's local overlay) is labelled.
fn yt_row_badge(opts: &TableOpts, id: Id) -> bool {
    opts.playlist.is_some() && crate::ytm::catalog::is_yt(id)
}

pub fn clipped(ui: &egui::Ui, pos: egui::Pos2, text: &str, size: f32, color: Color32, width: f32, align: Align2) {
    let galley = ui.painter().layout(
        text.to_string(),
        FontId::proportional(size),
        color,
        f32::INFINITY,
    );
    if galley.size().x <= width {
        ui.painter().galley(align.anchor_size(pos, galley.size()).min, galley, color);
        return;
    }
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(FontId::proportional(size), color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(align.anchor_size(pos, galley.size()).min, galley, color);
}

/// Page title row with an optional back button. Returns true if back was clicked.
pub fn page_header(ui: &mut egui::Ui, title: &str, can_back: bool) -> bool {
    let mut back = false;
    ui.horizontal(|ui| {
        if can_back && icons::button(ui, Icon::Back, 26.0, false).on_hover_text("Back").clicked() {
            back = true;
        }
        ui.heading(title);
    });
    back
}

/// Play / shuffle / radio buttons for a collection.
pub fn play_buttons(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], radio: Option<RadioSeed>) {
    play_buttons_of(ui, ctx, ids, radio, None);
}

/// [`play_buttons`]; `yt_playlist` is the YouTube playlist being shown, whose songs may not all
/// be in `ids` yet.
pub fn play_buttons_of(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], radio: Option<RadioSeed>, yt_playlist: Option<Id>) {
    ui.horizontal(|ui| {
        if ctx.is_touch() {
            ui.spacing_mut().item_spacing.x = 2.0;
        }
        if icons::round_button(ui, Icon::Play, 46.0).on_hover_text("Play").clicked() && !ids.is_empty() {
            ctx.actions.push(UiAction::Play(ids.to_vec(), 0));
        }
        ui.add_space(6.0);
        if icons::button(ui, Icon::Shuffle, 30.0, false).on_hover_text("Shuffle play").clicked() && !ids.is_empty() {
            ctx.actions.push(UiAction::PlayShuffled(ids.to_vec()));
        }
        if let Some(seed) = radio {
            if icons::button(ui, Icon::Radio, 30.0, false).on_hover_text("Start radio").clicked() {
                ctx.actions.push(UiAction::Radio(seed));
            }
        }
        if icons::button(ui, Icon::Queue, 30.0, false).on_hover_text("Add to queue").clicked() && !ids.is_empty() {
            ctx.actions.push(UiAction::AddToQueue(ids.to_vec()));
        }
        let add = icons::button(ui, Icon::Plus, 30.0, false).on_hover_text("Add to playlist");
        if !ids.is_empty() {
            egui::Popup::menu(&add).show(|ui| match yt_playlist {
                Some(source) => playlist_menu(ui, ctx, None, |target| UiAction::AddYtPlaylist(target, source)),
                None => add_to_playlist_menu(ui, ctx, ids, None),
            });
        }
    });
}

/// Download toggle for a collection: shows progress while its songs download and turns accent
/// once all of them are on this computer. `pins` are what it keeps offline, `ids` its songs.
pub fn download_button(ui: &mut egui::Ui, ctx: &mut ViewCtx, pins: Vec<crate::cache::offline::Pin>, ids: &[Id]) {
    // Nothing downloadable (empty, or only YouTube Music songs).
    if ids.iter().all(|id| crate::ytm::catalog::is_yt(*id)) {
        return;
    }
    let pinned = !pins.is_empty() && pins.iter().all(|p| ctx.offline.pinned(*p));
    let (done, total) = ctx.offline.progress(ids);
    let complete = pinned && done == total;
    let tip = if complete {
        "Downloaded: plays without a connection. Click to remove the download.".to_string()
    } else if pinned {
        format!("Downloading {done} of {total} songs. Click to cancel.")
    } else {
        "Download to play without a connection".to_string()
    };
    let resp = icons::button(ui, Icon::Download, 30.0, complete).on_hover_text(tip);
    if pinned && !complete {
        // Progress arc around the icon.
        let c = resp.rect.center();
        let r = resp.rect.width() / 2.0 + 1.0;
        let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
        let n = 32;
        let pts: Vec<egui::Pos2> = (0..=((n as f32 * frac).ceil() as usize))
            .map(|i| {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * (i as f32 / n as f32).min(frac);
                egui::pos2(c.x + r * a.cos(), c.y + r * a.sin())
            })
            .collect();
        ui.painter().circle_stroke(c, r, egui::Stroke::new(2.0, theme::CARD_HOVER));
        if pts.len() > 1 {
            ui.painter().add(egui::Shape::line(pts, egui::Stroke::new(2.0, theme::ACCENT)));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    if resp.clicked() {
        ctx.actions.push(UiAction::SetOffline(pins, !pinned));
    }
}

/// "New playlist…" and every regular playlist (except `skip`, the one being shown), those on
/// this device first; picking one adds `ids` to it. In a Plex playlist YouTube songs go in as the
/// matching Plex track when there surely is one, otherwise into the playlist's overlay on this
/// device (see `ytm::overlay`); a playlist on this device keeps them as they are.
pub fn add_to_playlist_menu(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], skip: Option<Id>) {
    playlist_menu(ui, ctx, skip, |target| match target {
        Some(pl) => UiAction::AddToPlaylist(pl, ids.to_vec()),
        None => UiAction::NewPlaylist(ids.to_vec()),
    });
}

/// The menu of [`add_to_playlist_menu`]; `add` is what picking a playlist (`None`: a new one)
/// does.
fn playlist_menu(ui: &mut egui::Ui, ctx: &mut ViewCtx, skip: Option<Id>, add: impl Fn(Option<Id>) -> UiAction) {
    ui.set_min_width(200.0);
    if ui.button("New playlist…").clicked() {
        ctx.actions.push(add(None));
        ui.close();
    }
    let lists = ctx.lib.user_playlists().filter(|p| !p.smart && Some(p.id) != skip);
    let (local, plex): (Vec<_>, Vec<_>) = lists.partition(|p| is_local(p.id));
    if local.is_empty() && plex.is_empty() {
        return;
    }
    ui.separator();
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (place, lists) in [(ON_THIS_DEVICE, local), ("Plex server", plex)] {
            if lists.is_empty() {
                continue;
            }
            ui.add_space(2.0);
            ui.label(RichText::new(place).small().color(theme::TEXT_DIM));
            for p in lists {
                if ui.button(&*p.title).clicked() {
                    ctx.actions.push(add(Some(p.id)));
                    ui.close();
                }
            }
        }
    });
}

#[derive(Debug, Clone, Copy)]
pub struct TableOpts {
    /// Show the album column.
    pub album: bool,
    /// Show artist under the title.
    pub artist: bool,
    /// Show the track number (album view) instead of the row number.
    pub track_numbers: bool,
    /// Show small cover art per row.
    pub art: bool,
    /// The list is this (regular) playlist: rows can be dragged to reorder and removed.
    pub playlist: Option<Id>,
}

pub const ROW_H: f32 = 48.0;

/// Virtualised track list with its own scroll area. `ids` are track ids in display order.
pub fn track_table(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], opts: TableOpts, salt: &str) {
    track_table_at(ui, ctx, ids, opts, salt, None);
}

/// [`track_table`] that first scrolls so row `scroll_to` is at the top (A–Z jump bar).
pub fn track_table_at(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], opts: TableOpts, salt: &str, scroll_to: Option<usize>) {
    if ids.is_empty() {
        ui.label(RichText::new("No tracks").color(theme::TEXT_DIM));
        return;
    }
    ctx.selection.validate(salt, ids);
    ctx.selection.keys(ui, salt, ids, opts.playlist);
    let row_h = if ctx.is_touch() { layout::ROW_H } else { ROW_H };
    if scroll_to.is_none() && ctx.touch.as_ref().is_some_and(|t| t.inline) {
        // Touch detail pages scroll as a whole: draw the rows in place, only those in view.
        let stride = row_h + ui.spacing().item_spacing.y;
        let top = ui.cursor().top();
        let clip = ui.clip_rect();
        let n = ids.len();
        let first = (((clip.top() - top) / stride).floor().max(0.0) as usize).min(n);
        let last = ((((clip.bottom() - top) / stride).ceil().max(0.0) as usize) + 1).clamp(first, n);
        ui.add_space(first as f32 * stride);
        for row in first..last {
            track_row(ui, ctx, ids, opts, row, salt);
        }
        ui.add_space((n - last) as f32 * stride);
        return;
    }
    let mut area = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]);
    if let Some(row) = scroll_to {
        area = area.vertical_scroll_offset(row as f32 * (row_h + ui.spacing().item_spacing.y));
    }
    area.show_rows(ui, row_h, ids.len(), |ui, range| {
            for row in range {
                track_row(ui, ctx, ids, opts, row, salt);
            }
        });
}

/// One track row, drawn at the cursor. Used by both the virtualised table and inline lists.
pub fn track_row(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], opts: TableOpts, row: usize, list: &str) {
    if ctx.is_touch() {
        touch_track_row(ui, ctx, ids, opts, row, list);
        return;
    }
    let id = ids[row];
    let Some(t) = ctx.lib.track(id) else { return };
    let sense = if opts.playlist.is_some() { Sense::click_and_drag() } else { Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), sense);
    if let Some(pl) = opts.playlist {
        playlist_drag(ui, ctx, pl, row, rect, &resp);
    }
    let playing = ctx.now_playing == Some(id);
    let w = rect.width();
    let mut x = rect.left() + 10.0;
    let cy = rect.center().y;
    // The hover play icon is a single-click button (Spotify style); double-clicking the row
    // still plays too. It sits on top of the row, so hovering it keeps the row highlighted.
    let icon_rect = Rect::from_center_size(egui::pos2(x + 12.0, cy), egui::vec2(16.0, 16.0));
    let play = (!playing).then(|| ui.interact(icon_rect.expand(8.0), resp.id.with("play"), Sense::click()));
    let play_hovered = play.as_ref().is_some_and(|p| p.hovered());
    let hovered = resp.hovered() || play_hovered;
    // Click selects (Ctrl toggles, Shift extends); right-click on an unselected row selects it.
    if resp.clicked() || (resp.secondary_clicked() && !ctx.selection.contains(list, row)) {
        let m = ui.input(|i| i.modifiers);
        let primary = resp.clicked();
        ctx.selection.click(list, row, ids, primary && m.command, primary && m.shift, opts.playlist);
    }
    let selected = ctx.selection.contains(list, row);
    if selected {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::SELECTED);
        theme::selection_marker(ui.painter(), rect);
    } else if hovered {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::CARD_HOVER);
    }
    // Number / playing marker.
    let num = if opts.track_numbers { t.index as usize } else { row + 1 };
    if playing {
        icons::paint(ui.painter(), icon_rect, Icon::Volume, theme::ACCENT);
    } else if hovered {
        icons::paint(ui.painter(), icon_rect, Icon::Play, if play_hovered { theme::ACCENT } else { theme::TEXT });
    } else {
        ui.painter().text(egui::pos2(x + 24.0, cy), Align2::RIGHT_CENTER, num.to_string(), FontId::proportional(13.0), theme::TEXT_DIM);
    }
    x += 40.0;
    if opts.art {
        let r = Rect::from_min_size(egui::pos2(x, cy - 18.0), egui::vec2(36.0, 36.0));
        ctx.art.paint(ui, r, t.thumb.as_deref(), &t.album, Shape::Rounded(theme::RADIUS_U8));
        x += 46.0;
    }
    let dur_w = 60.0;
    let album_w = if opts.album { (w * 0.28).min(320.0) } else { 0.0 };
    let title_w = (rect.right() - x - dur_w - album_w - 20.0).max(60.0);
    let title_color = if playing { theme::ACCENT } else { theme::TEXT };
    if opts.artist {
        clipped(ui, egui::pos2(x, cy - 9.0), &t.title, 14.5, title_color, title_w, Align2::LEFT_CENTER);
        let bw = if yt_row_badge(&opts, id) { badge_chip(ui, egui::pos2(x, cy + 10.0), "YouTube") + 6.0 } else { 0.0 };
        clipped(ui, egui::pos2(x + bw, cy + 10.0), t.display_artist(), 12.5, theme::TEXT_DIM, (title_w - bw).max(20.0), Align2::LEFT_CENTER);
    } else {
        clipped(ui, egui::pos2(x, cy), &t.title, 14.5, title_color, title_w, Align2::LEFT_CENTER);
    }
    if opts.album {
        let ax = rect.right() - dur_w - album_w - 10.0;
        clipped(ui, egui::pos2(ax, cy), &t.album, 13.0, theme::TEXT_DIM, album_w - 10.0, Align2::LEFT_CENTER);
    }
    if ctx.offline.has(id) {
        let dr = Rect::from_center_size(egui::pos2(rect.right() - dur_w - 34.0, cy), egui::vec2(13.0, 13.0));
        icons::paint(ui.painter(), dr, Icon::Download, theme::ACCENT.linear_multiply(0.8));
    } else if ctx.cached.contains(&id) {
        // In the streamed-audio cache: plays without the network until it is evicted.
        let c = egui::pos2(rect.right() - dur_w - 34.0, cy);
        ui.painter().circle_filled(c, 3.0, theme::TEXT_DIM);
        let tip = ui.interact(Rect::from_center_size(c, egui::vec2(13.0, 13.0)), resp.id.with("cached"), egui::Sense::hover());
        tip.on_hover_text("Cached");
    }
    if t.user_rating > 0.0 {
        let sr = Rect::from_center_size(egui::pos2(rect.right() - dur_w - 14.0, cy), egui::vec2(14.0, 14.0));
        icons::paint(ui.painter(), sr, Icon::StarFilled, theme::ACCENT.linear_multiply(0.8));
    }
    // Unknown length (YouTube search rows don't say): blank rather than 0:00.
    let dur = if t.duration_ms > 0 { fmt_duration(t.duration_ms as u64) } else { String::new() };
    ui.painter().text(
        egui::pos2(rect.right() - 12.0, cy),
        Align2::RIGHT_CENTER,
        dur,
        FontId::proportional(13.0),
        theme::TEXT_DIM,
    );
    let play_clicked = play.is_some_and(|p| p.on_hover_text("Play").on_hover_cursor(egui::CursorIcon::PointingHand).clicked());
    if play_clicked || resp.double_clicked() {
        ctx.actions.push(UiAction::Play(ids.to_vec(), row));
    }
    resp.context_menu(|ui| {
        if ctx.selection.is_multi() && ctx.selection.contains(list, row) {
            selection_menu(ui, ctx);
        } else {
            track_menu(ui, ctx, id, ids, row, opts.playlist);
        }
    });
}

/// Touch track row ([`layout::ROW_H`] tall): art, title and artist, album and duration when there
/// is room, and a ⋮ button for the menu. Tap plays, long press starts multi-select. In playlist
/// Edit mode: a remove button in front and a drag handle instead of ⋮.
fn touch_track_row(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], opts: TableOpts, row: usize, list: &str) {
    let id = ids[row];
    let Some(t) = ctx.lib.track(id) else { return };
    let editing = opts.playlist.is_some() && ctx.editing() == opts.playlist;
    let select_mode = ctx.selection.mode && ctx.selection.list == list;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), layout::ROW_H), Sense::click());
    let playing = ctx.now_playing == Some(id);
    let selected = ctx.selection.contains(list, row);
    if selected {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::SELECTED);
        theme::selection_marker(ui.painter(), rect);
    } else if resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::CARD_HOVER);
    }
    let cy = rect.center().y;
    let slot = |x: f32| Rect::from_min_size(egui::pos2(x, cy - layout::MIN_TARGET / 2.0), egui::vec2(layout::MIN_TARGET, layout::MIN_TARGET));
    let mut x = rect.left() + 4.0;
    let mut remove = None;
    if editing {
        let r = slot(x);
        let b = ui.interact(r, resp.id.with("remove"), Sense::click());
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), egui::vec2(18.0, 18.0)), Icon::Close, if b.is_pointer_button_down_on() { theme::ERROR } else { theme::TEXT_DIM });
        remove = Some(b);
        x += layout::MIN_TARGET;
    } else if select_mode {
        let c = slot(x).center();
        if selected {
            ui.painter().circle_filled(c, 11.0, theme::ACCENT);
            let tick = egui::Stroke::new(2.0, theme::ON_ACCENT);
            ui.painter().line_segment([c + egui::vec2(-5.0, 0.0), c + egui::vec2(-1.5, 4.0)], tick);
            ui.painter().line_segment([c + egui::vec2(-1.5, 4.0), c + egui::vec2(5.0, -4.0)], tick);
        } else {
            ui.painter().circle_stroke(c, 11.0, egui::Stroke::new(1.5, theme::TEXT_DIM));
        }
        x += layout::MIN_TARGET;
    }
    x += 4.0;
    if opts.art {
        let r = Rect::from_min_size(egui::pos2(x, cy - 24.0), egui::vec2(48.0, 48.0));
        ctx.art.paint(ui, r, t.thumb.as_deref(), &t.album, Shape::Rounded(theme::RADIUS_U8));
        if playing {
            ui.painter().rect_filled(r, theme::RADIUS, theme::scrim(0.55));
            icons::paint(ui.painter(), r.shrink(14.0), Icon::Volume, theme::ACCENT);
        }
        x += 60.0;
    } else {
        let num = if opts.track_numbers { t.index as usize } else { row + 1 };
        if playing {
            icons::paint(ui.painter(), Rect::from_center_size(egui::pos2(x + 14.0, cy), egui::vec2(18.0, 18.0)), Icon::Volume, theme::ACCENT);
        } else {
            ui.painter().text(egui::pos2(x + 24.0, cy), Align2::RIGHT_CENTER, num.to_string(), FontId::proportional(14.0), theme::TEXT_DIM);
        }
        x += 38.0;
    }
    let trail = slot(rect.right() - layout::MIN_TARGET - 2.0);
    let (show_album, show_dur) = layout::row_columns(rect.width());
    let dur_w = if show_dur { 52.0 } else { 0.0 };
    let album_w = if show_album && opts.album { (rect.width() * 0.26).min(280.0) } else { 0.0 };
    let text_right = trail.left() - dur_w - album_w - 8.0;
    let title_w = (text_right - x).max(40.0);
    let title_color = if playing { theme::ACCENT } else { theme::TEXT };
    clipped(ui, egui::pos2(x, cy - 10.0), &t.title, 15.5, title_color, title_w, Align2::LEFT_CENTER);
    let mut sub = t.display_artist().to_string();
    if ctx.offline.has(id) {
        sub = format!("↓ {sub}");
    }
    let bw = if yt_row_badge(&opts, id) { badge_chip(ui, egui::pos2(x, cy + 11.0), "YouTube") + 6.0 } else { 0.0 };
    clipped(ui, egui::pos2(x + bw, cy + 11.0), &sub, 13.0, theme::TEXT_DIM, (title_w - bw).max(20.0), Align2::LEFT_CENTER);
    if album_w > 0.0 {
        clipped(ui, egui::pos2(text_right + 8.0, cy), &t.album, 13.5, theme::TEXT_DIM, album_w - 8.0, Align2::LEFT_CENTER);
    }
    if show_dur {
        let dur = if t.duration_ms > 0 { fmt_duration(t.duration_ms as u64) } else { String::new() };
        ui.painter().text(egui::pos2(trail.left() - 4.0, cy), Align2::RIGHT_CENTER, dur, FontId::proportional(13.5), theme::TEXT_DIM);
    }
    // Trailing control: drag handle in Edit mode, ⋮ otherwise.
    if editing {
        let handle = ui.interact(trail, resp.id.with("handle"), Sense::drag());
        icons::paint(ui.painter(), Rect::from_center_size(trail.center(), egui::vec2(22.0, 22.0)), Icon::Handle, if handle.dragged() { theme::ACCENT } else { theme::TEXT_DIM });
        if let Some(pl) = opts.playlist {
            playlist_drag(ui, ctx, pl, row, rect, &handle);
        }
    } else {
        let more = ui.interact(trail, resp.id.with("more"), Sense::click());
        icons::paint(ui.painter(), Rect::from_center_size(trail.center(), egui::vec2(22.0, 22.0)), Icon::More, if more.is_pointer_button_down_on() { theme::TEXT } else { theme::TEXT_DIM });
        if more.clicked() {
            if ctx.selection.is_multi() && selected {
                ctx.open_sheet(MenuSheet::Selection);
            } else {
                ctx.open_sheet(MenuSheet::Track { id, ids: ids.to_vec(), row, playlist: opts.playlist });
            }
        }
    }
    if let (Some(b), Some(pl)) = (remove, opts.playlist) {
        if b.clicked() {
            ctx.actions.push(UiAction::RemoveFromPlaylist(pl, vec![row]));
            return;
        }
    }
    if editing {
        return;
    }
    let (held, tap) = layout::long_press(ui, &resp);
    if held {
        ctx.selection.start_mode(list, row, ids, opts.playlist);
    } else if tap {
        if select_mode {
            ctx.selection.toggle_in_mode(list, row, ids, opts.playlist);
        } else {
            ctx.actions.push(UiAction::Play(ids.to_vec(), row));
        }
    }
}

/// The touch action sheet: the right-click menus of the desktop, as a full-width bottom sheet
/// that scrolls when the screen is lower than its menu (a phone on its side). Call once per
/// frame after the page.
pub fn action_sheet(ui: &mut egui::Ui, ctx: &mut ViewCtx) {
    let Some(sheet) = ctx.touch.as_ref().and_then(|t| t.sheet.clone()) else { return };
    let screen = ui.ctx().content_rect();
    let ins = layout::insets(ui.ctx());
    let area = egui::Modal::default_area(egui::Id::unique("action-sheet")).anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -ins.bottom));
    let frame = egui::Frame::popup(&ui.ctx().global_style()).inner_margin(egui::Margin::symmetric(12, 12)).corner_radius(0);
    let width = (screen.width() - ins.left - ins.right - 24.0).min(640.0);
    let height = screen.height() - ins.top - ins.bottom - frame.total_margin().sum().y;
    let chosen_before = ctx.actions.len();
    let modal = egui::Modal::new(egui::Id::unique("action-sheet-modal")).area(area).frame(frame).show(ui.ctx(), |ui| {
        ui.set_width(width);
        // Flat list rows rather than boxed buttons.
        let wv = &mut ui.visuals_mut().widgets;
        for w in [&mut wv.inactive, &mut wv.hovered, &mut wv.active] {
            w.bg_stroke = egui::Stroke::NONE;
        }
        wv.inactive.weak_bg_fill = Color32::TRANSPARENT;
        let menu = |ui: &mut egui::Ui| match &sheet {
            MenuSheet::Track { id, ids, row, playlist } => {
                if let Some(t) = ctx.lib.track(*id) {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(48.0, 48.0), Sense::hover());
                        ctx.art.paint(ui, r, t.thumb.as_deref(), &t.album, Shape::Rounded(theme::RADIUS_U8));
                        ui.vertical(|ui| {
                            ui.label(RichText::new(t.title.as_ref()).strong());
                            ui.label(RichText::new(t.display_artist()).small().color(theme::TEXT_DIM));
                        });
                    });
                    ui.separator();
                }
                track_menu(ui, ctx, *id, ids, *row, *playlist);
            }
            MenuSheet::Selection => selection_menu(ui, ctx),
            MenuSheet::Playlist(id) => {
                if ui.button("Rename…").clicked() {
                    ctx.actions.push(UiAction::RenamePlaylist(*id));
                    ui.close();
                }
                if ui.button("Delete playlist…").clicked() {
                    ctx.actions.push(UiAction::DeletePlaylist(*id));
                    ui.close();
                }
            }
        };
        // Without the minimum it stays as low as the last sheet shown was.
        egui::ScrollArea::vertical().id_salt("action-sheet").max_height(height).min_scrolled_height(height).show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), menu);
        });
    });
    // Something was chosen (also from a submenu like Add to playlist, whose close only closes
    // the submenu): the sheet goes too.
    if modal.should_close() || ctx.actions.len() > chosen_before {
        if let Some(t) = ctx.touch.as_deref_mut() {
            t.sheet = None;
        }
    }
}

/// Id of the playlist row being dragged (egui temp memory; cleared by [`end_playlist_drag`]).
fn drag_id(playlist: Id) -> egui::Id {
    egui::Id::unique(("playlist-drag", playlist))
}

/// Drag to reorder on playlist pages: remembers the dragged row, marks where it would land and
/// asks the app to move it when the button is released over another row.
fn playlist_drag(ui: &mut egui::Ui, ctx: &mut ViewCtx, playlist: Id, row: usize, rect: Rect, resp: &egui::Response) {
    let id = drag_id(playlist);
    if resp.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, row));
    }
    let Some(from) = ui.data(|d| d.get_temp::<usize>(id)) else { return };
    if from == row {
        ui.painter().rect_filled(rect, theme::RADIUS, theme::CARD);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        return;
    }
    // Not the latest position: a finger has none any more in the frame it lifts.
    let over = ui.ctx().pointer_interact_pos().is_some_and(|p| rect.contains(p));
    if !over {
        return;
    }
    // The row lands where this one is: above it when moving up, below it when moving down.
    let y = if row < from { rect.top() + 1.0 } else { rect.bottom() - 1.0 };
    ui.painter().line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], egui::Stroke::new(2.0, theme::ACCENT));
    if ui.input(|i| i.pointer.any_released()) {
        ctx.actions.push(UiAction::MovePlaylistItem(playlist, from, row));
        ui.data_mut(|d| d.remove::<usize>(id));
    }
}

/// Forget a finished (or cancelled) playlist row drag. Call after drawing the table.
pub fn end_playlist_drag(ui: &mut egui::Ui, playlist: Id) {
    if ui.input(|i| i.pointer.any_released() || i.key_pressed(egui::Key::Escape)) {
        ui.data_mut(|d| d.remove::<usize>(drag_id(playlist)));
    }
}

/// Non-scrolling track list for pages that already scroll. Draws at most `max_rows` rows.
pub fn track_list(ui: &mut egui::Ui, ctx: &mut ViewCtx, ids: &[Id], opts: TableOpts, max_rows: usize, salt: &str) {
    if ids.is_empty() {
        ui.label(RichText::new("No tracks").color(theme::TEXT_DIM));
        return;
    }
    let shown = &ids[..ids.len().min(max_rows)];
    ctx.selection.validate(salt, shown);
    ctx.selection.keys(ui, salt, shown, opts.playlist);
    for row in 0..shown.len() {
        track_row(ui, ctx, shown, opts, row, salt);
    }
}

/// Right-click menu for several selected tracks.
fn selection_menu(ui: &mut egui::Ui, ctx: &mut ViewCtx) {
    let ids = ctx.selection.ids.clone();
    let rows: Vec<usize> = ctx.selection.rows.iter().copied().collect();
    let playlist = ctx.selection.playlist;
    ui.set_min_width(200.0);
    ui.label(RichText::new(format!("{} selected", plural(ids.len(), "track", "tracks"))).small().color(theme::TEXT_DIM));
    if ui.button("Play").clicked() {
        ctx.actions.push(UiAction::Play(ids.clone(), 0));
        ui.close();
    }
    if ui.button("Play next").clicked() {
        ctx.actions.push(UiAction::PlayNext(ids.clone()));
        ui.close();
    }
    if ui.button("Add to queue").clicked() {
        ctx.actions.push(UiAction::AddToQueue(ids.clone()));
        ui.close();
    }
    ui.menu_button("Add to playlist", |ui| add_to_playlist_menu(ui, ctx, &ids, playlist));
    if let Some(pl) = playlist {
        if ui.button("Remove from this playlist").clicked() {
            ctx.actions.push(UiAction::RemoveFromPlaylist(pl, rows));
            ui.close();
        }
    }
}

/// Floating bar with actions for the selection, shown while two or more tracks are selected.
/// Draw it last on the page, `bottom` is the bottom edge of the content area.
pub fn selection_bar(ui: &mut egui::Ui, ctx: &mut ViewCtx, bottom: egui::Pos2) {
    if !(ctx.selection.is_multi() || ctx.selection.mode) {
        return;
    }
    let touch = ctx.is_touch();
    let ids = ctx.selection.ids.clone();
    let rows: Vec<usize> = ctx.selection.rows.iter().copied().collect();
    let playlist = ctx.selection.playlist;
    let mut clear = false;
    egui::Area::new(egui::Id::unique("selection-bar"))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(bottom - egui::vec2(0.0, 14.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).corner_radius(theme::RADIUS).inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(RichText::new(format!("{} selected", ids.len())).strong());
                    ui.separator();
                    if icons::button(ui, Icon::Play, 26.0, false).on_hover_text("Play the selection").clicked() {
                        ctx.actions.push(UiAction::Play(ids.clone(), 0));
                    }
                    if icons::button(ui, Icon::Queue, 26.0, false).on_hover_text("Add to queue").clicked() {
                        ctx.actions.push(UiAction::AddToQueue(ids.clone()));
                    }
                    let add = icons::button(ui, Icon::Plus, 26.0, false).on_hover_text("Add to playlist");
                    egui::Popup::menu(&add).show(|ui| add_to_playlist_menu(ui, ctx, &ids, playlist));
                    if let Some(pl) = playlist {
                        if icons::button(ui, Icon::Trash, 26.0, false).on_hover_text("Remove from this playlist").clicked() {
                            ctx.actions.push(UiAction::RemoveFromPlaylist(pl, rows.clone()));
                        }
                    }
                    if touch && icons::button(ui, Icon::More, 26.0, false).clicked() {
                        ctx.open_sheet(MenuSheet::Selection);
                    }
                    ui.separator();
                    if icons::button(ui, Icon::Close, 22.0, false).on_hover_text("Clear the selection (Esc)").clicked() {
                        clear = true;
                    }
                });
            });
        });
    if clear {
        ctx.selection.clear();
    }
}

/// One entry of a song's right-click menu (or touch action sheet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuEntry {
    Play,
    PlayNext,
    AddToQueue,
    AddToPlaylist,
    RemoveFromPlaylist,
    Radio,
    GoToAlbum,
    GoToArtist,
    RemoveDownload,
    Download,
    TrackInfo,
    Rate,
}

/// What a song's menu offers. YouTube Music songs get only Play, Play next, Add to queue, Add to
/// playlist and Track info: rating, radio, downloads and the Plex album/artist pages are Plex
/// features.
pub fn track_menu_entries(lib: &LibraryModel, offline: &crate::cache::offline::OfflineState, id: Id, playlist: Option<Id>) -> Vec<MenuEntry> {
    use MenuEntry::*;
    let Some(t) = lib.track(id) else { return Vec::new() };
    if crate::ytm::catalog::is_yt(id) {
        let mut v = vec![Play, PlayNext, AddToQueue, AddToPlaylist];
        if playlist.is_some() {
            v.push(RemoveFromPlaylist);
        }
        v.push(TrackInfo);
        return v;
    }
    let mut v = vec![Play, PlayNext, AddToQueue, AddToPlaylist];
    if playlist.is_some() {
        v.push(RemoveFromPlaylist);
    }
    v.push(Radio);
    if lib.album(t.album_id).is_some() {
        v.push(GoToAlbum);
    }
    if lib.artist(t.artist_id).is_some() {
        v.push(GoToArtist);
    }
    let pin = (crate::cache::offline::PinKind::Track, id);
    if offline.pinned(pin) {
        v.push(RemoveDownload);
    } else if !offline.has(id) {
        v.push(Download);
    }
    v.push(TrackInfo);
    v.push(Rate);
    v
}

pub fn track_menu(ui: &mut egui::Ui, ctx: &mut ViewCtx, id: Id, ids: &[Id], row: usize, playlist: Option<Id>) {
    let Some(t) = ctx.lib.track(id) else { return };
    let (album_id, artist_id, rating) = (t.album_id, t.artist_id, t.user_rating);
    let pin = (crate::cache::offline::PinKind::Track, id);
    ui.set_min_width(180.0);
    let mut sep_done = false;
    for e in track_menu_entries(ctx.lib, ctx.offline, id, playlist) {
        // A line before the navigation/download group and before the stars.
        if matches!(e, MenuEntry::GoToAlbum | MenuEntry::GoToArtist | MenuEntry::RemoveDownload | MenuEntry::Download) && !sep_done {
            ui.separator();
            sep_done = true;
        }
        let (label, action) = match e {
            MenuEntry::Play => ("Play", UiAction::Play(ids.to_vec(), row)),
            MenuEntry::PlayNext => ("Play next", UiAction::PlayNext(vec![id])),
            MenuEntry::AddToQueue => ("Add to queue", UiAction::AddToQueue(vec![id])),
            MenuEntry::AddToPlaylist => {
                ui.menu_button("Add to playlist", |ui| add_to_playlist_menu(ui, ctx, &[id], playlist));
                continue;
            }
            MenuEntry::RemoveFromPlaylist => match playlist {
                Some(pl) => ("Remove from this playlist", UiAction::RemoveFromPlaylist(pl, vec![row])),
                None => continue,
            },
            MenuEntry::Radio => ("Start track radio", UiAction::Radio(RadioSeed::Track(id))),
            MenuEntry::GoToAlbum => ("Go to album", UiAction::Navigate(Route::Album(album_id))),
            MenuEntry::GoToArtist => ("Go to artist", UiAction::Navigate(Route::Artist(artist_id))),
            MenuEntry::RemoveDownload => ("Remove download", UiAction::SetOffline(vec![pin], false)),
            MenuEntry::Download => ("Download", UiAction::SetOffline(vec![pin], true)),
            MenuEntry::TrackInfo => ("Track info…", UiAction::TrackInfo(id)),
            MenuEntry::Rate => {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Rate");
                    for star in 1..=5u8 {
                        let filled = rating >= (star * 2) as f32;
                        if icons::button(ui, if filled { Icon::StarFilled } else { Icon::Star }, 20.0, filled).clicked() {
                            let new = if filled && rating as u8 == star * 2 { 0 } else { star * 2 };
                            ctx.actions.push(UiAction::Rate(id, new));
                            ui.close();
                        }
                    }
                });
                continue;
            }
        };
        if ui.button(label).clicked() {
            ctx.actions.push(action);
            ui.close();
        }
    }
}

/// The label on a playlist's card: where it is, when that is not the Plex server.
pub fn playlist_badge(p: &Playlist) -> Option<&'static str> {
    if crate::ytm::catalog::is_yt(p.id) {
        Some("YouTube")
    } else {
        is_local(p.id).then_some(ON_THIS_DEVICE)
    }
}

#[derive(Clone, Copy)]
pub struct CardItem<'a> {
    /// A small label over the art's corner ("YouTube", "On this device").
    pub badge: Option<&'a str>,
    pub thumb: Option<&'a str>,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub seed: &'a str,
}

pub const CARD_W: f32 = 172.0;
pub const CARD_H: f32 = 226.0;

/// Draw one card at the cursor. Returns its response.
pub fn card(ui: &mut egui::Ui, art: &mut ArtCache, item: CardItem, round: bool, width: f32) -> egui::Response {
    let h = width + 54.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), Sense::click());
    let (fill, border) = if resp.hovered() { (theme::CARD_HOVER, theme::LINE_2) } else { (theme::CARD, theme::LINE) };
    ui.painter().rect(rect, 0.0, fill, egui::Stroke::new(1.0, border), egui::StrokeKind::Inside);
    let pad = 12.0;
    let art_rect = Rect::from_min_size(rect.min + egui::vec2(pad, pad), egui::vec2(width - 2.0 * pad, width - 2.0 * pad));
    art.paint(ui, art_rect, item.thumb, item.seed, if round { Shape::Circle } else { Shape::Rounded(theme::RADIUS_U8) });
    if let Some(badge) = item.badge {
        badge_chip(ui, art_rect.min + egui::vec2(6.0, 15.0), badge);
    }
    let tx = rect.left() + pad;
    let ty = art_rect.bottom() + 16.0;
    let align = if round { Align2::CENTER_CENTER } else { Align2::LEFT_CENTER };
    let x = if round { rect.center().x } else { tx };
    clipped(ui, egui::pos2(x, ty), item.title, 14.5, theme::TEXT, width - 2.0 * pad, align);
    clipped(ui, egui::pos2(x, ty + 19.0), item.subtitle, 12.5, theme::TEXT_DIM, width - 2.0 * pad, align);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Virtualised grid of cards. `on_click(i)` is called with the clicked index.
pub fn card_grid<'a>(
    ui: &mut egui::Ui,
    art: &mut ArtCache,
    n: usize,
    round: bool,
    salt: &str,
    item: impl Fn(usize) -> CardItem<'a>,
    on_click: impl FnMut(usize, &egui::Response),
) {
    card_grid_at(ui, art, n, round, salt, None, item, on_click);
}

/// [`card_grid`] that first scrolls so the row holding card `scroll_to` is at the top.
#[allow(clippy::too_many_arguments)]
pub fn card_grid_at<'a>(
    ui: &mut egui::Ui,
    art: &mut ArtCache,
    n: usize,
    round: bool,
    salt: &str,
    scroll_to: Option<usize>,
    item: impl Fn(usize) -> CardItem<'a>,
    mut on_click: impl FnMut(usize, &egui::Response),
) {
    if n == 0 {
        ui.label(RichText::new("Nothing here").color(theme::TEXT_DIM));
        return;
    }
    let (cols, w, row_h) = grid_metrics(ui, ui.available_width());
    let rows = n.div_ceil(cols);
    let mut area = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]);
    if let Some(i) = scroll_to {
        area = area.vertical_scroll_offset((i / cols) as f32 * (row_h + ui.spacing().item_spacing.y));
    }
    area.show_rows(ui, row_h, rows, |ui, range| {
        for r in range {
            grid_row(ui, art, n, round, cols, w, r, &item, &mut on_click);
        }
    });
}

const GRID_GAP: f32 = 14.0;

/// Columns, card width and row height for a card grid `avail` points wide.
fn grid_metrics(ui: &egui::Ui, avail: f32) -> (usize, f32, f32) {
    if layout::is_touch(ui.ctx()) {
        let (cols, w) = layout::grid_columns(avail);
        return (cols, w, w + 54.0 + GRID_GAP);
    }
    let cols = ((avail + GRID_GAP) / (CARD_W + GRID_GAP)).floor().max(1.0) as usize;
    let w = ((avail + GRID_GAP) / cols as f32 - GRID_GAP).max(120.0);
    (cols, w, w + 54.0 + GRID_GAP)
}

#[allow(clippy::too_many_arguments)]
fn grid_row<'a>(
    ui: &mut egui::Ui,
    art: &mut ArtCache,
    n: usize,
    round: bool,
    cols: usize,
    w: f32,
    r: usize,
    item: &impl Fn(usize) -> CardItem<'a>,
    on_click: &mut impl FnMut(usize, &egui::Response),
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GRID_GAP;
        for c in 0..cols {
            let i = r * cols + c;
            if i >= n {
                break;
            }
            let resp = card(ui, art, item(i), round, w);
            on_click(i, &resp);
        }
    });
    ui.add_space(GRID_GAP - ui.spacing().item_spacing.y);
}

/// Card grid without its own scroll area, for pages that already scroll (all rows are drawn).
pub fn card_grid_inline<'a>(
    ui: &mut egui::Ui,
    art: &mut ArtCache,
    n: usize,
    round: bool,
    item: impl Fn(usize) -> CardItem<'a>,
    mut on_click: impl FnMut(usize, &egui::Response),
) {
    if n == 0 {
        ui.label(RichText::new("Nothing here").color(theme::TEXT_DIM));
        return;
    }
    let (cols, w, _) = grid_metrics(ui, ui.available_width());
    for r in 0..n.div_ceil(cols) {
        grid_row(ui, art, n, round, cols, w, r, &item, &mut on_click);
    }
}

/// Horizontal strip of cards (Home rows), not virtualised (short).
///
/// On a touch screen a row would take every drag that starts on it, so a page made of rows
/// (Home) could only be scrolled up and down from the gaps between them. Here the page gets
/// the drag first, and the row takes it over only once the finger clearly moves sideways
/// ([`swipe_axis`]).
pub fn card_row<'a>(
    ui: &mut egui::Ui,
    art: &mut ArtCache,
    n: usize,
    round: bool,
    salt: &str,
    item: impl Fn(usize) -> CardItem<'a>,
    mut on_click: impl FnMut(usize, &egui::Response),
) {
    let touch_drag = ui.input(|i| i.has_touch_screen());
    let row_drag_id = ui.make_persistent_id(egui::IdSalt::new(salt)).with("area");
    let mut area = egui::ScrollArea::horizontal().id_salt(salt).auto_shrink([false, true]);
    // Also on the frame the finger lifts: the row's drag-to-scroll turns the release velocity
    // into a fling then, and without it the row stopped dead.
    let row_has_finger = ui.ctx().dragged_id() == Some(row_drag_id) || ui.ctx().drag_stopped_id() == Some(row_drag_id);
    if touch_drag && !row_has_finger {
        area = area.scroll_source(egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() });
    }
    let out = area.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            // Touch: narrower cards, so the next one peeks in and invites a swipe.
            let w = if layout::is_touch(ui.ctx()) { layout::MIN_CARD_W } else { 160.0 };
            for i in 0..n {
                let resp = card(ui, art, item(i), round, w);
                on_click(i, &resp);
            }
        });
    });
    debug_assert_eq!(out.id.with("area"), row_drag_id);
    // `inner_rect` reaches down to the bottom of the page; the row is only as tall as its cards.
    let row_rect = out.inner_rect.intersect(egui::Rect::from_min_size(out.inner_rect.min, out.content_size));
    if touch_drag && !row_has_finger && swipe_axis(ui.ctx(), row_rect) == Some(SwipeAxis::Sideways) {
        // From the next frame the row's own drag-to-scroll (with its fling) has the finger.
        ui.ctx().set_dragged_id(row_drag_id);
        ui.ctx().request_repaint();
    }
}

/// Which way a touch drag goes, decided once per gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeAxis {
    Sideways,
    UpDown,
}

/// Movement before a touch drag's direction is decided, in points.
const SWIPE_SLOP: f32 = 10.0;

/// The direction of the touch drag in progress if it started inside `rect`: `None` while the
/// finger is up or has not moved [`SWIPE_SLOP`] yet. Once decided it stays decided until the
/// finger lifts, so a scroll that drifts sideways does not jump to a row halfway through.
pub fn swipe_axis(ctx: &egui::Context, rect: egui::Rect) -> Option<SwipeAxis> {
    let (down, origin, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.latest_pos()));
    let key = egui::Id::unique("plexdio-swipe-axis");
    let (Some(origin), Some(pos), true) = (origin, pos, down) else {
        ctx.data_mut(|d| d.remove::<(egui::Pos2, SwipeAxis)>(key));
        return None;
    };
    if !rect.contains(origin) {
        return None;
    }
    let decided = ctx.data(|d| d.get_temp::<(egui::Pos2, SwipeAxis)>(key)).filter(|(o, _)| *o == origin);
    if let Some((_, axis)) = decided {
        return Some(axis);
    }
    let d = pos - origin;
    if d.length() < SWIPE_SLOP {
        return None;
    }
    let axis = if d.x.abs() > d.y.abs() { SwipeAxis::Sideways } else { SwipeAxis::UpDown };
    ctx.data_mut(|data| data.insert_temp(key, (origin, axis)));
    Some(axis)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses at (50, 50), moves by each step, and returns the axis after every frame.
    fn swipe(steps: &[(f32, f32)], row: egui::Rect) -> Vec<Option<SwipeAxis>> {
        let ctx = egui::Context::default();
        let mut pos = egui::pos2(50.0, 50.0);
        let mut seen = Vec::new();
        let frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput { events, ..Default::default() };
            let mut axis = None;
            ctx.run_ui(raw, |ui| axis = swipe_axis(ui.ctx(), row)).textures_delta.clear();
            axis
        };
        frame(vec![egui::Event::PointerMoved(pos)]);
        let press = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
        seen.push(frame(vec![press]));
        for (dx, dy) in steps {
            pos += egui::vec2(*dx, *dy);
            seen.push(frame(vec![egui::Event::PointerMoved(pos)]));
        }
        seen
    }

    #[test]
    fn a_swipe_is_sideways_or_up_down_once_it_moved() {
        let row = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 100.0));
        // Under the slop nothing is decided; then the dominant direction wins.
        assert_eq!(swipe(&[(4.0, 1.0), (12.0, 3.0)], row), vec![None, None, Some(SwipeAxis::Sideways)]);
        assert_eq!(swipe(&[(2.0, 14.0)], row), vec![None, Some(SwipeAxis::UpDown)]);
        // A page scroll that later drifts sideways stays a page scroll.
        assert_eq!(swipe(&[(0.0, 15.0), (60.0, 0.0)], row), vec![None, Some(SwipeAxis::UpDown), Some(SwipeAxis::UpDown)]);
        // A drag that started outside the row is none of its business.
        let elsewhere = egui::Rect::from_min_size(egui::pos2(0.0, 200.0), egui::vec2(400.0, 100.0));
        assert_eq!(swipe(&[(30.0, 0.0)], elsewhere), vec![None, None]);
    }

    #[test]
    fn click_toggle_and_range_select() {
        let ids = [10, 11, 12, 13, 14];
        let mut s = Selection::default();
        s.click("t", 1, &ids, false, false, None);
        assert_eq!(s.ids, vec![11]);
        // Ctrl adds and removes single rows.
        s.click("t", 3, &ids, true, false, None);
        assert_eq!(s.ids, vec![11, 13]);
        s.click("t", 1, &ids, true, false, None);
        assert_eq!(s.ids, vec![13]);
        // Shift selects from the anchor (the last clicked row, 1) to here.
        s.click("t", 0, &ids, false, true, None);
        assert_eq!(s.ids, vec![10, 11]);
        s.click("t", 3, &ids, false, true, None);
        assert_eq!(s.ids, vec![11, 12, 13]);
        // A plain click starts over; a click in another list replaces the selection.
        s.click("t", 4, &ids, false, false, None);
        assert_eq!(s.ids, vec![14]);
        s.click("other", 0, &ids, true, false, Some(7));
        assert_eq!((s.list.as_str(), s.ids.clone(), s.playlist), ("other", vec![10], Some(7)));
    }

    #[test]
    fn selection_is_dropped_when_the_list_changes() {
        let ids = [10, 11, 12];
        let mut s = Selection::default();
        s.select_all("t", &ids, None);
        assert!(s.is_multi());
        s.validate("t", &ids);
        assert_eq!(s.rows.len(), 3);
        // Another list's contents don't matter.
        s.validate("u", &[1]);
        assert_eq!(s.rows.len(), 3);
        // Re-sorted: same length, different order.
        s.validate("t", &[12, 11, 10]);
        assert!(s.rows.is_empty());
        s.select_all("t", &ids, None);
        s.validate("t", &[10, 11]);
        assert!(s.rows.is_empty(), "shorter list clears the selection");
    }
}
