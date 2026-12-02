//! Layout mode (desktop or touch) and the pure rules of the touch layout: breakpoints, grid
//! columns, long press, the order Back closes things in, Ride steering by touch, and the 48 dp
//! hit-target audit. The mode only changes layout; views share their data and logic.

use egui::{Context, Rect};

/// Which shell the app draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutMode {
    /// Title bar, sidebar, bottom player bar; hover, right-click and drag.
    #[default]
    Desktop,
    /// Bottom navigation (or a rail), mini player and Now Playing sheet, finger-sized targets.
    Touch,
}

impl LayoutMode {
    /// Android is always touch. On the desktop `--touch` or `PLEXDIO_TOUCH=1` (any value but
    /// empty or `0`) forces it, for testing the phone layout in a window.
    pub fn select(android: bool, args: &[String], env_touch: Option<&str>) -> LayoutMode {
        let env = env_touch.is_some_and(|v| !v.is_empty() && v != "0");
        if android || env || args.iter().any(|a| a == "--touch") {
            LayoutMode::Touch
        } else {
            LayoutMode::Desktop
        }
    }

    /// The mode of this process (command line and environment).
    pub fn from_env() -> LayoutMode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        LayoutMode::select(cfg!(target_os = "android"), &args, std::env::var("PLEXDIO_TOUCH").ok().as_deref())
    }
}

/// Smallest hit target in the touch layout (Material: 48 dp).
pub const MIN_TARGET: f32 = 48.0;
/// Track row height in the touch layout.
pub const ROW_H: f32 = 64.0;
/// Bottom navigation bar height (without the system inset).
pub const NAV_H: f32 = 64.0;
/// Mini now-playing bar height.
pub const MINI_H: f32 = 64.0;
/// Page top bar height (back button, title, actions).
pub const TOPBAR_H: f32 = 56.0;
/// Navigation rail width (landscape and tablets).
pub const RAIL_W: f32 = 80.0;
/// Touch cards are at least this wide.
pub const MIN_CARD_W: f32 = 150.0;
/// Gap between touch cards.
pub const CARD_GAP: f32 = 14.0;

fn touch_id() -> egui::Id {
    egui::Id::unique("plexdio.layout.touch")
}

/// Switch the context's widgets (icon buttons, toggles, buttons) to touch sizes.
pub fn set_touch(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(touch_id(), on));
}

pub fn is_touch(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(touch_id())).unwrap_or(false)
}

/// Hit size for a control drawn `size` big: at least [`MIN_TARGET`] in the touch layout.
pub fn target(ui: &egui::Ui, size: f32) -> f32 {
    if is_touch(ui.ctx()) {
        size.max(MIN_TARGET)
    } else {
        size
    }
}

/// Parts of the window covered by system bars and the on-screen keyboard (points).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

fn insets_id() -> egui::Id {
    egui::Id::unique("plexdio.layout.insets")
}

pub fn set_insets(ctx: &Context, insets: Insets) {
    ctx.data_mut(|d| d.insert_temp(insets_id(), insets));
}

pub fn insets(ctx: &Context) -> Insets {
    ctx.data(|d| d.get_temp::<Insets>(insets_id())).unwrap_or_default()
}

/// Material window size classes, by width in dp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidthClass {
    /// Phones in portrait (< 600 dp).
    Compact,
    /// Large phones in landscape, small tablets (600–839 dp).
    Medium,
    /// Tablets and desktop windows (>= 840 dp).
    Expanded,
}

pub fn width_class(w: f32) -> WidthClass {
    if w < 600.0 {
        WidthClass::Compact
    } else if w < 840.0 {
        WidthClass::Medium
    } else {
        WidthClass::Expanded
    }
}

/// A navigation rail on the left instead of the bottom bar: wide windows, and short ones
/// (a phone in landscape) where a bottom bar would eat too much height.
pub fn use_rail(w: f32, h: f32) -> bool {
    width_class(w) != WidthClass::Compact || h < 480.0
}

/// Columns and card width for a touch card grid `avail` points wide: cards at least
/// [`MIN_CARD_W`], 2 to 6 columns (2 on any phone in portrait).
pub fn grid_columns(avail: f32) -> (usize, f32) {
    let cols = (((avail + CARD_GAP) / (MIN_CARD_W + CARD_GAP)).floor() as usize).clamp(2, 6);
    let w = ((avail + CARD_GAP) / cols as f32 - CARD_GAP).max(1.0);
    (cols, w)
}

/// Which optional track-row columns fit a touch row `w` points wide: (album, duration).
pub fn row_columns(w: f32) -> (bool, bool) {
    (w >= 600.0, w >= 480.0)
}

/// Press-and-hold detection: fires once when a press stays within [`LongPress::SLOP`] of where
/// it started for [`LongPress::HOLD`] seconds. Pure, so it is driven by egui input (or tests).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LongPress {
    /// When and where the current press started.
    start: Option<(f64, egui::Pos2)>,
    /// Moved too far: this press is a drag or scroll, not a hold.
    cancelled: bool,
    /// Already fired for this press (the release must not count as a tap).
    fired: bool,
}

impl LongPress {
    pub const HOLD: f64 = 0.45;
    pub const SLOP: f32 = 10.0;

    /// Feed the pointer state; returns true on the frame the hold is recognised.
    pub fn update(&mut self, now: f64, down: bool, pos: Option<egui::Pos2>) -> bool {
        if !down {
            *self = LongPress { fired: self.fired && self.start.is_some(), ..Default::default() };
            return false;
        }
        let Some(pos) = pos else { return false };
        match self.start {
            None => {
                *self = LongPress { start: Some((now, pos)), cancelled: false, fired: false };
                false
            }
            Some((t0, p0)) => {
                if pos.distance(p0) > Self::SLOP {
                    self.cancelled = true;
                }
                if !self.cancelled && !self.fired && now - t0 >= Self::HOLD {
                    self.fired = true;
                    return true;
                }
                false
            }
        }
    }

    /// True right after a press that fired was released: swallow that release's click.
    pub fn consumed_release(&self) -> bool {
        self.fired && self.start.is_none()
    }

    /// Still waiting for the hold time (keep repainting).
    pub fn pending(&self) -> bool {
        self.start.is_some() && !self.cancelled && !self.fired
    }
}

/// Long press on `resp` (a widget sensing clicks). Returns `(held, tap)`: `held` once when the hold
/// is recognised, `tap` for an ordinary click that was not the end of a hold.
pub fn long_press(ui: &egui::Ui, resp: &egui::Response) -> (bool, bool) {
    let id = resp.id.with("long-press");
    let mut lp: LongPress = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let (now, pos) = ui.input(|i| (i.time, i.pointer.interact_pos()));
    let down = resp.is_pointer_button_down_on();
    let held = lp.update(now, down, pos);
    let tap = resp.clicked() && !lp.consumed_release();
    if lp.pending() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
    }
    if lp == LongPress::default() {
        ui.data_mut(|d| d.remove::<LongPress>(id));
    } else {
        ui.data_mut(|d| d.insert_temp(id, lp));
    }
    (held, tap)
}

/// What Back does next, most specific first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackStep {
    /// Close the ⋮ action sheet.
    CloseMenu,
    /// Close the open dialog.
    CloseDialog,
    /// Close the Queue or Lyrics sheet.
    ClosePanel,
    /// Pause Ride (first Back) ...
    PauseRide,
    /// ... and leave it (second Back).
    LeaveRide,
    /// Close the Now Playing sheet.
    CloseSheet,
    /// Leave multi-select or playlist Edit mode.
    ExitMode,
    /// Go back one page in the history.
    PopRoute,
    /// Nothing left to close: background the app (Android) / do nothing (desktop).
    Background,
}

/// What is open, for [`back_step`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackState {
    pub menu: bool,
    pub dialog: bool,
    pub panel: bool,
    pub riding: bool,
    pub ride_paused: bool,
    pub sheet: bool,
    pub mode: bool,
    pub history: bool,
}

pub fn back_step(s: BackState) -> BackStep {
    if s.menu {
        BackStep::CloseMenu
    } else if s.dialog {
        BackStep::CloseDialog
    } else if s.panel {
        BackStep::ClosePanel
    } else if s.riding && !s.ride_paused {
        BackStep::PauseRide
    } else if s.riding {
        BackStep::LeaveRide
    } else if s.sheet {
        BackStep::CloseSheet
    } else if s.mode {
        BackStep::ExitMode
    } else if s.history {
        BackStep::PopRoute
    } else {
        BackStep::Background
    }
}

/// Ride steering from a finger at `x` on a game area `left..left+width`: hold the left half to
/// steer left (-1), the right half to steer right (+1). No finger, no steering (0).
pub fn touch_steer(x: Option<f32>, left: f32, width: f32) -> f32 {
    match x {
        Some(x) if width > 0.0 && x >= left && x <= left + width => {
            if x < left + width / 2.0 {
                -1.0
            } else {
                1.0
            }
        }
        _ => 0.0,
    }
}

/// An interactive widget smaller than [`MIN_TARGET`] in the last frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SmallTarget {
    pub id: egui::Id,
    pub rect: Rect,
}

/// Whether a widget rect counts as too small. Scroll bars (strips at most 6 wide, or at most 14
/// wide and 100 long) are egui's own, over lists that scroll by drag anyway, and are not counted.
pub fn too_small(rect: Rect) -> bool {
    let (w, h) = (rect.width(), rect.height());
    let thin_strip = w.min(h) <= 6.0 || (w.min(h) <= 14.0 && w.max(h) >= 100.0);
    (w < MIN_TARGET - 0.5 || h < MIN_TARGET - 0.5) && !thin_strip
}

/// Every interactive, enabled and visible widget of the previous pass that is smaller than the
/// touch minimum.
pub fn audit_targets(ctx: &Context) -> Vec<SmallTarget> {
    ctx.viewport(|vp| {
        let w = &vp.prev_pass.widgets;
        w.layer_ids()
            .flat_map(|layer| w.get_layer(layer))
            .filter(|r| r.enabled && r.sense.interactive() && r.interact_rect.is_positive() && too_small(r.rect))
            .map(|r| SmallTarget { id: r.id, rect: r.rect })
            .collect()
    })
}

/// Touch style on top of the theme: 48 dp controls, roomier spacing, slightly larger text,
/// thin floating scroll bars (lists scroll by drag, with egui's kinetic fling).
pub fn apply_touch_style(ctx: &Context) {
    use egui::{FontFamily, FontId, TextStyle};
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(24.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.interact_size = egui::vec2(MIN_TARGET, MIN_TARGET);
    style.spacing.button_padding = egui::vec2(16.0, 12.0);
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.slider_rail_height = 6.0;
    style.spacing.combo_height = 400.0;
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.scroll = egui::style::ScrollStyle { bar_width: 4.0, ..egui::style::ScrollStyle::floating() };
    style.visuals.handle_shape = egui::style::HandleShape::Circle;
    style.interaction.tooltip_delay = 10.0;
    // Selectable text would grab drags meant for scrolling (and make every label a target).
    style.interaction.selectable_labels = false;
    ctx.set_style_of(egui::Theme::Dark, style);
    set_touch(ctx, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn layout_mode_selection() {
        assert_eq!(LayoutMode::select(false, &args(&[]), None), LayoutMode::Desktop);
        assert_eq!(LayoutMode::select(true, &args(&[]), None), LayoutMode::Touch, "Android is always touch");
        assert_eq!(LayoutMode::select(false, &args(&["--plex-tv-url", "x", "--touch"]), None), LayoutMode::Touch);
        assert_eq!(LayoutMode::select(false, &args(&[]), Some("1")), LayoutMode::Touch);
        assert_eq!(LayoutMode::select(false, &args(&[]), Some("0")), LayoutMode::Desktop);
        assert_eq!(LayoutMode::select(false, &args(&[]), Some("")), LayoutMode::Desktop);
        assert_eq!(LayoutMode::select(false, &args(&["--touchy"]), None), LayoutMode::Desktop);
    }

    #[test]
    fn width_classes_and_rail() {
        assert_eq!(width_class(360.0), WidthClass::Compact);
        assert_eq!(width_class(599.0), WidthClass::Compact);
        assert_eq!(width_class(600.0), WidthClass::Medium);
        assert_eq!(width_class(840.0), WidthClass::Expanded);
        assert!(!use_rail(412.0, 915.0), "phone portrait: bottom bar");
        assert!(use_rail(915.0, 412.0), "phone landscape: rail");
        assert!(use_rail(800.0, 1280.0), "tablet portrait: rail");
        assert!(use_rail(500.0, 400.0), "short window: rail");
    }

    #[test]
    fn phones_get_two_or_three_columns() {
        for w in [328.0, 360.0, 380.0, 398.0] {
            assert_eq!(grid_columns(w).0, 2, "width {w}");
        }
        assert_eq!(grid_columns(500.0).0, 3);
        assert_eq!(grid_columns(568.0).0, 3);
        assert_eq!(grid_columns(800.0).0, 4);
        assert_eq!(grid_columns(2000.0).0, 6, "capped");
        assert_eq!(grid_columns(200.0).0, 2, "never fewer than two");
        // Cards plus gaps fill the width exactly, and are never below the minimum when there is room.
        let (cols, w) = grid_columns(380.0);
        assert!((cols as f32 * w + (cols - 1) as f32 * CARD_GAP - 380.0).abs() < 0.01);
        assert!(w >= MIN_CARD_W);
    }

    #[test]
    fn row_columns_appear_with_width() {
        assert_eq!(row_columns(380.0), (false, false));
        assert_eq!(row_columns(500.0), (false, true));
        assert_eq!(row_columns(700.0), (true, true));
    }

    #[test]
    fn long_press_fires_once_after_the_hold_time() {
        let p = egui::pos2(100.0, 100.0);
        let mut lp = LongPress::default();
        assert!(!lp.update(0.0, true, Some(p)));
        assert!(lp.pending());
        assert!(!lp.update(0.3, true, Some(p + egui::vec2(3.0, 2.0))), "small wobble is fine");
        assert!(lp.update(0.46, true, Some(p)), "fires after the hold time");
        assert!(!lp.update(0.9, true, Some(p)), "only once");
        assert!(!lp.update(1.0, false, None));
        assert!(lp.consumed_release(), "the release after a hold is not a tap");
        assert!(!lp.update(1.1, false, None));
        assert!(!lp.consumed_release());
    }

    #[test]
    fn moving_cancels_a_long_press() {
        let p = egui::pos2(100.0, 100.0);
        let mut lp = LongPress::default();
        lp.update(0.0, true, Some(p));
        lp.update(0.1, true, Some(p + egui::vec2(0.0, 30.0)));
        assert!(!lp.update(0.6, true, Some(p)), "a scroll is not a hold");
        lp.update(0.7, false, None);
        assert!(!lp.consumed_release());
        // A short tap never fires.
        lp.update(1.0, true, Some(p));
        assert!(!lp.update(1.2, true, Some(p)));
        lp.update(1.25, false, None);
        assert!(!lp.consumed_release());
    }

    #[test]
    fn back_closes_the_most_specific_thing_first() {
        let all = BackState { menu: true, dialog: true, panel: true, riding: true, ride_paused: false, sheet: true, mode: true, history: true };
        assert_eq!(back_step(all), BackStep::CloseMenu);
        assert_eq!(back_step(BackState { menu: false, ..all }), BackStep::CloseDialog);
        assert_eq!(back_step(BackState { menu: false, dialog: false, ..all }), BackStep::ClosePanel);
        let ride = BackState { riding: true, sheet: true, history: true, ..Default::default() };
        assert_eq!(back_step(ride), BackStep::PauseRide);
        assert_eq!(back_step(BackState { ride_paused: true, ..ride }), BackStep::LeaveRide);
        assert_eq!(back_step(BackState { sheet: true, mode: true, history: true, ..Default::default() }), BackStep::CloseSheet);
        assert_eq!(back_step(BackState { mode: true, history: true, ..Default::default() }), BackStep::ExitMode);
        assert_eq!(back_step(BackState { history: true, ..Default::default() }), BackStep::PopRoute);
        assert_eq!(back_step(BackState::default()), BackStep::Background, "at the root the app goes to the background");
    }

    #[test]
    fn steering_by_halves() {
        assert_eq!(touch_steer(None, 0.0, 400.0), 0.0);
        assert_eq!(touch_steer(Some(10.0), 0.0, 400.0), -1.0);
        assert_eq!(touch_steer(Some(199.0), 0.0, 400.0), -1.0);
        assert_eq!(touch_steer(Some(200.0), 0.0, 400.0), 1.0);
        assert_eq!(touch_steer(Some(390.0), 0.0, 400.0), 1.0);
        assert_eq!(touch_steer(Some(150.0), 100.0, 400.0), -1.0, "offset game area");
        assert_eq!(touch_steer(Some(50.0), 100.0, 400.0), 0.0, "outside the game area");
        assert_eq!(touch_steer(Some(10.0), 0.0, 0.0), 0.0);
    }

    #[test]
    fn small_target_rule() {
        let r = |w: f32, h: f32| Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, h));
        assert!(!too_small(r(48.0, 48.0)));
        assert!(!too_small(r(300.0, 64.0)));
        assert!(too_small(r(20.0, 20.0)));
        assert!(too_small(r(300.0, 30.0)), "a short row");
        assert!(!too_small(r(4.0, 600.0)), "a scroll bar");
        assert!(too_small(r(10.0, 40.0)), "a short thin handle still counts");
    }

    #[test]
    fn the_touch_flag_and_insets_live_in_the_context() {
        let ctx = Context::default();
        assert!(!is_touch(&ctx));
        assert_eq!(insets(&ctx), Insets::default());
        set_touch(&ctx, true);
        let i = Insets { left: 0.0, top: 24.0, right: 0.0, bottom: 48.0 };
        set_insets(&ctx, i);
        assert!(is_touch(&ctx));
        assert_eq!(insets(&ctx), i);
    }
}
