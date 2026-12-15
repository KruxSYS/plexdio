//! Android: the entry point called from `android_main` (crate `plexdio-android`), and what the
//! app needs from the Java side (`android/`): opening links, launch extras, moving the task to
//! the back, safe-area insets and the Back gesture (both reported by `MainActivity` through
//! `NativeBridge`), and logcat.

mod jni_call;
pub mod media;

pub use jni_call::{clear_ytm_login, read_ytm_cookie, sync_ytm_cookie, launch_extra, launch_flag, move_task_to_back, open_url, set_activity, start_ytm_login};
pub use winit::platform::android::activity::AndroidApp;

use crate::config::Config;
use crate::secure_store;
use crate::ui::app::{LaunchOptions, PlexdioApp, TOKEN_NAME};
use crate::ui::runner::{self, RunnerOptions};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

/// Run the app until the activity goes away. Called once per `android_main`.
pub fn run(app: AndroidApp) {
    // Config and cache in the app's private storage (no storage permission needed).
    if let Some(dir) = app.internal_data_path() {
        crate::paths::set_platform_base(dir);
    }
    let log_path = crate::logging::init(&crate::paths::log_dir(), false);
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("panic: {info}");
        log::error!("{msg}");
        logcat(log::Level::Error, &msg);
    }));
    log::info!(
        "Plexdio {} starting ({}, data: {}; log: {})",
        env!("CARGO_PKG_VERSION"),
        crate::paths::install_mode().label(),
        crate::paths::config_dir().display(),
        log_path.display()
    );
    // `adb shell am start -n com.kruxsys.plexdio/.MainActivity --es plex_tv_url http://…` points
    // the app at a test server (the desktop's --plex-tv-url).
    let mut args = Vec::new();
    if let Some(url) = launch_extra("plex_tv_url").filter(|u| !u.is_empty()) {
        log::info!("using Plex endpoint override {url}");
        args.push("--plex-tv-url".to_string());
        args.push(url);
    }
    // `--ez plexdio_profile true` logs frame and lifecycle timings to logcat (docs/android-perf.md).
    let profile = launch_flag("plexdio_profile");
    if profile {
        log::info!("profiling on (plexdio_profile)");
    }
    // Test hook: GL fails on resume, so the CPU fallback can be checked (docs/android-perf.md).
    if launch_flag("plexdio_test_gl_resume_fail") {
        crate::ui::gl::FAIL_ATTACH_FOR_TESTS.store(true, Ordering::Relaxed);
    }
    let opts = LaunchOptions::from_args(args);
    let config = Config::load();
    let options = RunnerOptions {
        viewport: egui::ViewportBuilder::default().with_title("Plexdio"),
        background: crate::ui::theme::BG,
        profile,
        // `--ez plexdio_cpu true`: the CPU rasteriser instead of OpenGL ES (A/B comparisons).
        force_cpu: launch_flag("plexdio_cpu"),
        android_app: Some(app),
    };
    let ctx = egui::Context::default();
    ctx.add_font_provider(Arc::new(crate::ui::fonts::system_provider()));
    if let Err(e) = runner::run(options, ctx, move |ctx, _proxy| {
        let store: Arc<dyn secure_store::SecretStore> = Arc::from(secure_store::default_store(TOKEN_NAME));
        PlexdioApp::new(ctx, config, opts, store)
    }) {
        log::error!("UI terminated with error: {e}");
    }
    log::info!("Plexdio exiting (app dropped)");
}

/// Set by `MainActivity.onDestroy`: the event loop must end (see `request_quit`).
static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The activity is being destroyed (any thread). Its onDestroy waits for `android_main` to
/// return, so the runner leaves the event loop on the next wake.
/// The cookie from `YtLoginActivity`, until the UI picks it up.
static YTM_COOKIE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// From `NativeBridge.onYtCookie` (the Java UI thread).
pub fn set_ytm_cookie(cookie: String) {
    if let Ok(mut c) = YTM_COOKIE.lock() {
        *c = Some(cookie);
    }
    runner::wake();
}

pub fn take_ytm_cookie() -> Option<String> {
    YTM_COOKIE.lock().ok()?.take()
}

pub fn request_quit() {
    QUIT.store(true, Ordering::SeqCst);
    runner::wake();
}

pub fn quit_requested() -> bool {
    QUIT.load(Ordering::SeqCst)
}

/// System bars and the on-screen keyboard over the window, in physical pixels (left, top,
/// right, bottom), as last reported by `MainActivity`.
static INSETS: [AtomicI32; 4] = [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)];

/// From `NativeBridge.onInsets` (any thread).
pub fn set_insets_px(left: i32, top: i32, right: i32, bottom: i32) {
    for (slot, v) in INSETS.iter().zip([left, top, right, bottom]) {
        slot.store(v.max(0), Ordering::Relaxed);
    }
    runner::wake();
}

/// The insets in points at `pixels_per_point`.
pub fn insets(pixels_per_point: f32) -> crate::ui::layout::Insets {
    let p = |i: usize| INSETS[i].load(Ordering::Relaxed) as f32 / pixels_per_point.max(0.1);
    crate::ui::layout::Insets { left: p(0), top: p(1), right: p(2), bottom: p(3) }
}

#[link(name = "log")]
extern "C" {
    fn __android_log_write(prio: std::os::raw::c_int, tag: *const std::os::raw::c_char, text: *const std::os::raw::c_char) -> std::os::raw::c_int;
}

/// Write a warning line to logcat (for the JNI exports, which have no logging crate).
pub fn logcat_warn(msg: &str) {
    logcat(log::Level::Warn, msg);
}

/// Write a line to logcat (tag `Plexdio`).
pub fn logcat(level: log::Level, msg: &str) {
    let prio = match level {
        log::Level::Error => 6,
        log::Level::Warn => 5,
        log::Level::Info => 4,
        log::Level::Debug => 3,
        log::Level::Trace => 2,
    };
    let text = std::ffi::CString::new(msg.replace('\0', " ")).unwrap_or_default();
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe {
        __android_log_write(prio, c"Plexdio".as_ptr(), text.as_ptr());
    }
}
