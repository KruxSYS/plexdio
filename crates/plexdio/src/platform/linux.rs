//! Linux desktop integration: single instance (a lock file plus a socket in the runtime dir) and
//! start-with-system (an XDG autostart entry).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the lock and socket live: `$XDG_RUNTIME_DIR` (per user, tmpfs, private), else the cache
/// dir. The names carry a hash of the data dir so `PLEXDIO_HOME` test copies don't collide.
fn instance_paths() -> (PathBuf, PathBuf) {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(crate::paths::cache_dir);
    let stem = instance_stem(&crate::paths::cache_dir());
    (dir.join(format!("{stem}.lock")), dir.join(format!("{stem}.sock")))
}

/// `plexdio-<hash of the data dir>`.
pub fn instance_stem(data_dir: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data_dir.to_string_lossy().bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("plexdio-{:08x}", h as u32)
}

/// The running instance: holds the lock for the life of the process and answers `show` requests
/// from later launches.
pub struct Instance {
    _lock: std::fs::File,
    socket: PathBuf,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// Take the single-instance lock at the default place.
pub fn acquire() -> Option<Instance> {
    let (lock, socket) = instance_paths();
    acquire_at(&lock, &socket, crate::platform::request_show)
}

/// Take the lock `lock`. `None` when another process holds it. The first instance listens on
/// `socket` and calls `on_show` for every `show` line it receives. When the lock can't even be
/// created (read-only dir), the app runs without the guard.
pub fn acquire_at(lock: &Path, socket: &Path, on_show: fn()) -> Option<Instance> {
    if let Some(d) = lock.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let file = match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(lock) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("single instance: cannot open {}: {e}; running without the guard", lock.display());
            return Some(Instance { _lock: std::fs::File::open("/dev/null").ok()?, socket: PathBuf::new() });
        }
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return None,
        Err(std::fs::TryLockError::Error(e)) => log::warn!("single instance: cannot lock {}: {e}", lock.display()),
    }
    // We own the lock, so any socket left behind is stale (a crash).
    let _ = std::fs::remove_file(socket);
    match UnixListener::bind(socket) {
        Ok(listener) => {
            let _ = std::thread::Builder::new().name("single-instance".into()).spawn(move || {
                for conn in listener.incoming().flatten() {
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut line = String::new();
                    if BufReader::new(conn).read_line(&mut line).is_ok() && line.trim() == "show" {
                        log::info!("another launch asked to show the window");
                        on_show();
                    }
                }
            });
        }
        Err(e) => log::warn!("single instance: cannot listen on {}: {e}", socket.display()),
    }
    Some(Instance { _lock: file, socket: socket.to_path_buf() })
}

/// Ask the running instance to show its window. False when it can't be reached.
pub fn activate_existing() -> bool {
    activate_at(&instance_paths().1)
}

pub fn activate_at(socket: &Path) -> bool {
    match UnixStream::connect(socket) {
        Ok(mut s) => s.write_all(b"show\n").is_ok(),
        Err(e) => {
            log::warn!("cannot reach the running instance at {}: {e}", socket.display());
            false
        }
    }
}

/// File name of the autostart entry (and of the menu entry `install.sh` writes).
pub const DESKTOP_FILE: &str = "plexdio.desktop";

/// `~/.config/autostart`.
fn autostart_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("autostart"))
}

/// Quote a path for a desktop entry's `Exec` key (Desktop Entry spec, "Exec key").
pub fn exec_quote(path: &str) -> String {
    let plain = path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c));
    if plain {
        return path.to_string();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    // A literal % must be doubled in Exec values.
    out.replace('%', "%%")
}

/// The autostart entry that starts `exe`.
pub fn autostart_entry(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Plexdio\nComment=Plex music player\nExec={}\nIcon=plexdio\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec_quote(exe)
    )
}

/// True when the autostart entry exists in `dir`.
pub fn autostart_enabled_in(dir: &Path) -> bool {
    dir.join(DESKTOP_FILE).is_file()
}

/// Write (for `exe`) or remove the entry in `dir`. Returns whether that worked.
pub fn set_autostart_in(dir: &Path, exe: Option<&str>) -> bool {
    let path = dir.join(DESKTOP_FILE);
    match exe {
        Some(exe) => {
            let body = autostart_entry(exe);
            if std::fs::read_to_string(&path).is_ok_and(|b| b == body) {
                return true;
            }
            std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, body)).is_ok()
        }
        None => match std::fs::remove_file(&path) {
            Ok(()) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        },
    }
}

pub fn autostart_enabled() -> bool {
    autostart_dir().is_some_and(|d| autostart_enabled_in(&d))
}

/// Turn start-with-system on (for the running binary) or off.
pub fn set_autostart(enabled: bool) -> bool {
    let Some(dir) = autostart_dir() else { return false };
    let exe = std::env::current_exe().ok().map(|p| p.display().to_string());
    let ok = match (enabled, exe) {
        (true, Some(exe)) => set_autostart_in(&dir, Some(&exe)),
        (true, None) => false,
        (false, _) => set_autostart_in(&dir, None),
    };
    if ok {
        log::info!("start with system: {}", if enabled { "enabled" } else { "disabled" });
    } else {
        log::warn!("start with system: could not update {}", dir.join(DESKTOP_FILE).display());
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("plexdio-linux-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    static SHOWN: AtomicUsize = AtomicUsize::new(0);
    fn shown() {
        SHOWN.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn a_second_launch_finds_the_lock_and_raises_the_first() {
        let d = temp("instance");
        let (lock, sock) = (d.join("p.lock"), d.join("p.sock"));
        let first = acquire_at(&lock, &sock, shown).expect("first instance gets the lock");
        assert!(acquire_at(&lock, &sock, shown).is_none(), "second instance is refused");
        assert!(activate_at(&sock));
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while SHOWN.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(SHOWN.load(Ordering::SeqCst), 1);
        drop(first);
        assert!(!sock.exists(), "the socket goes with the instance");
        assert!(acquire_at(&lock, &sock, shown).is_some(), "the lock is free again");
    }

    #[test]
    fn a_stale_socket_is_replaced() {
        let d = temp("stale");
        let (lock, sock) = (d.join("p.lock"), d.join("p.sock"));
        std::fs::write(&sock, "left by a crash").unwrap();
        let _i = acquire_at(&lock, &sock, shown).unwrap();
        assert!(UnixStream::connect(&sock).is_ok());
    }

    #[test]
    fn instance_names_depend_on_the_data_dir() {
        let a = instance_stem(Path::new("/home/a/.cache/Plexdio"));
        assert!(a.starts_with("plexdio-") && a.len() == 16);
        assert_ne!(a, instance_stem(Path::new("/tmp/test-home/cache")));
    }

    #[test]
    fn exec_paths_are_quoted_per_the_desktop_entry_spec() {
        assert_eq!(exec_quote("/home/me/.local/bin/plexdio"), "/home/me/.local/bin/plexdio");
        assert_eq!(exec_quote("/opt/My Apps/plexdio"), "\"/opt/My Apps/plexdio\"");
        assert_eq!(exec_quote("/a/$b\"c"), "\"/a/\\$b\\\"c\"");
        assert_eq!(exec_quote("/a b/100%"), "\"/a b/100%%\"");
    }

    #[test]
    fn autostart_entry_is_written_and_removed() {
        let d = temp("autostart").join("autostart");
        assert!(!autostart_enabled_in(&d));
        assert!(set_autostart_in(&d, Some("/opt/Plexdio Apps/plexdio")));
        assert!(autostart_enabled_in(&d));
        let body = std::fs::read_to_string(d.join(DESKTOP_FILE)).unwrap();
        assert!(body.starts_with("[Desktop Entry]\n"));
        assert!(body.contains("\nExec=\"/opt/Plexdio Apps/plexdio\"\n"));
        assert!(body.contains("\nType=Application\n"));
        // Re-asserting with a moved binary rewrites the entry.
        assert!(set_autostart_in(&d, Some("/usr/bin/plexdio")));
        assert!(std::fs::read_to_string(d.join(DESKTOP_FILE)).unwrap().contains("\nExec=/usr/bin/plexdio\n"));
        assert!(set_autostart_in(&d, None));
        assert!(!autostart_enabled_in(&d));
        assert!(set_autostart_in(&d, None), "removing a missing entry is fine");
    }
}
