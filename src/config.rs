//! Settings file `config.json`:
//!   Windows: %APPDATA%\claude-notify-mqtt\
//!   macOS:   ~/Library/Application Support/claude-notify-mqtt/
//!   Linux:   $XDG_CONFIG_HOME/claude-notify-mqtt/ (~/.config/…)
//! The MQTT password: Windows keeps it encrypted with DPAPI (`password_dpapi`).
//! On macOS/Linux it is the `password` field; the file is created with mode 0600.
//! A plain `password` written into the file on Windows is encrypted on next start.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const APP_DIR: &str = "claude-notify-mqtt";
/// Folder of the predecessor "claude-melder" (Windows; settings are taken over once).
const OLD_DIR: &str = "claude-melder";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// macOS/Linux: the password. Windows: only as input, moved to password_dpapi.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Windows: DPAPI blob, base64.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub password_dpapi: String,
    pub tls: bool,
    /// Empty = "claude_notify_mqtt/<pc>"
    pub topic_base: String,
    pub discovery: bool,
    pub discovery_prefix: String,
    /// Hook-only mode: if no tray program runs, the hook sends by itself.
    pub direct: bool,
    pub enabled: bool,
    #[serde(alias = "notify_wartet")]
    pub notify_waiting: bool,
    #[serde(alias = "notify_fertig")]
    pub notify_done: bool,
    #[serde(alias = "fertig_min")]
    pub done_min: u32,
    /// set after old claude-melder discovery topics were removed once
    pub legacy_cleaned: bool,
    /// session names (renamed title or project) that send no notifications
    pub muted_sessions: Vec<String>,
    /// look for a new version on GitHub (tray program, every 6 h)
    pub update_check: bool,
    /// install new versions by itself (tray program, while Claude is not working)
    pub auto_update: bool,
    /// opt-in: while `away`, permission requests wait for an answer from Home Assistant
    pub remote_answer: bool,
    /// away from the PC: permission requests go to the phone (only with `remote_answer`)
    pub away: bool,
    /// also send the command / file name of a request (masked, shortened)
    pub send_details: bool,
    /// how long a request waits for the phone, then the normal dialog on the PC appears
    pub answer_wait_s: u32,
    /// tray program (Windows): away automatically after this many minutes without input (0 = off)
    pub away_idle_min: u32,
}

pub const ANSWER_WAIT_MIN: u32 = 30;
pub const ANSWER_WAIT_MAX: u32 = 1800;

impl Default for Config {
    fn default() -> Self {
        Config {
            host: "homeassistant.local".into(),
            port: 1883,
            user: String::new(),
            password: String::new(),
            password_dpapi: String::new(),
            tls: false,
            topic_base: String::new(),
            discovery: true,
            discovery_prefix: "homeassistant".into(),
            // no tray program on macOS/Linux servers is common; on Windows the tray is the default
            direct: !cfg!(windows),
            enabled: true,
            notify_waiting: true,
            notify_done: true,
            done_min: 2,
            legacy_cleaned: false,
            muted_sessions: Vec::new(),
            update_check: true,
            auto_update: false,
            remote_answer: false,
            away: false,
            send_details: false,
            answer_wait_s: 300,
            away_idle_min: 0,
        }
    }
}

fn base_dir(name: &str) -> PathBuf {
    crate::platform::config_base().join(name)
}

pub fn dir() -> PathBuf {
    if let Ok(d) = std::env::var("CLAUDE_NOTIFY_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    base_dir(APP_DIR)
}

pub fn path() -> PathBuf {
    dir().join("config.json")
}

fn read(p: PathBuf) -> Option<Config> {
    let b = std::fs::read(p).ok()?;
    let t = String::from_utf8_lossy(&b);
    serde_json::from_str::<Config>(t.trim_start_matches('\u{feff}')).ok()
}

/// Loads the settings (defaults if missing or unreadable).
pub fn load() -> Config {
    let mut c = match read(path()) {
        Some(c) => c,
        None => {
            // take over the settings of the predecessor once (Windows)
            let old = if cfg!(windows) && std::env::var("CLAUDE_NOTIFY_DIR").is_err() {
                read(base_dir(OLD_DIR).join("config.json"))
            } else {
                None
            };
            match old {
                Some(mut c) => {
                    c.direct = false;
                    save(&c);
                    c
                }
                None => Config::default(),
            }
        }
    };
    if cfg!(windows) && !c.password.is_empty() {
        let pw = std::mem::take(&mut c.password);
        c.set_password(&pw);
        save(&c);
    }
    c
}

#[cfg_attr(windows, allow(dead_code))]
pub fn exists() -> bool {
    path().exists()
}

pub fn save(c: &Config) {
    let _ = std::fs::create_dir_all(dir());
    if let Ok(b) = serde_json::to_vec_pretty(c) {
        let tmp = path().with_extension("tmp");
        if crate::platform::write_private(&tmp, &b).is_ok() {
            let _ = std::fs::rename(&tmp, path());
        }
    }
}

impl Config {
    pub fn password(&self) -> String {
        if cfg!(windows) && !self.password_dpapi.is_empty() {
            return crate::platform::unprotect(&self.password_dpapi).unwrap_or_default();
        }
        self.password.clone()
    }

    pub fn has_password(&self) -> bool {
        !self.password.is_empty() || !self.password_dpapi.is_empty()
    }

    pub fn set_password(&mut self, pw: &str) {
        if cfg!(windows) {
            self.password.clear();
            self.password_dpapi = if pw.is_empty() { String::new() } else { crate::platform::protect(pw).unwrap_or_default() };
        } else {
            self.password = pw.to_string();
            self.password_dpapi.clear();
        }
    }

    /// Applies `key=value` (for `claude-notify-mqtt config set …`).
    pub fn set_kv(&mut self, key: &str, val: &str) -> Result<(), String> {
        let b = |v: &str| match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" | "ja" => Ok(true),
            "0" | "false" | "off" | "no" | "nein" => Ok(false),
            _ => Err(format!("{key}: true/false erwartet / expected")),
        };
        match key {
            "host" => self.host = val.trim().into(),
            "port" => self.port = val.trim().parse().map_err(|_| "port: number expected".to_string())?,
            "user" => self.user = val.trim().into(),
            "password" => self.set_password(val),
            "tls" => self.tls = b(val)?,
            "topic_base" => self.topic_base = val.trim().trim_end_matches('/').into(),
            "discovery" => self.discovery = b(val)?,
            "discovery_prefix" => self.discovery_prefix = val.trim().trim_end_matches('/').into(),
            "direct" => self.direct = b(val)?,
            "enabled" | "notifications" => self.enabled = b(val)?,
            "notify_waiting" => self.notify_waiting = b(val)?,
            "notify_done" => self.notify_done = b(val)?,
            "done_min" | "done_after_min" => {
                self.done_min = val.trim().parse::<u32>().map_err(|_| "done_min: number expected".to_string())?.min(240)
            }
            "muted_sessions" => {
                self.muted_sessions = val.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
            }
            "update_check" => self.update_check = b(val)?,
            "auto_update" => self.auto_update = b(val)?,
            "remote_answer" => self.remote_answer = b(val)?,
            "away" => self.away = b(val)?,
            "send_details" => self.send_details = b(val)?,
            "answer_wait_s" => {
                self.answer_wait_s = val
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| "answer_wait_s: number expected".to_string())?
                    .clamp(ANSWER_WAIT_MIN, ANSWER_WAIT_MAX)
            }
            "away_idle_min" => {
                self.away_idle_min = val.trim().parse::<u32>().map_err(|_| "away_idle_min: number expected".to_string())?.min(240)
            }
            _ => return Err(format!("unknown key: {key}")),
        }
        Ok(())
    }

    pub fn is_muted(&self, name: &str) -> bool {
        !name.is_empty() && self.muted_sessions.iter().any(|m| m == name)
    }

    /// Mutes or unmutes a session name. Returns true if something changed.
    pub fn set_muted(&mut self, name: &str, muted: bool) -> bool {
        let name = name.trim();
        if name.is_empty() || self.is_muted(name) == muted {
            return false;
        }
        if muted {
            self.muted_sessions.push(name.to_string());
        } else {
            self.muted_sessions.retain(|m| m != name);
        }
        true
    }

    /// Printable settings (password hidden).
    pub fn show(&self) -> String {
        let mut c = self.clone();
        let has = c.has_password();
        c.password = if has { "********".into() } else { String::new() };
        c.password_dpapi.clear();
        serde_json::to_string_pretty(&c).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip() {
        let mut c = Config::default();
        c.set_password("geheim äöü");
        if cfg!(windows) {
            assert!(c.password.is_empty());
            assert!(!c.password_dpapi.contains("geheim"));
        }
        assert_eq!(c.password(), "geheim äöü");
    }

    #[test]
    fn old_field_names_and_kv() {
        let c: Config = serde_json::from_str(r#"{"notify_wartet":false,"fertig_min":7}"#).unwrap();
        assert!(!c.notify_waiting);
        assert_eq!(c.done_min, 7);
        let mut c = Config::default();
        c.set_kv("direct", "true").unwrap();
        c.set_kv("port", "8883").unwrap();
        assert!(c.direct);
        assert_eq!(c.port, 8883);
        assert!(c.set_kv("nope", "1").is_err());
        assert!(!c.show().contains("geheim"));
    }
}
