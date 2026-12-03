//! Updates from the GitHub releases of this project: look for the latest
//! release, download the file for this platform, check it against
//! SHA256SUMS.txt of the same release and replace the program file.
//! Only GitHub is contacted (a plain GET, nothing about the user is sent).

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const REPO: &str = "SkaFUU/claude-notify-mqtt";
const MAX_SIZE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Release {
    /// "0.4.1"
    pub version: String,
    /// release page
    pub url: String,
    /// release notes (markdown)
    pub notes: String,
    asset_url: Option<String>,
    sums_url: Option<String>,
}

impl Release {
    /// The files of a new release are built a few minutes after it appears.
    pub fn installable(&self) -> bool {
        self.asset_url.is_some() && self.sums_url.is_some()
    }

    pub fn is_newer(&self) -> bool {
        is_newer(&self.version, &current())
    }
}

/// Installed version (CLAUDE_NOTIFY_FAKE_VERSION pretends an older one, for tests).
pub fn current() -> String {
    match std::env::var("CLAUDE_NOTIFY_FAKE_VERSION") {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn parse(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(latest: &str, cur: &str) -> bool {
    parse(latest) > parse(cur)
}

/// Release file for this build (same names as in .github/workflows/build.yml).
pub fn asset_name() -> Option<String> {
    let flavor = if cfg!(feature = "tray") { "tray" } else { "cli" };
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("claude-notify-mqtt-windows-x64.exe".into())
    } else if cfg!(target_os = "macos") {
        Some("claude-notify-mqtt-macos-universal.tar.gz".into())
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(format!("claude-notify-mqtt-linux-x64-{flavor}.tar.gz"))
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(format!("claude-notify-mqtt-linux-arm64-{flavor}.tar.gz"))
    } else {
        None
    }
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .timeout_global(Some(Duration::from_secs(180)))
        .user_agent(format!("claude-notify-mqtt/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut r = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
}

/// Latest release on GitHub.
pub fn latest() -> Result<Release, String> {
    let url = std::env::var("CLAUDE_NOTIFY_UPDATE_API")
        .unwrap_or_else(|_| format!("https://api.github.com/repos/{REPO}/releases/latest"));
    let body = get(&url, 4 * 1024 * 1024)?;
    let j: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let tag = j["tag_name"].as_str().ok_or("no tag_name in the answer")?;
    let assets = j["assets"].as_array();
    let find = |n: &str| {
        assets
            .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(n)))
            .and_then(|x| x["browser_download_url"].as_str())
            .map(String::from)
    };
    Ok(Release {
        version: tag.trim_start_matches('v').to_string(),
        url: j["html_url"].as_str().unwrap_or_default().to_string(),
        notes: j["body"].as_str().unwrap_or_default().to_string(),
        asset_url: asset_name().and_then(|n| find(&n)),
        sums_url: find("SHA256SUMS.txt"),
    })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Expected hash of `name` from a sha256sum file.
fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut p = l.split_whitespace();
        let h = p.next()?;
        let n = p.next()?.trim_start_matches('*');
        (n == name).then(|| h.to_ascii_lowercase())
    })
}

/// Downloads, verifies and installs the release. Returns the program path
/// (to start the new version from).
pub fn install(r: &Release) -> Result<PathBuf, String> {
    let name = asset_name().ok_or("no release file for this platform")?;
    let (Some(asset_url), Some(sums_url)) = (&r.asset_url, &r.sums_url) else {
        return Err(format!("release {} has no file {name} yet", r.version));
    };
    let sums = String::from_utf8_lossy(&get(sums_url, 1024 * 1024)?).into_owned();
    let want = expected_hash(&sums, &name).ok_or("checksum missing in SHA256SUMS.txt")?;
    let data = get(asset_url, MAX_SIZE)?;
    if hex(&Sha256::digest(&data)) != want {
        return Err("checksum does not match – not installed".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = if name.ends_with(".tar.gz") { extract(&data)? } else { data };
    if bin.len() < 100_000 {
        return Err("downloaded program is too small".into());
    }
    replace(&exe, &bin)?;
    Ok(exe)
}

/// Unpacks `claude-notify-mqtt` from a .tar.gz with the system `tar`.
fn extract(data: &[u8]) -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir().join(format!("claude-notify-mqtt-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let res = (|| {
        let arch = dir.join("a.tar.gz");
        std::fs::write(&arch, data).map_err(|e| e.to_string())?;
        let ok = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(&arch)
            .arg("-C")
            .arg(&dir)
            .status()
            .map_err(|e| format!("tar: {e}"))?
            .success();
        if !ok {
            return Err("tar could not unpack the update".to_string());
        }
        std::fs::read(dir.join("claude-notify-mqtt")).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    res
}

fn write_err(dir: &Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!("no write permission in {} – please update manually", dir.display())
    } else {
        e.to_string()
    }
}

/// Windows keeps the running file: rename it to *.old, put the new one in place.
#[cfg(windows)]
fn replace(exe: &Path, bin: &[u8]) -> Result<(), String> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let tmp = exe.with_extension("exe.new");
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    std::fs::write(&tmp, bin).map_err(|e| write_err(dir, e))?;
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&tmp);
        return Err(write_err(dir, e));
    }
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(write_err(dir, e));
    }
    Ok(())
}

#[cfg(unix)]
fn replace(exe: &Path, bin: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = exe.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(".claude-notify-mqtt.new");
    std::fs::write(&tmp, bin).map_err(|e| write_err(dir, e))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    std::fs::rename(&tmp, exe).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        write_err(dir, e)
    })
}

#[cfg(windows)]
fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Removes the previous program file left behind by an update (Windows).
pub fn cleanup_old() {
    #[cfg(windows)]
    std::thread::spawn(|| {
        let Ok(exe) = std::env::current_exe() else { return };
        let old = old_path(&exe);
        for _ in 0..20 {
            if !old.exists() || std::fs::remove_file(&old).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.4.0", "0.3.1"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(!is_newer("0.3.1", "0.3.1"));
        assert!(!is_newer("0.3.0", "0.3.1"));
    }

    #[test]
    fn sums() {
        let s = "abc123  claude-notify-mqtt-windows-x64.exe\nDEF  other.tar.gz\n";
        assert_eq!(expected_hash(s, "claude-notify-mqtt-windows-x64.exe").as_deref(), Some("abc123"));
        assert_eq!(expected_hash(s, "other.tar.gz").as_deref(), Some("def"));
        assert!(expected_hash(s, "x").is_none());
    }
}
