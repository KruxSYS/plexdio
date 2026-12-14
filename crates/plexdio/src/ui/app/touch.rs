//! The touch shell (Android always, `--touch` on the desktop): system bars instead of the title
//! bar, a bottom navigation bar (a rail when wide or short), a mini player above it that opens a
//! full-screen Now Playing sheet, Queue and Lyrics as full-screen sheets, and Back closing the
//! most specific thing first ([`layout::back_step`]). Pages, dialogs and menus are the desktop
//! ones, laid out for fingers by the views themselves.

use super::{route_category, BarCmd, PlexdioApp, Screen};
use crate::audio::engine::PlayState;
use crate::config::RepeatMode;
use crate::ui::icons::{self, Icon};
use crate::ui::layout::{self, BackState, BackStep};
use crate::ui::theme;
use crate::ui::views::common::{fmt_duration, LibTab, Route, TouchView};
use egui::{Align2, FontId, Rect, RichText, Sense};

#[derive(Default)]
pub struct TouchState {
    /// Shared with the views: the ⋮ sheet and playlist Edit mode.
    pub view: TouchView,
    /// The Now Playing sheet is open.
    pub sheet: bool,
    /// How far the sheet has been pulled down (swipe down to close).
    sheet_drag: f32,
    /// The last Back handled: when, from where, and whether the other source's echo of the same
    /// press is still expected (Android delivers one press twice: as a winit key event and as the
    /// activity's back callback, in either order).
    last_back: f64,
    back_source: Option<BackSource>,
    back_echo: bool,
    /// The visualiser (or Ride) was opened from the sheet: Back returns to the sheet.
    sheet_return: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BackSource {
    Key,
    Platform,
}

/// How long after a press the other source's report of it may still arrive.
const BACK_ECHO_WINDOW: f64 = 1.0;

/// A Back press reported by the platform (Android's back callback), handled on the next frame.
static PLATFORM_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Report a Back press from outside egui (Android) and wake the UI.
pub fn platform_back() {
    PLATFORM_BACK.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::ui::runner::wake();
}

/// Extra actions of the touch player controls, on top of the desktop bar's [`BarCmd`]s.
enum SheetCmd {
    Bar(BarCmd),
    Open,
    Close,
    Ride,
}

impl PlexdioApp {
    pub(super) fn is_touch(&self) -> bool {
        self.opts.layout == layout::LayoutMode::Touch
    }

    pub(super) fn touch_ui(&mut self, ui: &mut egui::Ui) {
        let ins = layout::insets(ui.ctx());
        self.touch_back_input(ui);
        // System bars and the keyboard cover these strips; keep content out from under them.
        if ins.top > 0.0 {
            egui::Panel::top("touch_inset_top").exact_size(ins.top).frame(egui::Frame::new().fill(theme::SIDEBAR)).show(ui, |_| {});
        }
        if ins.bottom > 0.0 {
            egui::Panel::bottom("touch_inset_bottom").exact_size(ins.bottom).frame(egui::Frame::new().fill(theme::SIDEBAR)).show(ui, |_| {});
        }
        if ins.left > 0.0 {
            egui::Panel::left("touch_inset_left").exact_size(ins.left).frame(egui::Frame::new().fill(theme::SIDEBAR)).show(ui, |_| {});
        }
        if ins.right > 0.0 {
            egui::Panel::right("touch_inset_right").exact_size(ins.right).frame(egui::Frame::new().fill(theme::SIDEBAR)).show(ui, |_| {});
        }
        match self.screen.clone() {
            Screen::Busy(text) => crate::ui::views::login::busy_screen(ui, &text),
            Screen::Login => self.login_screen(ui),
            Screen::ServerSelect => self.server_screen(ui),
            Screen::Main => self.touch_main(ui),
        }
        if cfg!(debug_assertions) && std::env::var_os("PLEXDIO_TOUCH_AUDIT").is_some() {
            audit_overlay(ui.ctx());
        }
    }

    fn touch_main(&mut self, ui: &mut egui::Ui) {
        if self.np.ride.on && self.route != Route::NowPlaying {
            self.toggle_ride();
        }
        if self.mixes_dirty && self.route == Route::Home {
            self.refresh_mixes();
        }
        // Full-screen pages first: the visualiser page, the Queue/Lyrics sheets, the player sheet.
        if self.route == Route::NowPlaying {
            egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| self.now_playing_view(ui));
            self.dialogs(&ui.ctx().clone());
            self.draw_toast(ui.ctx());
            return;
        }
        if self.lyrics_open || self.queue_open {
            if self.lyrics_open {
                self.ensure_lyrics();
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BAR).inner_margin(egui::Margin::symmetric(12, 8)))
                .show(ui, |ui| if self.lyrics_open { self.lyrics_panel(ui) } else { self.queue_panel(ui) });
            self.draw_toast(ui.ctx());
            return;
        }
        if self.touch.sheet && self.playback.track.is_some() {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG)).show(ui, |ui| self.player_sheet(ui));
            self.dialogs(&ui.ctx().clone());
            self.draw_toast(ui.ctx());
            return;
        }
        self.touch.sheet = false;
        let screen = ui.max_rect();
        let rail = layout::use_rail(screen.width(), screen.height());
        // The rail (first, so it runs the full height) or the bottom bar; the mini player sits
        // above the bottom bar, or under the content next to the rail.
        if rail {
            egui::Panel::left("touch_rail")
                .exact_size(layout::RAIL_W)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::SIDEBAR))
                .show(ui, |ui| self.touch_nav(ui, true));
        } else {
            egui::Panel::bottom("touch_nav")
                .exact_size(layout::NAV_H)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::SIDEBAR))
                .show(ui, |ui| self.touch_nav(ui, false));
        }
        if self.playback.track.is_some() {
            egui::Panel::bottom("touch_mini")
                .exact_size(layout::MINI_H)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::BAR))
                .show(ui, |ui| self.mini_bar(ui));
        }
        egui::Panel::top("touch_topbar")
            .exact_size(layout::TOPBAR_H)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(4, 4)))
            .show(ui, |ui| self.top_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin { left: 16, right: 16, top: 0, bottom: 4 }))
            .show(ui, |ui| {
                // Short screens (a phone in landscape) switch libraries from Settings → Account.
                if matches!(self.route, Route::Library(_)) && ui.available_height() >= 480.0 {
                    self.library_switcher(ui);
                }
                self.content(ui);
            });
        self.dialogs(&ui.ctx().clone());
        self.draw_toast(ui.ctx());
        self.maybe_search_server(ui.ctx().input(|i| i.time));
    }

    /// Back button (pages with history) or the brand, and the page kind.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            if !self.history.is_empty() {
                if icons::button(ui, Icon::Back, 24.0, false).clicked() {
                    self.back();
                }
            } else {
                ui.add_space(12.0);
                let (mark, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::hover());
                crate::ui::brand::plexdio_mark(ui.painter(), mark);
            }
            let title = match &self.route {
                Route::Home => "Plexdio",
                Route::Search => "Search",
                Route::Library(_) => "Library",
                Route::Playlists => "Playlists",
                Route::Artist(_) => "Artist",
                Route::Album(_) => "Album",
                Route::Playlist(_) => "Playlist",
                Route::Genre(_) => "Genre",
                Route::Mix(_) => "Mix",
                Route::Radio => "Radio",
                Route::NowPlaying => "Now playing",
                Route::Settings => "Settings",
                Route::YouTube(_) => "YouTube Music",
            };
            ui.label(RichText::new(title).size(18.0).strong());
        });
    }

    /// Bottom navigation (or the rail): Home, Search, Library, Playlists, Settings.
    fn touch_nav(&mut self, ui: &mut egui::Ui, rail: bool) {
        let mut items = vec![
            (Route::Home, Icon::Home, "Home"),
            (Route::Search, Icon::Search, "Search"),
            (Route::Library(LibTab::Albums), Icon::Library, "Library"),
            (Route::Playlists, Icon::Playlist, "Playlists"),
            (Route::Settings, Icon::Settings, "Settings"),
        ];
        if self.ytm.enabled() {
            // Before Settings; a short label so six fit on a phone.
            items.insert(4, (Route::YouTube(crate::ui::views::common::YtTab::Home), Icon::Stream, "YouTube"));
        }
        let area = ui.max_rect();
        let n = items.len() as f32;
        let cat = route_category(&self.route);
        let mut go = None;
        for (i, (target, icon, label)) in items.into_iter().enumerate() {
            let rect = if rail {
                let h = ((area.height() - 16.0) / n).clamp(layout::MIN_TARGET, 72.0);
                Rect::from_min_size(egui::pos2(area.left(), area.top() + 8.0 + i as f32 * h), egui::vec2(area.width(), h))
            } else {
                let w = area.width() / n;
                Rect::from_min_size(egui::pos2(area.left() + i as f32 * w, area.top()), egui::vec2(w, area.height()))
            };
            let resp = ui.interact(rect, ui.scope_id().with(("touch-nav", i)), Sense::click());
            let on = route_category(&target) == cat;
            let color = if on { theme::ACCENT } else { theme::TEXT_DIM };
            if on {
                // A short cyan bar over the icon, the selection marker of this layout.
                let bar = Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 3.0), egui::vec2(28.0, 3.0));
                ui.painter().rect_filled(bar, 0.0, theme::ACCENT);
            } else if resp.is_pointer_button_down_on() {
                ui.painter().rect_filled(rect.shrink(4.0), theme::RADIUS, theme::CARD_HOVER);
            }
            let icon_rect = Rect::from_center_size(egui::pos2(rect.center().x, rect.center().y - 9.0), egui::vec2(24.0, 24.0));
            icons::paint(ui.painter(), icon_rect, icon, color);
            ui.painter().text(egui::pos2(rect.center().x, rect.center().y + 15.0), Align2::CENTER_CENTER, label, FontId::proportional(12.0), color);
            if target == Route::Settings && self.updates.found.is_some() {
                ui.painter().rect_filled(Rect::from_center_size(icon_rect.right_top(), egui::vec2(7.0, 7.0)), 0.0, theme::ACCENT);
            }
            if resp.clicked() {
                go = Some(target);
            }
        }
        if let Some(r) = go {
            // Like the sidebar: a fresh history, the library tab kept.
            let r = match (&r, &self.route) {
                (Route::Library(_), Route::Library(t)) => Route::Library(*t),
                (Route::YouTube(_), Route::YouTube(t)) => Route::YouTube(*t),
                _ => r,
            };
            self.history.clear();
            self.selection.clear();
            self.touch.view = TouchView::default();
            self.route = r;
            if self.route == Route::Search {
                self.search.focus = true;
            }
        }
    }

    /// The server/library switcher, at the top of Library (the sidebar has it on the desktop).
    fn library_switcher(&mut self, ui: &mut egui::Ui) {
        let lib = self.section.as_ref().and_then(|s| s.title.clone()).unwrap_or_else(|| "No library".into());
        let (status, status_color) = self.sync_status_text();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), Sense::click());
        let fill = if resp.is_pointer_button_down_on() { theme::CARD_HOVER } else { theme::CARD };
        ui.painter().rect(rect, theme::RADIUS, fill, egui::Stroke::new(1.0, theme::LINE_2), egui::StrokeKind::Inside);
        let tile = Rect::from_center_size(egui::pos2(rect.left() + 28.0, rect.center().y), egui::vec2(36.0, 36.0));
        ui.painter().rect(tile, theme::RADIUS, theme::ACCENT_DIM, egui::Stroke::new(1.0, theme::LINE_2), egui::StrokeKind::Inside);
        icons::paint(ui.painter(), tile.shrink(8.0), Icon::Library, theme::ACCENT);
        let x = tile.right() + 12.0;
        let w = rect.right() - 40.0 - x;
        let server = if self.server_label.is_empty() { String::new() } else { format!("{} · ", self.server_label) };
        crate::ui::views::common::clipped(ui, egui::pos2(x, rect.center().y - 9.0), &lib, 15.0, theme::TEXT, w, Align2::LEFT_CENTER);
        crate::ui::views::common::clipped(ui, egui::pos2(x, rect.center().y + 11.0), &format!("{server}{status}"), 12.5, status_color, w, Align2::LEFT_CENTER);
        icons::paint(ui.painter(), Rect::from_center_size(egui::pos2(rect.right() - 20.0, rect.center().y), egui::vec2(16.0, 16.0)), Icon::Down, theme::TEXT_DIM);
        if resp.clicked() {
            self.auto_select = false;
            if self.offline {
                self.reconnect();
            } else {
                self.screen = Screen::ServerSelect;
            }
        }
        ui.add_space(8.0);
    }

    /// Mini player above the navigation: art, title/artist, play/pause and next. Tapping it
    /// opens the Now Playing sheet.
    fn mini_bar(&mut self, ui: &mut egui::Ui) {
        let st = self.playback.clone();
        let Some(track) = st.track.clone() else { return };
        let bar = ui.max_rect();
        let mut cmds = Vec::new();
        // The whole bar opens the sheet; the buttons on top of it win their taps.
        let open = ui.interact(bar, ui.scope_id().with("mini-open"), Sense::click());
        if open.clicked() {
            cmds.push(SheetCmd::Open);
        }
        let dur = track.duration_ms.max(st.duration_ms).max(1);
        let done = (st.position_ms as f32 / dur as f32).clamp(0.0, 1.0);
        ui.painter().rect_filled(Rect::from_min_size(bar.left_top(), egui::vec2(bar.width() * done, 2.0)), 0.0, theme::ACCENT);
        let art = Rect::from_min_size(egui::pos2(bar.left() + 8.0, bar.center().y - 24.0), egui::vec2(48.0, 48.0));
        let thumb = self.library.as_ref().and_then(|l| l.track(track.id)).and_then(|t| t.thumb.clone());
        self.art.paint(ui, art, thumb.as_deref(), &track.album, crate::ui::art::Shape::Rounded(theme::RADIUS_U8));
        let buttons_w = 2.0 * layout::MIN_TARGET + 8.0;
        let x = art.right() + 12.0;
        let w = (bar.right() - buttons_w - x - 4.0).max(20.0);
        crate::ui::views::common::clipped(ui, egui::pos2(x, bar.center().y - 9.0), &track.title, 15.0, theme::TEXT, w, Align2::LEFT_CENTER);
        crate::ui::views::common::clipped(ui, egui::pos2(x, bar.center().y + 11.0), &track.artist, 12.5, theme::TEXT_DIM, w, Align2::LEFT_CENTER);
        let right = Rect::from_min_max(egui::pos2(bar.right() - buttons_w, bar.top()), bar.right_bottom());
        ui.scope_builder(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if icons::button(ui, Icon::Next, 22.0, false).clicked() {
                cmds.push(SheetCmd::Bar(BarCmd::Next));
            }
            let playing = st.state == PlayState::Playing;
            if icons::button(ui, if playing { Icon::Pause } else { Icon::Play }, 26.0, false).clicked() {
                cmds.push(SheetCmd::Bar(BarCmd::Toggle));
            }
        });
        self.sheet_cmds(ui, &st, track.id, cmds);
        if st.state == PlayState::Playing {
            // The bar's progress line moves a pixel or two a second: repaint as the next
            // second starts, not four times a second (each frame is a full software render).
            ui.ctx().request_repaint_after(next_second(st.position_ms));
        }
    }

    /// The full-screen Now Playing sheet: large art, title, seek bar, transport, and the way to
    /// the queue, lyrics, visualiser, Ride and casting. Swipe down or Back closes it.
    fn player_sheet(&mut self, ui: &mut egui::Ui) {
        let st = self.playback.clone();
        let Some(track) = st.track.clone() else { return };
        let full = ui.max_rect();
        let mut cmds = Vec::new();
        // Pulling the sheet down (anywhere off the controls) closes it.
        let pull = ui.interact(full, ui.scope_id().with("sheet-pull"), Sense::drag());
        if pull.dragged() {
            self.touch.sheet_drag = (self.touch.sheet_drag + pull.drag_delta().y).max(0.0);
        } else if pull.drag_stopped() {
            if self.touch.sheet_drag > 120.0 {
                cmds.push(SheetCmd::Close);
            }
            self.touch.sheet_drag = 0.0;
        }
        ui.add_space(self.touch.sheet_drag);
        let landscape = full.width() > full.height();
        ui.horizontal(|ui| {
            if icons::button(ui, Icon::Down, 24.0, false).clicked() {
                cmds.push(SheetCmd::Close);
            }
            ui.label(RichText::new("Now playing").size(16.0).strong());
        });
        let lib_track = self.library.as_ref().and_then(|l| l.track(track.id)).cloned();
        let thumb = lib_track.as_ref().and_then(|t| t.thumb.clone());
        let rating = lib_track.as_ref().map_or(0u8, |t| t.user_rating.clamp(0.0, 10.0).round() as u8);
        let side = if landscape {
            (full.height() - 90.0).clamp(120.0, 420.0)
        } else {
            (full.width() - 48.0).min(full.height() * 0.42).clamp(120.0, 480.0)
        };
        let controls = |app: &mut PlexdioApp, ui: &mut egui::Ui, cmds: &mut Vec<SheetCmd>| {
            ui.add(egui::Label::new(RichText::new(&track.title).size(22.0).strong()).truncate());
            ui.add(egui::Label::new(RichText::new(format!("{} — {}", track.artist, track.album)).color(theme::TEXT_DIM)).truncate());
            ui.add_space(4.0);
            // Rating: five stars (Plex ratings are two points per star).
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for star in 1..=5u8 {
                    let filled = rating >= star * 2;
                    if icons::button(ui, if filled { Icon::StarFilled } else { Icon::Star }, 22.0, filled).clicked() {
                        cmds.push(SheetCmd::Bar(BarCmd::Rate(if rating == star * 2 { 0 } else { star * 2 })));
                    }
                }
            });
            // Seek bar across the width, times under it.
            let dur_ms = track.duration_ms.max(st.duration_ms);
            let dur = dur_ms as f64 / 1000.0;
            let mut pos = (st.position_ms as f64 / 1000.0).clamp(0.0, dur.max(0.1));
            ui.spacing_mut().slider_width = ui.available_width().max(40.0);
            let resp = ui.add_enabled(dur > 0.5, egui::Slider::new(&mut pos, 0.0..=dur.max(0.1)).show_value(false).trailing_fill(true));
            if resp.changed() {
                cmds.push(SheetCmd::Bar(BarCmd::Seek((pos * 1000.0) as u64)));
            }
            // Elapsed on the left, duration on the right (one text line tall).
            let (times, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), Sense::hover());
            let font = FontId::proportional(12.5);
            ui.painter().text(times.left_center(), Align2::LEFT_CENTER, fmt_duration(st.position_ms), font.clone(), theme::TEXT_DIM);
            ui.painter().text(times.right_center(), Align2::RIGHT_CENTER, fmt_duration(dur_ms), font, theme::TEXT_DIM);
            // Transport: shuffle, previous, play/pause, next, repeat, centred.
            let transport_w = 4.0 * layout::MIN_TARGET + 72.0 + 4.0 * 12.0;
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 72.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.add_space(((ui.available_width() - transport_w) / 2.0).max(0.0));
                if icons::button(ui, Icon::Shuffle, 22.0, st.shuffle).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Shuffle(!st.shuffle)));
                }
                if icons::button(ui, Icon::Prev, 28.0, false).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Prev));
                }
                let playing = st.state == PlayState::Playing;
                if icons::round_button(ui, if playing { Icon::Pause } else { Icon::Play }, 72.0).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Toggle));
                }
                if icons::button(ui, Icon::Next, 28.0, false).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Next));
                }
                let icon = if st.repeat == RepeatMode::One { Icon::RepeatOne } else { Icon::Repeat };
                if icons::button(ui, icon, 22.0, st.repeat != RepeatMode::Off).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Repeat));
                }
            });
            ui.add_space(6.0);
            // Queue, lyrics, visualiser, Ride, cast: icons over short labels.
            ui.horizontal(|ui| {
                let n = 5.0;
                let w = (ui.available_width() / n).max(layout::MIN_TARGET);
                ui.spacing_mut().item_spacing.x = 0.0;
                let item = |ui: &mut egui::Ui, icon: Icon, label: &str, on: bool| -> egui::Response {
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 56.0), Sense::click());
                    let color = if on { theme::ACCENT } else if resp.is_pointer_button_down_on() { theme::TEXT } else { theme::TEXT_DIM };
                    icons::paint(ui.painter(), Rect::from_center_size(rect.center() - egui::vec2(0.0, 9.0), egui::vec2(22.0, 22.0)), icon, color);
                    ui.painter().text(rect.center() + egui::vec2(0.0, 15.0), Align2::CENTER_CENTER, label, FontId::proportional(12.0), color);
                    resp
                };
                if item(ui, Icon::Queue, "Queue", false).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Queue));
                }
                if item(ui, Icon::Lyrics, "Lyrics", false).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::Lyrics));
                }
                if item(ui, Icon::Visualiser, "Visualiser", false).clicked() {
                    cmds.push(SheetCmd::Bar(BarCmd::NowPlaying));
                }
                if item(ui, Icon::Play, "Ride", false).clicked() {
                    cmds.push(SheetCmd::Ride);
                }
                let cast = item(ui, Icon::Cast, "Cast", app.cast.is_some());
                if cast.clicked() && app.cast_players.is_none() {
                    app.find_cast_players();
                }
                egui::Popup::menu(&cast).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| app.cast_menu(ui));
            });
            // Volume: on phones the hardware keys do this.
            if !cfg!(target_os = "android") {
                ui.horizontal(|ui| {
                    if icons::button(ui, if st.muted { Icon::Mute } else { Icon::Volume }, 22.0, false).clicked() {
                        cmds.push(SheetCmd::Bar(BarCmd::Mute(!st.muted)));
                    }
                    let mut vol = st.volume as f64;
                    ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(40.0);
                    if ui.add(egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false)).changed() {
                        cmds.push(SheetCmd::Bar(BarCmd::Volume(vol as f32)));
                    }
                });
            }
        };
        let paint_art = |app: &mut PlexdioApp, ui: &mut egui::Ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), Sense::hover());
            app.art.paint(ui, rect, thumb.as_deref(), &track.album, crate::ui::art::Shape::Rounded(theme::RADIUS_U8));
        };
        if landscape {
            // Art on the left; the controls beside it, scrolling on short screens.
            let below = ui.available_rect_before_wrap();
            let art = Rect::from_min_size(below.min + egui::vec2(16.0, 0.0), egui::vec2(side, side));
            ui.scope_builder(egui::UiBuilder::new().max_rect(art), |ui| paint_art(self, ui));
            let right = Rect::from_min_max(egui::pos2(art.right() + 24.0, below.top()), egui::pos2((below.right() - 16.0).min(art.right() + 24.0 + 560.0), below.bottom()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                egui::ScrollArea::vertical().id_salt("sheet-controls").auto_shrink([false, false]).show(ui, |ui| controls(self, ui, &mut cmds));
            });
        } else {
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                paint_art(self, ui);
            });
            ui.add_space(12.0);
            egui::Frame::new().inner_margin(egui::Margin::symmetric(20, 0)).show(ui, |ui| controls(self, ui, &mut cmds));
        }
        self.sheet_cmds(ui, &st, track.id, cmds);
        if st.state == PlayState::Playing || self.touch.sheet_drag > 0.0 {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn sheet_cmds(&mut self, ui: &mut egui::Ui, st: &crate::audio::engine::PlaybackStatus, track: crate::library_model::Id, cmds: Vec<SheetCmd>) {
        let mut bar = Vec::new();
        let from_sheet = self.touch.sheet;
        for c in cmds {
            match c {
                SheetCmd::Bar(BarCmd::NowPlaying) => {
                    self.touch.sheet_return = from_sheet;
                    bar.push(BarCmd::NowPlaying);
                }
                SheetCmd::Bar(b) => bar.push(b),
                SheetCmd::Open => self.touch.sheet = true,
                SheetCmd::Close => self.touch.sheet = false,
                SheetCmd::Ride => {
                    self.navigate(Route::NowPlaying);
                    self.touch.sheet_return = from_sheet;
                    if !self.np.ride.on {
                        self.toggle_ride();
                    }
                }
            }
        }
        if !bar.is_empty() {
            self.apply_bar_cmds(ui, st, track, bar);
        }
    }

    /// Back (Android's button or gesture, the BrowserBack key, the mouse's back button).
    fn touch_back_input(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        // Esc is Back too (desktop `--touch`, hardware keyboards), unless a text field has it.
        let typing = ui.ctx().egui_wants_keyboard_input();
        let key = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack))
            | (!typing && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
            | ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1));
        let platform = PLATFORM_BACK.swap(false, std::sync::atomic::Ordering::SeqCst);
        if !(key || platform) {
            return;
        }
        let source = if key { BackSource::Key } else { BackSource::Platform };
        log::debug!("back input: {source:?} t={now:.3} last={:.3}", self.touch.last_back);
        // The key event and the platform callback report the same press; whichever comes second
        // is its echo. A press from the same source is always a new one.
        if self.touch.back_echo
            && self.touch.back_source != Some(source)
            && now - self.touch.last_back < BACK_ECHO_WINDOW
        {
            self.touch.back_echo = false;
            return;
        }
        self.touch.last_back = now;
        self.touch.back_source = Some(source);
        self.touch.back_echo = true;
        self.touch_back();
    }

    /// One Back: close the most specific thing that is open.
    pub(super) fn touch_back(&mut self) -> BackStep {
        let riding = self.np.ride.on && self.route == Route::NowPlaying;
        let state = BackState {
            menu: self.touch.view.sheet.is_some(),
            dialog: self.dialog.is_some(),
            panel: self.queue_open || self.lyrics_open,
            riding,
            ride_paused: self.playback.state != PlayState::Playing,
            sheet: self.touch.sheet || self.route == Route::NowPlaying,
            mode: self.selection.mode || self.selection.is_multi() || self.touch.view.edit.is_some(),
            history: !self.history.is_empty(),
        };
        let step = layout::back_step(state);
        log::debug!("back: {step:?}");
        match step {
            BackStep::CloseMenu => self.touch.view.sheet = None,
            BackStep::CloseDialog => self.dialog = None,
            BackStep::ClosePanel => {
                self.queue_open = false;
                self.lyrics_open = false;
            }
            BackStep::PauseRide => self.toggle_playback(),
            BackStep::LeaveRide => self.toggle_ride(),
            BackStep::CloseSheet => {
                if self.route == Route::NowPlaying {
                    self.back();
                    self.touch.sheet = std::mem::take(&mut self.touch.sheet_return);
                } else {
                    self.touch.sheet = false;
                }
            }
            BackStep::ExitMode => {
                self.selection.clear();
                self.touch.view.edit = None;
            }
            BackStep::PopRoute => self.back(),
            BackStep::Background => {
                #[cfg(target_os = "android")]
                crate::platform::android::move_task_to_back();
            }
        }
        step
    }
}

/// Debug builds with `PLEXDIO_TOUCH_AUDIT=1`: outline every target under 48 dp (from the last
/// frame) in red and log them when the set changes.
fn audit_overlay(ctx: &egui::Context) {
    let small = layout::audit_targets(ctx);
    let id = egui::Id::unique("touch-audit-count");
    let last: usize = ctx.data(|d| d.get_temp(id)).unwrap_or(usize::MAX);
    if last != small.len() {
        ctx.data_mut(|d| d.insert_temp(id, small.len()));
        for s in &small {
            log::warn!("touch audit: {:.0}x{:.0} target at ({:.0},{:.0})", s.rect.width(), s.rect.height(), s.rect.left(), s.rect.top());
        }
    }
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("touch-audit")));
    for s in &small {
        painter.rect_stroke(s.rect, 0.0, egui::Stroke::new(2.0, theme::ERROR), egui::StrokeKind::Inside);
    }
}

/// How long until the playback position reaches its next whole second (a little after it).
fn next_second(position_ms: u64) -> std::time::Duration {
    std::time::Duration::from_millis(1000 - position_ms % 1000 + 20)
}

#[cfg(test)]
mod repaint_tests {
    use super::next_second;

    #[test]
    fn the_mini_bar_repaints_once_a_second_on_the_second() {
        assert_eq!(next_second(0).as_millis(), 1020);
        assert_eq!(next_second(12_250).as_millis(), 770);
        assert_eq!(next_second(999).as_millis(), 21);
    }
}
