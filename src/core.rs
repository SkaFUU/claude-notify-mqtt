//! Platform-independent logic shared by the tray programs and the hook-only
//! ("direct") mode: status machine, event decision, MQTT messages,
//! commands from Home Assistant, automation template.

use crate::config::Config;
use crate::i18n;
use crate::ipc::HookMsg;
use crate::mqtt::{self, Ids};
use crate::text;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;

/// One MQTT message to publish.
#[derive(Debug, Clone, PartialEq)]
pub struct Out {
    pub topic: String,
    pub payload: String,
    pub retain: bool,
}

fn out(topic: String, payload: impl Into<String>, retain: bool) -> Out {
    Out { topic, payload: payload.into(), retain }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Local time "YYYY-MM-DD HH:MM:SS".
pub fn now_text() -> String {
    crate::platform::local_time_text()
}

fn on_off(b: bool) -> &'static str {
    if b { "ON" } else { "OFF" }
}

/// Current status. Serializable so the hook-only mode can keep it in a file.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Core {
    /// MQTT value: idle | working | waiting | done
    pub status: String,
    pub project: String,
    /// session name given by the user in Claude Code ("" if not renamed)
    pub session_title: String,
    pub text: String,
    pub session: String,
    pub time: String,
    pub duration_min: Option<u64>,
    pub last_msg: String,
    /// session id -> prompt start (unix seconds)
    pub starts: HashMap<String, u64>,
    /// session id -> last status
    pub last_ev: HashMap<String, String>,
    /// session id -> (custom title, transcript bytes already scanned)
    pub titles: HashMap<String, (String, u64)>,
    /// session name -> last activity (for the session list in the menu)
    pub recent: HashMap<String, u64>,
}

impl Core {
    pub fn new() -> Core {
        Core { status: "idle".into(), time: now_text(), ..Default::default() }
    }

    /// Attributes of status and event. `title`/`message` are ready-made,
    /// translated texts for a push notification.
    pub fn attrs(&self) -> serde_json::Value {
        let word = i18n::status_word(&self.status);
        let icon = match self.status.as_str() {
            "done" => "✅ ",
            "waiting" => "⏳ ",
            _ => "",
        };
        let name = self.name();
        let title = if name.is_empty() { format!("{icon}Claude: {word}") } else { format!("{icon}{name}: {word}") };
        let message = if !self.text.is_empty() {
            self.text.clone()
        } else {
            match self.status.as_str() {
                "waiting" => i18n::s_default_waiting().into(),
                "done" => i18n::s_default_done().into(),
                _ => String::new(),
            }
        };
        json!({
            "project": self.project,
            "session_title": self.session_title,
            "name": name,
            "text": self.text,
            "session": self.session,
            "time": self.time,
            "duration_min": self.duration_min,
            "title": title,
            "message": message,
        })
    }

    /// What the user sees: the renamed session title, else the project name.
    pub fn name(&self) -> String {
        if self.session_title.is_empty() { self.project.clone() } else { self.session_title.clone() }
    }

    /// Updates the remembered custom title of a session (hook field or transcript).
    fn update_title(&mut self, m: &HookMsg) -> String {
        if m.session_id.is_empty() {
            return String::new();
        }
        let entry = self.titles.entry(m.session_id.clone()).or_insert((String::new(), 0));
        if !m.transcript_path.is_empty() {
            let (t, off) = text::scan_custom_title(&m.transcript_path, entry.1);
            entry.1 = off;
            if let Some(t) = t {
                entry.0 = t;
            }
        }
        if !m.session_title.trim().is_empty() {
            entry.0 = m.session_title.trim().to_string();
        }
        let t = text::shorten(&entry.0, 60);
        if self.titles.len() > 200 {
            self.titles.clear();
        }
        t
    }

    fn note_recent(&mut self, name: &str) {
        if name.is_empty() || name == "?" {
            return;
        }
        self.recent.insert(name.to_string(), now_secs());
        while self.recent.len() > 30 {
            let Some(oldest) = self.recent.iter().min_by_key(|(_, t)| **t).map(|(n, _)| n.clone()) else { break };
            self.recent.remove(&oldest);
        }
    }

    /// Session names active in the last 14 days, newest first (at most 15).
    pub fn recent_names(&self) -> Vec<String> {
        let now = now_secs();
        let mut v: Vec<(&String, &u64)> =
            self.recent.iter().filter(|(_, t)| now.saturating_sub(**t) < 14 * 24 * 3600).collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        v.into_iter().take(15).map(|(n, _)| n.clone()).collect()
    }

    pub fn status_msgs(&self, ids: &Ids) -> Vec<Out> {
        vec![
            out(ids.t("status"), self.status.clone(), true),
            out(ids.t("status/attributes"), self.attrs().to_string(), true),
        ]
    }

    /// All retained state topics (switches, number, status, last message).
    pub fn state_msgs(&self, cfg: &Config, ids: &Ids) -> Vec<Out> {
        let mut v = vec![
            out(ids.t(mqtt::SW_NOTIFY), on_off(cfg.enabled), true),
            out(ids.t(mqtt::SW_WAITING), on_off(cfg.notify_waiting), true),
            out(ids.t(mqtt::SW_DONE), on_off(cfg.notify_done), true),
            out(ids.t(mqtt::NUMBER_KEY), cfg.done_min.to_string(), true),
        ];
        if cfg.remote_answer {
            v.push(out(ids.t(mqtt::SW_AWAY), on_off(cfg.away), true));
        }
        v.extend(self.status_msgs(ids));
        let last = if self.last_msg.is_empty() { i18n::s_none_yet().to_string() } else { self.last_msg.clone() };
        v.push(out(ids.t("last_message"), last, true));
        v
    }

    /// Everything to publish right after connecting.
    /// `legacy`: also remove the HA device of the predecessor "claude-melder".
    pub fn connect_msgs(&self, cfg: &Config, ids: &Ids, legacy: bool, tray: bool) -> Vec<Out> {
        let mut v = vec![out(ids.avail(), "online", true)];
        if cfg.discovery {
            for (t, p) in mqtt::discovery(ids, cfg.direct, tray, cfg.remote_answer) {
                v.push(out(t, p, true));
            }
            if !cfg.remote_answer {
                v.push(out(mqtt::config_topic(ids, "switch", mqtt::SW_AWAY), "", true));
            }
        } else {
            for t in mqtt::discovery_removal(ids) {
                v.push(out(t, "", true));
            }
        }
        if legacy {
            for t in mqtt::legacy_topics(ids) {
                v.push(out(t, "", true));
            }
        }
        v.extend(self.state_msgs(cfg, ids));
        v
    }

    /// Handles a hook event. Returns the messages to publish.
    pub fn on_hook(&mut self, m: &HookMsg, cfg: &Config, ids: &Ids) -> Vec<Out> {
        let sid = m.session_id.clone();
        let project = if m.cwd.is_empty() { "?".to_string() } else { text::project_name(&m.cwd) };
        let short_sid: String = sid.chars().take(8).collect();
        let mut v = Vec::new();
        let real = matches!(m.ev.as_str(), "prompt" | "notification" | "stop" | "request" | "answered");
        let title = if real { self.update_title(m) } else { String::new() };
        if real {
            let name = if title.is_empty() { project.clone() } else { title.clone() };
            self.note_recent(&name);
            if cfg.is_muted(&name) {
                // muted session: keep the bookkeeping, publish nothing
                match m.ev.as_str() {
                    "prompt" => {
                        self.starts.insert(sid, now_secs());
                    }
                    "stop" => {
                        self.starts.remove(&sid);
                    }
                    _ => {}
                }
                return v;
            }
        }
        self.session_title = title;
        match m.ev.as_str() {
            "prompt" => {
                self.starts.insert(sid.clone(), now_secs());
                self.set_status(&mut v, ids, "working", &project, "", &short_sid, None);
            }
            "notification" => {
                // "waiting for your input" after an already reported finish: no 2nd message
                if m.notification_type == "idle_prompt" && self.last_ev.get(&sid).map(|s| s.as_str()) == Some("done") {
                    return v;
                }
                let txt = text::clean_message(&m.message);
                let dur = self.starts.get(&sid).map(|s| now_secs().saturating_sub(*s) / 60);
                self.set_status(&mut v, ids, "waiting", &project, &txt, &short_sid, dur);
                if cfg.enabled && cfg.notify_waiting {
                    v.push(self.event("waiting", ids));
                }
            }
            "stop" => {
                let txt = text::first_sentence(&m.last_assistant_message);
                let secs = self.starts.remove(&sid).map(|s| now_secs().saturating_sub(s));
                self.set_status(&mut v, ids, "done", &project, &txt, &short_sid, secs.map(|s| s / 60));
                // unknown duration (program started mid-task) counts as long enough
                let long_enough = secs.is_none_or(|s| s >= cfg.done_min as u64 * 60);
                // away with answering from the phone: the "continue?" question is the push
                let asks = cfg.remote_answer && cfg.away;
                if cfg.enabled && cfg.notify_done && long_enough && !asks {
                    v.push(self.event("done", ids));
                }
            }
            // a permission request went to the phone (the request itself is the
            // push, so no "waiting" event here)
            "request" => {
                let txt = text::clean_message(&m.message);
                let dur = self.starts.get(&sid).map(|s| now_secs().saturating_sub(*s) / 60);
                self.set_status(&mut v, ids, "waiting", &project, &txt, &short_sid, dur);
            }
            // answered from the phone: Claude goes on
            "answered" => {
                self.set_status(&mut v, ids, "working", &project, "", &short_sid, None);
            }
            "test-waiting" | "test-done" => {
                // test message: always sent, ignores the switches
                let kind = &m.ev[5..];
                let txt = if i18n::is_de() { "Testmeldung von Claude Notify MQTT" } else { "Test message from Claude Notify MQTT" };
                let project = if m.cwd.is_empty() { "test".to_string() } else { project };
                self.set_status(&mut v, ids, kind, &project, txt, "test", None);
                v.push(self.event(kind, ids));
            }
            _ => return v,
        }
        self.last_ev.insert(sid, self.status.clone());
        if self.last_ev.len() > 200 {
            self.last_ev.clear();
        }
        // forget very old prompt starts (crashed sessions)
        let now = now_secs();
        self.starts.retain(|_, s| now.saturating_sub(*s) < 7 * 24 * 3600);
        v
    }

    #[allow(clippy::too_many_arguments)]
    fn set_status(&mut self, v: &mut Vec<Out>, ids: &Ids, status: &str, project: &str, txt: &str, sid: &str, dur: Option<u64>) {
        self.status = status.into();
        self.project = project.into();
        self.text = txt.into();
        self.session = sid.into();
        self.time = now_text();
        self.duration_min = dur;
        v.extend(self.status_msgs(ids));
        if status != "working" {
            let word = i18n::status_word(status);
            let name = self.name();
            self.last_msg = if txt.is_empty() {
                format!("{name}: {word}")
            } else {
                text::shorten(&format!("{name}: {word} – {txt}"), 250)
            };
            v.push(out(ids.t("last_message"), self.last_msg.clone(), true));
        }
    }

    fn event(&self, kind: &str, ids: &Ids) -> Out {
        let mut a = self.attrs();
        a["event_type"] = json!(kind);
        out(ids.t("event"), a.to_string(), false)
    }
}

/// A command from Home Assistant (`<base>/<key>/set`). Changes `cfg` and
/// returns the state echo plus clearing of a retained command, or None.
pub fn apply_command(cfg: &mut Config, ids: &Ids, topic: &str, payload: &str) -> Option<Vec<Out>> {
    let rest = topic.strip_prefix(&format!("{}/", ids.base))?;
    let key = rest.strip_suffix("/set")?;
    let p = payload.trim();
    if p.is_empty() {
        return None; // our own clearing of a retained command
    }
    let state = if key == mqtt::NUMBER_KEY {
        let v = p.parse::<f64>().ok().filter(|v| v.is_finite())?;
        cfg.done_min = v.round().clamp(0.0, 240.0) as u32;
        cfg.done_min.to_string()
    } else {
        let on = match p.to_ascii_uppercase().as_str() {
            "ON" | "1" | "TRUE" => true,
            "OFF" | "0" | "FALSE" => false,
            _ => return None,
        };
        match key {
            mqtt::SW_NOTIFY => cfg.enabled = on,
            mqtt::SW_WAITING => cfg.notify_waiting = on,
            mqtt::SW_DONE => cfg.notify_done = on,
            mqtt::SW_AWAY if cfg.remote_answer => cfg.away = on,
            _ => return None,
        }
        on_off(on).to_string()
    };
    Some(vec![
        out(ids.t(key), state, true),
        // a command may have been sent retained (hook-only mode): consume it
        out(topic.to_string(), "", true),
    ])
}

/// State echo for a switch changed locally (menu).
pub fn switch_msg(cfg: &Config, ids: &Ids, key: &str) -> Out {
    let on = match key {
        mqtt::SW_NOTIFY => cfg.enabled,
        mqtt::SW_WAITING => cfg.notify_waiting,
        mqtt::SW_AWAY => cfg.away,
        _ => cfg.notify_done,
    };
    out(ids.t(key), on_off(on), true)
}

pub fn number_msg(cfg: &Config, ids: &Ids) -> Out {
    out(ids.t(mqtt::NUMBER_KEY), cfg.done_min.to_string(), true)
}

/// State of the HA update entity. `latest`: a newer, installable release.
pub fn update_msg(ids: &Ids, latest: Option<&crate::update::Release>, in_progress: bool) -> Out {
    let cur = crate::update::current();
    let releases = format!("https://github.com/{}/releases", crate::update::REPO);
    let j = match latest {
        Some(r) => json!({
            "installed_version": cur,
            "latest_version": r.version,
            "release_url": if r.url.is_empty() { releases } else { r.url.clone() },
            "release_summary": text::shorten(&r.notes, 250),
            "in_progress": in_progress,
        }),
        None => json!({
            "installed_version": cur,
            "latest_version": cur,
            "release_url": releases,
            "in_progress": in_progress,
        }),
    };
    out(ids.t(mqtt::UPDATE_KEY), j.to_string(), true)
}

/// Home Assistant automation template for this PC (YAML), ready to paste.
pub fn automation_yaml(ids: &Ids) -> String {
    automation_yaml_lang(ids, i18n::is_de())
}

fn automation_yaml_lang(ids: &Ids, de: bool) -> String {
    let ent = format!("event.claude_code_{}_event", ids.node);
    let (alias, desc, phone_hint) = if de {
        (
            "Claude Code → Handy",
            "Push, wenn Claude Code fertig ist oder auf Eingabe wartet",
            "# notify.mobile_app_DEIN_HANDY ersetzen (Entwicklerwerkzeuge → Aktionen → \"notify.mobile_app\")",
        )
    } else {
        (
            "Claude Code → phone",
            "Push when Claude Code is done or waiting for input",
            "# replace notify.mobile_app_YOUR_PHONE (Developer tools → Actions → \"notify.mobile_app\")",
        )
    };
    let phone = if de { "notify.mobile_app_DEIN_HANDY" } else { "notify.mobile_app_YOUR_PHONE" };
    format!(
        "alias: {alias}\n\
         description: {desc}\n\
         mode: queued\n\
         triggers:\n  \
           - trigger: state\n    \
             entity_id: {ent}\n    \
             not_from: [unavailable, unknown]\n    \
             not_to: [unavailable, unknown]\n\
         actions:\n  \
           {phone_hint}\n  \
           - action: {phone}\n    \
             data:\n      \
               title: \"{{{{ trigger.to_state.attributes.title }}}}\"\n      \
               message: \"{{{{ trigger.to_state.attributes.message }}}}\"\n      \
               data:\n        \
                 tag: \"claude-{{{{ trigger.to_state.attributes.project }}}}\"\n        \
                 priority: high\n        \
                 ttl: 0\n        \
                 push:\n          \
                   interruption-level: time-sensitive\n"
    )
}

/// Home Assistant automation for answering from the phone: shows each
/// permission request with buttons and sends the pressed button back.
pub fn answer_automation_yaml(ids: &Ids) -> String {
    answer_automation_yaml_lang(ids, i18n::is_de())
}

fn answer_automation_yaml_lang(ids: &Ids, de: bool) -> String {
    let (alias, desc, phone_hint, phone) = if de {
        (
            "Claude Code → Handy (Antworten)",
            "Claude Code am Handy beantworten – Freigaben, Auswahlfragen, weiter? (Claude Notify MQTT 0.6)",
            "# notify.mobile_app_DEIN_HANDY ersetzen (2×)",
            "notify.mobile_app_DEIN_HANDY",
        )
    } else {
        (
            "Claude Code → phone (answers)",
            "Answer Claude Code on the phone – permissions, choice questions, continue? (Claude Notify MQTT 0.6)",
            "# replace notify.mobile_app_YOUR_PHONE (2×)",
            "notify.mobile_app_YOUR_PHONE",
        )
    };
    let b = &ids.base;
    format!(
        "alias: {alias}\n\
description: {desc}\n\
mode: parallel\n\
triggers:\n\
\x20 - trigger: mqtt\n\
\x20   topic: {b}/request\n\
\x20   id: request\n\
\x20 - trigger: event\n\
\x20   event_type: mobile_app_notification_action\n\
\x20   id: action\n\
actions:\n\
\x20 {phone_hint}\n\
\x20 - choose:\n\
\x20     - conditions:\n\
\x20         - condition: trigger\n\
\x20           id: request\n\
\x20         - \"{{{{ trigger.payload_json.kind != 'closed' }}}}\"\n\
\x20       sequence:\n\
\x20         - action: {phone}\n\
\x20           data:\n\
\x20             title: \"{{{{ trigger.payload_json.title }}}}\"\n\
\x20             message: \"{{{{ trigger.payload_json.message }}}}\"\n\
\x20             data:\n\
\x20               tag: \"{{{{ trigger.payload_json.tag }}}}\"\n\
\x20               actions: \"{{{{ trigger.payload_json.actions }}}}\"\n\
\x20               priority: high\n\
\x20               ttl: 0\n\
\x20               push:\n\
\x20                 interruption-level: time-sensitive\n\
\x20     - conditions:\n\
\x20         - condition: trigger\n\
\x20           id: request\n\
\x20         - \"{{{{ trigger.payload_json.kind == 'closed' }}}}\"\n\
\x20       sequence:\n\
\x20         - action: {phone}\n\
\x20           data:\n\
\x20             message: clear_notification\n\
\x20             data:\n\
\x20               tag: \"{{{{ trigger.payload_json.tag }}}}\"\n\
\x20     - conditions:\n\
\x20         - condition: trigger\n\
\x20           id: action\n\
\x20         - \"{{{{ trigger.event.data.action.startswith('{prefix}') }}}}\"\n\
\x20       sequence:\n\
\x20         - action: mqtt.publish\n\
\x20           data:\n\
\x20             topic: \"{b}/answer/{{{{ trigger.event.data.action.split('|')[2] }}}}\"\n\
\x20             payload: >-\n\
\x20               {{% set a = trigger.event.data.action.split('|')[3] %}}{{{{ 't:' ~ (trigger.event.data.reply_text | default('')) if a == 'reply' else a }}}}\n",
        prefix = action_prefix(ids),
    )
}

/// Start of the action ids of the phone buttons of this PC: "CLNM|<node>|".
/// Full id: "CLNM|<node>|<request id>|allow" (node and id never contain "|").
pub fn action_prefix(ids: &Ids) -> String {
    format!("CLNM|{}|", ids.node)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Ids {
        Ids { node: "pc".into(), pc: "PC".into(), base: "b/pc".into(), discovery_prefix: "homeassistant".into() }
    }

    fn msg(ev: &str, sid: &str) -> HookMsg {
        HookMsg { ev: ev.into(), session_id: sid.into(), cwd: "/x/proj".into(), ..Default::default() }
    }

    fn events(v: &[Out]) -> Vec<String> {
        v.iter()
            .filter(|o| o.topic == "b/pc/event")
            .map(|o| serde_json::from_str::<serde_json::Value>(&o.payload).unwrap()["event_type"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn gating() {
        let ids = ids();
        let mut cfg = Config::default();
        let mut c = Core::new();
        // short work -> no "done" event
        c.on_hook(&msg("prompt", "s"), &cfg, &ids);
        assert!(events(&c.on_hook(&msg("stop", "s"), &cfg, &ids)).is_empty());
        // unknown start -> event
        assert_eq!(events(&c.on_hook(&msg("stop", "t"), &cfg, &ids)), ["done"]);
        // idle prompt after done: nothing at all
        let mut n = msg("notification", "t");
        n.notification_type = "idle_prompt".into();
        assert!(c.on_hook(&n, &cfg, &ids).is_empty());
        // permission prompt -> waiting
        n.notification_type = "permission_prompt".into();
        assert_eq!(events(&c.on_hook(&n, &cfg, &ids)), ["waiting"]);
        // switched off -> status yes, event no
        cfg.enabled = false;
        let v = c.on_hook(&n, &cfg, &ids);
        assert!(events(&v).is_empty());
        assert!(v.iter().any(|o| o.topic == "b/pc/status" && o.payload == "waiting"));
        // test message ignores switches
        assert_eq!(events(&c.on_hook(&msg("test-done", ""), &cfg, &ids)), ["done"]);
    }

    #[test]
    fn renamed_session_title() {
        let ids = ids();
        let cfg = Config::default();
        let mut c = Core::new();
        let dir = std::env::temp_dir().join("claude-notify-mqtt-test-core");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.jsonl");
        std::fs::write(&p, "{\"type\":\"custom-title\",\"customTitle\":\"AgrarOpen Planung\"}\n").unwrap();
        let mut m = msg("stop", "s");
        m.transcript_path = p.to_str().unwrap().into();
        let v = c.on_hook(&m, &cfg, &ids);
        let ev = v.iter().find(|o| o.topic == "b/pc/event").unwrap();
        let j: serde_json::Value = serde_json::from_str(&ev.payload).unwrap();
        assert!(j["title"].as_str().unwrap().contains("AgrarOpen Planung"));
        assert_eq!(j["project"], "proj");
        assert!(c.last_msg.starts_with("AgrarOpen Planung:"));
        // not renamed -> project name
        let v = c.on_hook(&msg("stop", "other"), &cfg, &ids);
        let ev = v.iter().find(|o| o.topic == "b/pc/event").unwrap();
        assert!(ev.payload.contains("\"title\":\"✅ proj:"));
    }

    #[test]
    fn muted_session_is_silent() {
        let ids = ids();
        let mut cfg = Config::default();
        cfg.set_muted("proj", true);
        let mut c = Core::new();
        assert!(c.on_hook(&msg("prompt", "s"), &cfg, &ids).is_empty());
        assert!(c.on_hook(&msg("stop", "s"), &cfg, &ids).is_empty());
        assert_eq!(c.status, "idle");
        assert_eq!(c.recent_names(), ["proj"]);
        // test messages are never muted
        assert_eq!(events(&c.on_hook(&msg("test-done", ""), &cfg, &ids)), ["done"]);
        cfg.set_muted("proj", false);
        assert_eq!(events(&c.on_hook(&msg("stop", "s"), &cfg, &ids)), ["done"]);
    }

    #[test]
    fn duration_from_stored_start() {
        let ids = ids();
        let cfg = Config::default();
        let mut c = Core::new();
        c.starts.insert("s".into(), now_secs() - 300);
        assert_eq!(events(&c.on_hook(&msg("stop", "s"), &cfg, &ids)), ["done"]);
        assert_eq!(c.duration_min, Some(5));
    }

    #[test]
    fn commands() {
        let ids = ids();
        let mut cfg = Config::default();
        let v = apply_command(&mut cfg, &ids, "b/pc/notify_done/set", "OFF").unwrap();
        assert!(!cfg.notify_done);
        assert_eq!(v[0], out("b/pc/notify_done".into(), "OFF", true));
        assert_eq!(v[1], out("b/pc/notify_done/set".into(), "", true));
        apply_command(&mut cfg, &ids, "b/pc/done_after_min/set", "7.4").unwrap();
        assert_eq!(cfg.done_min, 7);
        assert!(apply_command(&mut cfg, &ids, "b/pc/notify_done/set", "").is_none());
        assert!(apply_command(&mut cfg, &ids, "other/x/set", "ON").is_none());
    }

    #[test]
    fn automation_mentions_entity() {
        let y = automation_yaml(&ids());
        assert!(y.contains("entity_id: event.claude_code_pc_event"));
        assert!(y.contains("{{ trigger.to_state.attributes.title }}"));
    }

    /// Plain (unquoted) YAML values must not contain ": " or " #" – HA
    /// refuses the whole automation otherwise (bug in 0.6.0).
    #[test]
    fn automation_yaml_plain_values_parse() {
        for de in [true, false] {
            for y in [automation_yaml_lang(&ids(), de), answer_automation_yaml_lang(&ids(), de)] {
                for line in y.lines() {
                    let body = line.trim_start().trim_start_matches("- ");
                    if body.starts_with('#') || body.starts_with('{') {
                        continue;
                    }
                    if let Some((_, v)) = body.split_once(": ") {
                        if v.starts_with('"') || v.starts_with('>') {
                            continue;
                        }
                        assert!(!v.contains(": ") && !v.contains(" #"), "unquoted value: {line}");
                    }
                }
            }
        }
    }
}
