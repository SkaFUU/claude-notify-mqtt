//! macOS and Linux.

use std::path::{Path, PathBuf};

pub fn config_base() -> PathBuf {
    if cfg!(target_os = "macos") {
        super::home().join("Library").join("Application Support")
    } else {
        match std::env::var_os("XDG_CONFIG_HOME") {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => super::home().join(".config"),
        }
    }
}

/// Per-user folder for small state files (hook-only mode).
pub fn state_base() -> PathBuf {
    if cfg!(target_os = "macos") {
        super::home().join("Library").join("Caches")
    } else {
        match std::env::var_os("XDG_STATE_HOME") {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => super::home().join(".local").join("state"),
        }
    }
}

/// Writes a file readable only by the user (mode 0600) – it may hold the password.
pub fn write_private(p: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)?;
    f.write_all(data)?;
    // existing files keep their mode – enforce it
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))
}

pub fn local_time_text() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

pub fn host_name() -> String {
    let mut buf = [0u8; 256];
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } == 0;
    let n = buf.iter().position(|b| *b == 0).unwrap_or(0);
    let name = if ok { String::from_utf8_lossy(&buf[..n]).into_owned() } else { String::new() };
    // "my-mac.local" / "host.example.com" -> first label
    let name = name.split('.').next().unwrap_or("").to_string();
    if name.is_empty() { "PC".into() } else { name }
}

pub fn ui_is_german() -> bool {
    for v in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(l) = std::env::var(v) {
            if !l.is_empty() {
                return l.to_ascii_lowercase().starts_with("de");
            }
        }
    }
    if cfg!(target_os = "macos") {
        // GUI apps on macOS usually have no LANG: ask the user defaults
        if let Ok(o) = std::process::Command::new("defaults").args(["read", "-g", "AppleLocale"]).output() {
            return String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().starts_with("de");
        }
    }
    false
}

pub fn protect(pw: &str) -> Option<String> {
    Some(pw.to_string())
}

pub fn unprotect(blob: &str) -> Option<String> {
    Some(blob.to_string())
}

// ---- autostart ----

#[cfg(target_os = "macos")]
fn autostart_file() -> PathBuf {
    super::home().join("Library/LaunchAgents/io.github.skafuu.claude-notify-mqtt.plist")
}

#[cfg(not(target_os = "macos"))]
fn autostart_file() -> PathBuf {
    config_base().join("autostart").join("claude-notify-mqtt.desktop")
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let f = autostart_file();
    if !on {
        return match std::fs::remove_file(&f) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    let exe = std::env::current_exe()?;
    let exe = exe.display().to_string();
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let text = if cfg!(target_os = "macos") {
        let esc = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n<dict>\n\
             \t<key>Label</key><string>io.github.skafuu.claude-notify-mqtt</string>\n\
             \t<key>ProgramArguments</key><array><string>{esc}</string></array>\n\
             \t<key>RunAtLoad</key><true/>\n\
             \t<key>ProcessType</key><string>Interactive</string>\n\
             </dict>\n</plist>\n"
        )
    } else {
        format!(
            "[Desktop Entry]\nType=Application\nName=Claude Notify MQTT\nExec=\"{exe}\"\n\
             X-GNOME-Autostart-enabled=true\nNoDisplay=true\n"
        )
    };
    std::fs::write(&f, text)
}

// ---- small UI helpers ----

pub fn message_box(t: &str) {
    eprintln!("{}: {t}", crate::APP_NAME);
}

/// No dialog toolkit here: the menu shows the choice instead.
pub fn confirm(_t: &str) -> bool {
    false
}

fn opener() -> &'static str {
    if cfg!(target_os = "macos") { "open" } else { "xdg-open" }
}

pub fn open_url(url: &str) {
    let _ = std::process::Command::new(opener()).arg(url).spawn();
}

/// Opens a file with the default application (text editor for config.json).
pub fn open_file(p: &Path) {
    let _ = std::process::Command::new(opener()).arg(p).spawn();
}

#[cfg(feature = "tray")]
pub fn set_clipboard(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text.to_string())).is_ok()
}

/// Starts this program again in its own session (not killed with the caller).
pub fn spawn_detached(args: &[&str]) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    spawn_detached_path(&exe, args)
}

pub fn spawn_detached_path(exe: &Path, args: &[&str]) -> bool {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .is_ok()
}

pub fn attach_console() {}

/// Input idle time: not available here (automatic "away" is Windows only).
pub fn idle_secs() -> Option<u64> {
    None
}
