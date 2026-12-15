//! Secret storage for the plex.tv token.
//!
//! On Windows the token lives in the Credential Manager (a generic credential, protected per
//! user by the OS). If that fails (rare, but e.g. restricted profiles), we fall back to a file
//! encrypted with DPAPI (`CryptProtectData`, current-user scope). Other platforms (development
//! builds only) use a 0600 file.

use std::path::PathBuf;

pub trait SecretStore: Send + Sync {
    fn get(&self) -> Option<String>;
    fn set(&self, secret: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
    fn describe(&self) -> &'static str;
}

/// The store used by the app. `name` scopes the secret (tests use their own names).
pub fn default_store(name: &str) -> Box<dyn SecretStore> {
    #[cfg(windows)]
    {
        Box::new(windows_impl::CredManagerWithFallback::new(name))
    }
    #[cfg(not(windows))]
    {
        Box::new(FileStore { path: crate::paths::config_dir().join(format!("{name}.secret")) })
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore(std::sync::Mutex<Option<String>>);

impl SecretStore for MemoryStore {
    fn get(&self) -> Option<String> {
        self.0.lock().ok()?.clone()
    }
    fn set(&self, secret: &str) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = Some(secret.to_string());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = None;
        Ok(())
    }
    fn describe(&self) -> &'static str {
        "memory"
    }
}

/// Write a file as a whole or not at all: a temp file next to it, then a rename over it (a crash
/// or a killed process never leaves half a secret behind).
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Plain file with restrictive permissions (non-Windows development fallback).
pub struct FileStore {
    pub path: PathBuf,
}

impl SecretStore for FileStore {
    fn get(&self) -> Option<String> {
        std::fs::read_to_string(&self.path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
    fn set(&self, secret: &str) -> Result<(), String> {
        write_atomic(&self.path, secret.as_bytes())
    }
    fn delete(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
    fn describe(&self) -> &'static str {
        "file"
    }
}

#[cfg(windows)]
pub mod windows_impl {
    use super::SecretStore;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_NOT_FOUND, FILETIME, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub struct CredManager {
        target: Vec<u16>,
        /// Targets used by earlier names of the app (Plexify, PlexDio); moved over on first read.
        legacy: Vec<(String, Vec<u16>)>,
        new_name: String,
    }

    impl CredManager {
        pub fn new(name: &str) -> Self {
            let new_name = format!("Plexdio/{name}");
            let legacy = ["Plexify", "PlexDio"].iter().map(|old| format!("{old}/{name}")).map(|t| (t.clone(), wide(&t))).collect();
            Self { target: wide(&new_name), legacy, new_name }
        }

        /// The current entry and when it was written (not the legacy names).
        pub fn get_with_time(&self) -> Option<(String, std::time::SystemTime)> {
            read_with_time(&self.target)
        }

        /// Remove only the current entry.
        pub fn delete_current(&self) -> Result<(), String> {
            if unsafe { CredDeleteW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_NOT_FOUND {
                    return Err(format!("CredDeleteW failed: {err}"));
                }
            }
            Ok(())
        }
    }

    /// Credential Manager's limit for a generic credential's blob (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
    /// A YouTube cookie is often larger; those go to the DPAPI file.
    pub const MAX_BLOB: usize = 5 * 512;

    fn read(target: &[u16]) -> Option<String> {
        read_with_time(target).map(|(s, _)| s)
    }

    /// The secret and when it was written.
    fn read_with_time(target: &[u16]) -> Option<(String, std::time::SystemTime)> {
        unsafe {
            let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut pcred) == 0 {
                return None;
            }
            let c = &*pcred;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let s = String::from_utf8(bytes.to_vec()).ok();
            let ft = ((c.LastWritten.dwHighDateTime as u64) << 32) | c.LastWritten.dwLowDateTime as u64;
            CredFree(pcred as _);
            // FILETIME: 100 ns ticks since 1601-01-01.
            let unix_100ns = ft.saturating_sub(116_444_736_000_000_000);
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(unix_100ns.saturating_mul(100));
            s.filter(|s| !s.is_empty()).map(|s| (s, at))
        }
    }

    impl SecretStore for CredManager {
        fn get(&self) -> Option<String> {
            if let Some(s) = read(&self.target) {
                return Some(s);
            }
            // Pre-rename install: move the token to the new name so the user stays signed in.
            for (old_name, old) in &self.legacy {
                let Some(s) = read(old) else { continue };
                // Credential names may compare case-insensitively ("PlexDio" vs "Plexdio"):
                // never delete an entry that could be the one just written.
                if self.set(&s).is_ok() && !old_name.eq_ignore_ascii_case(&self.new_name) {
                    unsafe { CredDeleteW(old.as_ptr(), CRED_TYPE_GENERIC, 0) };
                    log::info!("moved the saved sign-in from {old_name} to {}", self.new_name);
                }
                return Some(s);
            }
            None
        }

        fn set(&self, secret: &str) -> Result<(), String> {
            let user = wide("plex.tv");
            let mut blob = secret.as_bytes().to_vec();
            let cred = CREDENTIALW {
                Flags: 0,
                Type: CRED_TYPE_GENERIC,
                TargetName: self.target.as_ptr() as *mut u16,
                Comment: std::ptr::null_mut(),
                LastWritten: FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                AttributeCount: 0,
                Attributes: std::ptr::null_mut(),
                TargetAlias: std::ptr::null_mut(),
                UserName: user.as_ptr() as *mut u16,
            };
            if unsafe { CredWriteW(&cred, 0) } == 0 {
                return Err(format!("CredWriteW failed: {}", unsafe { GetLastError() }));
            }
            Ok(())
        }

        fn delete(&self) -> Result<(), String> {
            // Signing out also drops entries from earlier app names, so none of them can sign
            // the user back in on the next start.
            for (_, old) in &self.legacy {
                unsafe { CredDeleteW(old.as_ptr(), CRED_TYPE_GENERIC, 0) };
            }
            if unsafe { CredDeleteW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_NOT_FOUND {
                    return Err(format!("CredDeleteW failed: {err}"));
                }
            }
            Ok(())
        }

        fn describe(&self) -> &'static str {
            "Windows Credential Manager"
        }
    }

    /// File encrypted with DPAPI (current user).
    pub struct DpapiFile {
        pub path: PathBuf,
    }

    fn dpapi(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
            let ok = if protect {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            };
            if ok == 0 {
                return Err(format!("DPAPI failed: {}", GetLastError()));
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Ok(v)
        }
    }

    impl SecretStore for DpapiFile {
        fn get(&self) -> Option<String> {
            let enc = std::fs::read(&self.path).ok()?;
            String::from_utf8(dpapi(&enc, false).ok()?).ok().filter(|s| !s.is_empty())
        }
        fn set(&self, secret: &str) -> Result<(), String> {
            let enc = dpapi(secret.as_bytes(), true)?;
            super::write_atomic(&self.path, &enc)
        }
        fn delete(&self) -> Result<(), String> {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        }
        fn describe(&self) -> &'static str {
            "DPAPI-encrypted file"
        }
    }

    /// Credential Manager first, DPAPI file if the Credential Manager is unavailable.
    pub struct CredManagerWithFallback {
        cred: CredManager,
        file: DpapiFile,
    }

    impl CredManagerWithFallback {
        pub fn new(name: &str) -> Self {
            Self::with_file(name, crate::paths::config_dir().join(format!("{name}.dpapi")))
        }

        /// With the DPAPI file somewhere else (tests).
        pub fn with_file(name: &str, file: PathBuf) -> Self {
            Self { cred: CredManager::new(name), file: DpapiFile { path: file } }
        }
    }

    impl SecretStore for CredManagerWithFallback {
        fn get(&self) -> Option<String> {
            // Both copies can exist (0.4.1 left the Credential Manager entry behind when a grown
            // cookie went to the file): the newer one wins and the other goes.
            let file_time = std::fs::metadata(&self.file.path).and_then(|m| m.modified()).ok();
            match (self.cred.get_with_time(), file_time) {
                (Some((cred, cred_at)), Some(file_at)) => {
                    if file_at > cred_at {
                        if let Some(f) = self.file.get() {
                            log::info!("secure store: the DPAPI file is newer than the Credential Manager entry; using it");
                            let _ = self.cred.delete_current();
                            return Some(f);
                        }
                    }
                    let _ = self.file.delete();
                    Some(cred)
                }
                (Some((cred, _)), None) => Some(cred),
                (None, _) => self.cred.get().or_else(|| self.file.get()),
            }
        }
        fn set(&self, secret: &str) -> Result<(), String> {
            if secret.len() <= MAX_BLOB {
                match self.cred.set(secret) {
                    Ok(()) => {
                        let _ = self.file.delete();
                        return Ok(());
                    }
                    Err(e) => log::warn!("{e}; storing the secret in a DPAPI-encrypted file instead"),
                }
            }
            // Too big for Credential Manager (or it failed): the file first, written whole, and
            // only then the old entry goes, so a failure never loses both copies.
            self.file.set(secret)?;
            self.cred.delete_current()
        }
        fn delete(&self) -> Result<(), String> {
            let a = self.cred.delete();
            let b = self.file.delete();
            a.and(b)
        }
        fn describe(&self) -> &'static str {
            "Windows Credential Manager (DPAPI file fallback)"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(store: &dyn SecretStore) {
        let _ = store.delete();
        assert_eq!(store.get(), None);
        store.set("tok-123").unwrap();
        assert_eq!(store.get().as_deref(), Some("tok-123"));
        store.set("tok-456").unwrap();
        assert_eq!(store.get().as_deref(), Some("tok-456"));
        store.delete().unwrap();
        assert_eq!(store.get(), None);
        store.delete().unwrap(); // idempotent
    }

    #[test]
    fn memory_store_roundtrip() {
        roundtrip(&MemoryStore::default());
    }

    #[test]
    fn file_store_roundtrip() {
        let dir = std::env::temp_dir().join(format!("plexdio-secret-{}", std::process::id()));
        roundtrip(&FileStore { path: dir.join("t.secret") });
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_credential_manager_roundtrip() {
        roundtrip(&windows_impl::CredManager::new("unit-test"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_big_secrets_never_read_back_stale() {
        use windows_impl::CredManagerWithFallback;
        let dir = std::env::temp_dir().join(format!("plexdio-big-{}", std::process::id()));
        let store = CredManagerWithFallback::with_file("unit-test-big", dir.join("big.dpapi"));
        let _ = store.delete();
        let small = "s".repeat(2000);
        let big = "b".repeat(3000);
        store.set(&small).unwrap();
        assert_eq!(store.get().as_deref(), Some(small.as_str()));
        // Past Credential Manager's 2560-byte limit: the file, and the old entry is gone.
        store.set(&big).unwrap();
        assert_eq!(store.get().as_deref(), Some(big.as_str()));
        assert!(windows_impl::CredManager::new("unit-test-big").get_with_time().is_none(), "stale entry left behind");
        // Back under the limit: Credential Manager again, the file goes.
        store.set(&small).unwrap();
        assert_eq!(store.get().as_deref(), Some(small.as_str()));
        assert!(!dir.join("big.dpapi").exists());
        store.delete().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_the_newer_of_two_copies_wins() {
        use windows_impl::{CredManager, CredManagerWithFallback, DpapiFile};
        let dir = std::env::temp_dir().join(format!("plexdio-mig-{}", std::process::id()));
        let path = dir.join("mig.dpapi");
        let store = CredManagerWithFallback::with_file("unit-test-mig", path.clone());
        let _ = store.delete();
        // What 0.4.1 left: an old Credential Manager entry, then a newer DPAPI file.
        CredManager::new("unit-test-mig").set("old-pasted").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        DpapiFile { path: path.clone() }.set("newer-rotated").unwrap();
        assert_eq!(store.get().as_deref(), Some("newer-rotated"));
        assert!(CredManager::new("unit-test-mig").get_with_time().is_none(), "the older copy is removed");
        assert_eq!(store.get().as_deref(), Some("newer-rotated"));
        // The other way round: a file older than the entry loses.
        DpapiFile { path: path.clone() }.set("old-file").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        CredManager::new("unit-test-mig").set("newer-entry").unwrap();
        assert_eq!(store.get().as_deref(), Some("newer-entry"));
        assert!(!path.exists(), "the older file is removed");
        store.delete().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_dpapi_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("plexdio-dpapi-{}", std::process::id()));
        let store = windows_impl::DpapiFile { path: dir.join("t.dpapi") };
        roundtrip(&store);
        store.set("secret!").unwrap();
        let raw = std::fs::read(&store.path).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"secret!"), "file must be encrypted");
        let _ = std::fs::remove_dir_all(dir);
    }
}
