//! Settings in %APPDATA%\claude-notify-mqtt\config.json. The MQTT password is
//! stored encrypted with Windows DPAPI (only this Windows user can decrypt it).

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const APP_DIR: &str = "claude-notify-mqtt";
/// Folder of the predecessor "claude-melder" (settings are taken over once).
const OLD_DIR: &str = "claude-melder";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// DPAPI blob, base64. Never the plain password.
    pub password_dpapi: String,
    pub tls: bool,
    /// Empty = "claude_notify_mqtt/<pc>"
    pub topic_base: String,
    pub discovery: bool,
    pub discovery_prefix: String,
    pub enabled: bool,
    #[serde(alias = "notify_wartet")]
    pub notify_waiting: bool,
    #[serde(alias = "notify_fertig")]
    pub notify_done: bool,
    #[serde(alias = "fertig_min")]
    pub done_min: u32,
    /// set after old claude-melder discovery topics were removed once
    pub legacy_cleaned: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            host: "homeassistant.local".into(),
            port: 1883,
            user: String::new(),
            password_dpapi: String::new(),
            tls: false,
            topic_base: String::new(),
            discovery: true,
            discovery_prefix: "homeassistant".into(),
            enabled: true,
            notify_waiting: true,
            notify_done: true,
            done_min: 2,
            legacy_cleaned: false,
        }
    }
}

fn base_dir(name: &str) -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join(name)
}

pub fn dir() -> PathBuf {
    if let Ok(d) = std::env::var("CLAUDE_NOTIFY_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    base_dir(APP_DIR)
}

fn path() -> PathBuf {
    dir().join("config.json")
}

pub fn load() -> Config {
    let read = |p: PathBuf| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok());
    if let Some(c) = read(path()) {
        return c;
    }
    // take over the settings of the predecessor once
    if std::env::var("CLAUDE_NOTIFY_DIR").is_err() {
        if let Some(c) = read(base_dir(OLD_DIR).join("config.json")) {
            save(&c);
            return c;
        }
    }
    Config::default()
}

pub fn save(c: &Config) {
    let _ = std::fs::create_dir_all(dir());
    if let Ok(b) = serde_json::to_vec_pretty(c) {
        let tmp = path().with_extension("tmp");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, path());
        }
    }
}

impl Config {
    pub fn password(&self) -> String {
        if self.password_dpapi.is_empty() {
            return String::new();
        }
        base64::engine::general_purpose::STANDARD
            .decode(&self.password_dpapi)
            .ok()
            .and_then(|b| dpapi(&b, false))
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default()
    }

    pub fn set_password(&mut self, pw: &str) {
        self.password_dpapi = if pw.is_empty() {
            String::new()
        } else {
            dpapi(pw.as_bytes(), true)
                .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
                .unwrap_or_default()
        };
    }
}

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as HLOCAL) };
    Some(v)
}

// ---- autostart (HKCU\...\Run) ----

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn run_value_name() -> String {
    format!("Claude Notify MQTT{}", crate::ipc::instance_suffix())
}

pub fn autostart_enabled() -> bool {
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    hk.open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(run_value_name()))
        .is_ok()
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (k, _) = hk.create_subkey(RUN_KEY)?;
    if on {
        let exe = std::env::current_exe()?;
        k.set_value(run_value_name(), &format!("\"{}\"", exe.display()))
    } else {
        match k.delete_value(run_value_name()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dpapi_roundtrip() {
        let mut c = super::Config::default();
        c.set_password("geheim äöü");
        assert!(!c.password_dpapi.contains("geheim"));
        assert_eq!(c.password(), "geheim äöü");
    }
}
