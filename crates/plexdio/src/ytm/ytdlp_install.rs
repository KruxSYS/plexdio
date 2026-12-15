//! Settings → YouTube Music → Install / Update yt-dlp (desktop only).
//!
//! Downloads the official standalone binary from the latest yt-dlp GitHub release (`yt-dlp.exe`
//! on Windows, `yt-dlp_linux` on Linux), checks it against the release's `SHA2-256SUMS`, and
//! keeps it in `<config dir>/bin` (beside the exe's data folder for the portable build). The
//! stream fallback ([`super::stream::ytdlp::path`]) runs this copy before one on the PATH.

use ring::digest;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// The standalone binaries are about 35 MB; anything far beyond that is refused.
const MAX_SIZE: u64 = 200 << 20;

/// The release asset for this platform, or `None` where there is no installer (Android, other).
pub fn asset_name() -> Option<&'static str> {
    if cfg!(target_os = "android") {
        None
    } else if cfg!(windows) {
        Some("yt-dlp.exe")
    } else if cfg!(target_os = "linux") {
        Some("yt-dlp_linux")
    } else {
        None
    }
}

/// Where the installed binary lives.
pub fn install_path() -> PathBuf {
    let name = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
    crate::paths::config_dir().join("bin").join(name)
}

/// The installed binary, if there is one (checked on every call: cheap, and an install takes
/// effect at once).
pub fn installed() -> Option<PathBuf> {
    asset_name()?;
    let p = install_path();
    p.is_file().then_some(p)
}

/// The SHA-256 of `asset` in a `SHA2-256SUMS` file (`<hex>  <name>` lines).
pub fn sum_for(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let hash = it.next()?;
        let name = it.next()?.trim_start_matches('*');
        (name == asset && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// `yt-dlp --version` of `exe`.
pub fn version(exe: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

/// Download, verify and install the latest yt-dlp. Blocking. `progress(done, total)` (total 0
/// when unknown). Returns the installed version.
pub fn install(progress: &mut dyn FnMut(u64, u64)) -> Result<String, String> {
    let asset = asset_name().ok_or("yt-dlp can't be installed on this platform")?;
    let agent = crate::update::check::download_agent();
    let sums = agent
        .get(format!("{RELEASE}/SHA2-256SUMS"))
        .call()
        .map_err(|e| format!("could not reach GitHub: {e}"))?;
    if sums.status().as_u16() != 200 {
        return Err(format!("GitHub answered {} for SHA2-256SUMS", sums.status().as_u16()));
    }
    let sums = sums
        .into_body()
        .read_to_string()
        .map_err(|e| format!("SHA2-256SUMS: {e}"))?;
    let expected = sum_for(&sums, asset).ok_or_else(|| format!("{asset} is not in SHA2-256SUMS"))?;

    let dest = install_path();
    let dir = dest.parent().ok_or("bad install path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let partial = dest.with_extension("partial");
    let result = (|| {
        let resp = agent
            .get(format!("{RELEASE}/{asset}"))
            .call()
            .map_err(|e| format!("download failed: {e}"))?;
        if resp.status().as_u16() != 200 {
            return Err(format!("GitHub answered {} for {asset}", resp.status().as_u16()));
        }
        let total = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0);
        if total > MAX_SIZE {
            return Err(format!("{asset} is unexpectedly large ({total} bytes)"));
        }
        let file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
        let got = copy_hashed(resp.into_body().into_reader(), std::io::BufWriter::new(file), total, progress)?;
        if !got.eq_ignore_ascii_case(&expected) {
            return Err("the download does not match SHA2-256SUMS".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        if dest.exists() {
            std::fs::remove_file(&dest).map_err(|e| format!("could not replace the old yt-dlp: {e}"))?;
        }
        std::fs::rename(&partial, &dest).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&partial);
        log::warn!("yt-dlp install failed: {e}");
        return Err(e);
    }
    let v = version(&dest).ok_or("installed, but `yt-dlp --version` did not run")?;
    log::info!("yt-dlp {v} installed to {}", dest.display());
    Ok(v)
}

/// Copy with a size cap, returning the lower-case hex SHA-256 of what was copied.
fn copy_hashed(
    mut src: impl Read,
    mut dst: impl Write,
    total: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<String, String> {
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = src.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > MAX_SIZE {
            return Err("the download is unexpectedly large".into());
        }
        ctx.update(&buf[..n]);
        dst.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        progress(done, total);
    }
    dst.flush().map_err(|e| e.to_string())?;
    Ok(ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_platform_assets_in_the_sums_file() {
        let sums = "4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6  yt-dlp.exe\n\
                    57FB976D662123BE366065E364F0F4A8924007C2988C7B1CA3B309201333CC7A  yt-dlp_linux\n\
                    1111111111111111111111111111111111111111111111111111111111111111  yt-dlp_linux.zip\n";
        assert!(sum_for(sums, "yt-dlp.exe").unwrap().starts_with("4ecf269c"));
        assert!(sum_for(sums, "yt-dlp_linux").unwrap().starts_with("57fb976d"));
        assert!(sum_for(sums, "yt-dlp_macos").is_none());
        assert!(sum_for("abc  yt-dlp.exe", "yt-dlp.exe").is_none(), "not a SHA-256");
    }

    #[test]
    fn hashes_what_it_copies() {
        let mut out = Vec::new();
        let h = copy_hashed(&b"abc"[..], &mut out, 3, &mut |_, _| {}).unwrap();
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(out, b"abc");
    }
}
