//! `claude-notify-mqtt.exe install-hooks [settings.json]` / `uninstall-hooks`
//! Merges our hooks into Claude Code's user settings. Makes a backup
//! first, keeps all other entries, replaces only earlier entries of this tool (also its old name claude-melder).
//! Writes a report to stdout.

use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::PathBuf;

/// (event, hook argument, matcher)
const EVENTS: [(&str, &str, Option<&str>); 6] = [
    ("UserPromptSubmit", "prompt", None),
    ("Notification", "notification", None),
    ("Stop", "stop", None),
    // answering from the phone: these end at once unless switched on and away
    ("PermissionRequest", "permission", None),
    ("PreToolUse", "question", Some("AskUserQuestion")),
    ("Stop", "continue", None),
];

fn timeout(arg: &str) -> u32 {
    if matches!(arg, "permission" | "question" | "continue") { crate::config::ANSWER_WAIT_MAX + 60 } else { 5 }
}

fn default_path() -> PathBuf {
    crate::platform::claude_settings_path()
}

fn is_ours(handler: &Value) -> bool {
    handler
        .get("command")
        .and_then(|c| c.as_str())
        .is_some_and(|c| {
            let c = c.to_ascii_lowercase();
            c.contains("claude-notify-mqtt") || c.contains("claude-melder")
        })
}

/// Removes our handlers; drops matcher groups that become empty.
fn strip_ours(groups: &mut Vec<Value>) {
    for g in groups.iter_mut() {
        if let Some(hs) = g.get_mut("hooks").and_then(|h| h.as_array_mut()) {
            hs.retain(|h| !is_ours(h));
        }
    }
    groups.retain(|g| g.get("hooks").and_then(|h| h.as_array()).is_none_or(|a| !a.is_empty()));
}

pub fn merge(settings: &mut Value, exe: &str, install: bool) -> Result<(), String> {
    let root = settings.as_object_mut().ok_or("settings.json ist kein JSON-Objekt")?;
    let hooks = root.entry("hooks").or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks.as_object_mut().ok_or("\"hooks\" ist kein Objekt")?;
    // first remove all our entries (an event may hold several), then add
    for (event, _, _) in EVENTS {
        if let Some(g) = hooks.get_mut(event) {
            let groups = g.as_array_mut().ok_or(format!("hooks.{event} ist keine Liste"))?;
            strip_ours(groups);
        }
    }
    if install {
        for (event, arg, matcher) in EVENTS {
            let groups = hooks.entry(event).or_insert_with(|| Value::Array(vec![]));
            let groups = groups.as_array_mut().ok_or(format!("hooks.{event} ist keine Liste"))?;
            let mut g = json!({
                "hooks": [{
                    "type": "command",
                    "command": exe,
                    "args": ["hook", arg],
                    "timeout": timeout(arg)
                }]
            });
            if let Some(m) = matcher {
                g["matcher"] = json!(m);
            }
            groups.push(g);
        }
    }
    for (event, _, _) in EVENTS {
        if hooks.get(event).and_then(|g| g.as_array()).is_some_and(|a| a.is_empty()) {
            hooks.remove(event);
        }
    }
    if hooks.is_empty() {
        root.remove("hooks");
    }
    Ok(())
}

/// Registers the hooks in the default settings file (tray program, when
/// answering from the phone is switched on). Ok(true) = file changed.
pub fn ensure() -> Result<bool, String> {
    apply(true, &default_path()).map(|r| !r.starts_with("Keine Änderung"))
}

pub fn run(install: bool, path: Option<&str>) -> i32 {
    let mut out = std::io::stdout();
    let path = path.map(PathBuf::from).unwrap_or_else(default_path);
    match apply(install, &path) {
        Ok(rep) => {
            let _ = out.write_all(rep.as_bytes());
            0
        }
        Err(e) => {
            let _ = out.write_all(format!("FEHLER: {e}\n").as_bytes());
            1
        }
    }
}

fn apply(install: bool, path: &std::path::Path) -> Result<String, String> {
    let path = path.to_path_buf();
    (|| -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = exe.to_string_lossy().to_string();
        let before_text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let before: Value = serde_json::from_str(before_text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("settings.json ist kein gültiges JSON ({e}) – nichts geändert"))?;
        let mut after = before.clone();
        merge(&mut after, &exe, install)?;
        if after == before {
            return Ok(format!("Keine Änderung nötig: {}\n", path.display()));
        }
        // backup
        let stamp: String = crate::core::now_text()
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let mut report = String::new();
        if path.exists() {
            let bak = path.with_file_name(format!("settings.json.bak-claude-notify-mqtt-{stamp}"));
            std::fs::copy(&path, &bak).map_err(|e| format!("Sicherung fehlgeschlagen: {e}"))?;
            report.push_str(&format!("Sicherung: {}\n", bak.display()));
        }
        let text = serde_json::to_string_pretty(&after).map_err(|e| e.to_string())? + "\n";
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, &text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        report.push_str(&format!("Geändert: {}\n\n--- vorher\n{}\n--- nachher\n{}", path.display(), before_text.trim_end(), text));
        Ok(report)
    })()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_others_and_is_idempotent() {
        let mut s = json!({
            "model": "opus",
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "other.exe"}]}],
                "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "x"}]}]
            }
        });
        merge(&mut s, r"C:\p\claude-melder.exe", true).unwrap();
        let once = s.clone();
        merge(&mut s, r"C:\p\claude-melder.exe", true).unwrap();
        assert_eq!(s, once);
        assert_eq!(s["model"], "opus");
        assert_eq!(s["hooks"]["Stop"].as_array().unwrap().len(), 3);
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["command"], "other.exe");
        assert_eq!(s["hooks"]["Stop"][1]["hooks"][0]["args"][1], "stop");
        assert_eq!(s["hooks"]["Stop"][2]["hooks"][0]["args"][1], "continue");
        assert_eq!(s["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert_eq!(s["hooks"]["PreToolUse"][1]["matcher"], "AskUserQuestion");
        merge(&mut s, r"C:\p\claude-melder.exe", false).unwrap();
        assert_eq!(s["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(s["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
        assert!(s["hooks"].get("Notification").is_none());
    }
}
