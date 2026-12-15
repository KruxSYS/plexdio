//! What each operating system offers, and the Linux and Android integrations. The Windows code
//! lives in [`crate::win`]; its non-Windows stubs forward here.

#[cfg(all(unix, not(target_os = "android")))]
pub mod linux;

#[cfg(target_os = "android")]
pub mod android;

/// Operating systems Plexdio knows about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Android,
    Other,
}

impl Os {
    pub const fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "android") {
            Os::Android
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Other
        }
    }
}

/// Platform features the UI may offer. Anything false is hidden or explained in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Notification-area icon (close/minimise to the tray).
    pub tray: bool,
    /// Start with the user session (Run key, XDG autostart).
    pub autostart: bool,
    /// Check for, download and install updates from the website.
    pub self_update: bool,
    /// Discord Rich Presence (needs the desktop Discord client).
    pub discord: bool,
    /// The small always-on-top mini-player window.
    pub mini_player: bool,
    /// F11 / the full-screen button on Now playing.
    pub fullscreen_key: bool,
    /// A second launch raises the running window instead of starting another copy.
    pub single_instance: bool,
    /// Portable mode (data next to the exe).
    pub portable: bool,
}

/// The features of `os`.
pub const fn caps_for(os: Os) -> Caps {
    match os {
        Os::Windows => Caps {
            tray: true,
            autostart: true,
            self_update: true,
            discord: true,
            mini_player: true,
            fullscreen_key: true,
            single_instance: true,
            portable: true,
        },
        // No tray (closing the window quits); updates come from the website or the package.
        Os::Linux => Caps {
            tray: false,
            autostart: true,
            self_update: false,
            discord: true,
            mini_player: true,
            fullscreen_key: true,
            single_instance: true,
            portable: false,
        },
        // A phone app: Android owns the task list, background playback and updates (new APK).
        Os::Android => Caps {
            tray: false,
            autostart: false,
            self_update: false,
            discord: false,
            mini_player: false,
            fullscreen_key: false,
            single_instance: false,
            portable: false,
        },
        Os::Other => Caps {
            tray: false,
            autostart: false,
            self_update: false,
            discord: true,
            mini_player: true,
            fullscreen_key: true,
            single_instance: false,
            portable: false,
        },
    }
}

/// The features of the running system.
pub const fn caps() -> Caps {
    caps_for(Os::current())
}

/// Label of the start-with-the-session setting.
pub const fn autostart_label(os: Os) -> &'static str {
    match os {
        Os::Windows => "Start with Windows",
        _ => "Start with system",
    }
}

/// The one-line description in Settings → About.
pub const fn tagline(os: Os) -> &'static str {
    match os {
        Os::Windows => "A small, native Windows music player for Plex.",
        _ => "A small, native music player for Plex.",
    }
}

/// The settings label for the system's default audio output.
pub const fn default_output_label(os: Os) -> &'static str {
    match os {
        Os::Windows => "Windows default",
        _ => "System default",
    }
}

/// Set by another launch (Linux single-instance socket) or the OS asking to show the window;
/// taken by the app on its next frame.
static SHOW_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Open the in-app YouTube Music sign-in (Android's WebView). `false` where there is none.
pub fn start_ytm_login() -> bool {
    #[cfg(target_os = "android")]
    {
        android::start_ytm_login()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Forget the in-app sign-in's own session (Android's WebView cookies).
pub fn clear_ytm_login() {
    #[cfg(target_os = "android")]
    android::clear_ytm_login();
}

/// The in-app sign-in's current cookie, re-read silently (Android's CookieManager); `None`
/// elsewhere or when it holds no signed-in session.
pub fn reread_ytm_cookie() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        android::read_ytm_cookie()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Keep the in-app sign-in's session (Android's WebView) in step with the app's rotated cookie.
pub fn sync_ytm_cookie(_cookie: &str) {
    #[cfg(target_os = "android")]
    android::sync_ytm_cookie(_cookie);
}

/// A cookie the in-app sign-in captured, once.
pub fn take_ytm_cookie() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        android::take_ytm_cookie()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

/// Ask the running app to show and focus its window, and wake its event loop.
pub fn request_show() {
    SHOW_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::ui::runner::wake();
}

/// True once after [`request_show`].
pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_keeps_every_feature() {
        let c = caps_for(Os::Windows);
        assert!(c.tray && c.autostart && c.self_update && c.discord && c.mini_player && c.fullscreen_key && c.single_instance && c.portable);
    }

    #[test]
    fn linux_has_no_tray_updater_or_portable_mode() {
        let c = caps_for(Os::Linux);
        assert!(!c.tray && !c.self_update && !c.portable);
        assert!(c.autostart && c.single_instance && c.mini_player && c.discord);
    }

    #[test]
    fn android_hides_desktop_only_features() {
        let c = caps_for(Os::Android);
        assert_eq!(
            c,
            Caps {
                tray: false,
                autostart: false,
                self_update: false,
                discord: false,
                mini_player: false,
                fullscreen_key: false,
                single_instance: false,
                portable: false
            }
        );
    }

    #[test]
    fn labels_name_the_platform() {
        assert_eq!(autostart_label(Os::Windows), "Start with Windows");
        assert_eq!(autostart_label(Os::Linux), "Start with system");
        assert_eq!(default_output_label(Os::Windows), "Windows default");
        assert_eq!(default_output_label(Os::Android), "System default");
    }

    #[test]
    fn a_show_request_is_taken_once() {
        request_show();
        assert!(take_show_request());
        assert!(!take_show_request());
    }
}
