//! Answering from the phone (opt-in, `remote_answer` + `away`).
//!
//! `claude-notify-mqtt hook permission` is Claude Code's PermissionRequest hook.
//! Not away (the normal case): it ends at once without output, Claude shows
//! its dialog as usual. Away: it publishes the request to `<base>/request`,
//! waits for `allow`/`deny` on `<base>/answer/<id>` (random one-time id) and
//! returns the decision to Claude. No answer in time, away switched off or
//! no broker: no output, the normal dialog on the PC appears.

use crate::config::{self, Config};
use crate::core;
use crate::i18n;
use crate::ipc::{self, HookMsg};
use crate::mqtt::Ids;
use crate::text;
use rumqttc::{Client, Event, MqttOptions, Packet, QoS, Transport};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Tools whose permission needs more than allow/deny (answers, plans): left to the PC.
const SKIP_TOOLS: [&str; 2] = ["AskUserQuestion", "ExitPlanMode"];

fn ms_since(t: Instant) -> u64 {
    t.elapsed().as_millis() as u64
}

pub fn run_permission() -> ! {
    let start = Instant::now();
    // Watchdog: normally ends after ~0.9 s; while waiting for the phone the
    // limit is moved out. Exit without output = normal dialog on the PC.
    let limit = Arc::new(AtomicU64::new(900));
    {
        let limit = limit.clone();
        std::thread::spawn(move || loop {
            if ms_since(start) > limit.load(Ordering::SeqCst) {
                std::process::exit(0);
            }
            std::thread::sleep(Duration::from_millis(50));
        });
    }

    // stdin first (Claude writes it in any case), in a thread so it can't hold us
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = std::io::stdin().take(8 * 1024 * 1024).read_to_end(&mut s);
        let _ = tx.send(s);
    });
    let raw = rx.recv_timeout(Duration::from_millis(500)).unwrap_or_default();

    let cfg = config::load();
    if !cfg.remote_answer || !cfg.away || cfg.host.trim().is_empty() {
        std::process::exit(0);
    }
    let wait = cfg.answer_wait_s.clamp(config::ANSWER_WAIT_MIN, config::ANSWER_WAIT_MAX) as u64;
    limit.store(ms_since(start) + wait * 1000 + 5000, Ordering::SeqCst);
    let body = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw);
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let tool = s("tool_name");
    if tool.is_empty() || SKIP_TOOLS.contains(&tool.as_str()) {
        std::process::exit(0);
    }
    let cwd = s("cwd");
    let transcript = s("transcript_path");
    let project = if cwd.is_empty() { "?".to_string() } else { text::project_name(&cwd) };
    let title = if transcript.is_empty() {
        String::new()
    } else {
        text::scan_custom_title(&transcript, 0).0.map(|t| text::shorten(&t, 60)).unwrap_or_default()
    };
    let name = if title.is_empty() { project.clone() } else { title.clone() };
    if cfg.is_muted(&name) {
        std::process::exit(0);
    }

    let ids = Ids::new(&cfg);
    let id = new_id();
    let detail = if cfg.send_details { details(&tool, v.get("tool_input").unwrap_or(&Value::Null)) } else { String::new() };
    let req = request_json(&ids, &id, &name, &project, &tool, &detail, wait);

    // status "waiting" in the tray program (or hook-only mode)
    let base_msg = HookMsg {
        session_id: s("session_id"),
        cwd: cwd.clone(),
        transcript_path: transcript.clone(),
        ..Default::default()
    };
    tell(&cfg, HookMsg { ev: "request".into(), message: req["message"].as_str().unwrap_or("").into(), ..base_msg.clone() });

    let answer = ask(&cfg, &ids, &id, &req, Duration::from_secs(wait));
    let out = match answer.as_deref() {
        Some("allow") => Some(json!({
            "hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}
        })),
        Some("deny") => Some(json!({
            "hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {
                "behavior": "deny", "message": i18n::r_denied_msg()
            }}
        })),
        _ => None,
    };
    if let Some(o) = out {
        tell(&cfg, HookMsg { ev: "answered".into(), ..base_msg });
        let mut so = std::io::stdout();
        let _ = so.write_all(o.to_string().as_bytes());
        let _ = so.flush();
    }
    std::process::exit(0);
}

/// Hands a status message to the tray program, or sends it in hook-only mode.
fn tell(cfg: &Config, m: HookMsg) {
    if !ipc::send(&m, Instant::now() + Duration::from_millis(300)) && cfg.direct {
        if let Some(arg) = crate::hook::encode(&m) {
            crate::platform::spawn_detached(&["direct", &arg]);
        }
    }
}

/// 128-bit random hex id (std's RandomState is seeded from the OS).
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..2u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u8(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

pub fn request_json(ids: &Ids, id: &str, name: &str, project: &str, tool: &str, detail: &str, wait_s: u64) -> Value {
    let message = if detail.is_empty() { i18n::r_wants(tool) } else { format!("{tool}: {detail}") };
    let pre = core::action_prefix(ids);
    json!({
        "kind": "permission",
        "id": id,
        "name": name,
        "project": project,
        "tool": tool,
        "detail": detail,
        "title": format!("🔐 {name}: {}", i18n::r_title()),
        "message": message,
        "tag": format!("claude-req-{id}"),
        "expires": core::now_secs() + wait_s,
        "actions": [
            {"action": format!("{pre}{id}|allow"), "title": i18n::r_allow()},
            {"action": format!("{pre}{id}|deny"), "title": i18n::r_deny()},
        ],
    })
}

/// Publishes the request and waits for the answer. None = no (valid) answer.
fn ask(cfg: &Config, ids: &Ids, id: &str, req: &Value, wait: Duration) -> Option<String> {
    let deadline = Instant::now() + wait;
    let mut o = MqttOptions::new(format!("claude-notify-mqtt-{}-req-{}", ids.node, std::process::id()), cfg.host.trim(), cfg.port);
    o.set_keep_alive(Duration::from_secs(20));
    o.set_clean_session(true);
    if !cfg.user.trim().is_empty() {
        o.set_credentials(cfg.user.clone(), cfg.password());
    }
    if cfg.tls {
        o.set_transport(Transport::tls_with_config(rumqttc::TlsConfiguration::Native));
    }
    let (client, mut conn) = Client::new(o, 64);
    let answer_topic = ids.t(&format!("answer/{id}"));
    let req_topic = ids.t("request");
    let mut published = false;
    let mut answer = None;
    let mut last_cfg_check = Instant::now();
    let mut connect_errors = 0;
    while Instant::now() < deadline {
        // away switched off (back at the PC): stop waiting, the dialog appears
        if last_cfg_check.elapsed() > Duration::from_secs(1) {
            last_cfg_check = Instant::now();
            let c = config::load();
            if !c.away || !c.remote_answer {
                break;
            }
        }
        match conn.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(Event::Incoming(Packet::ConnAck(a)))) => {
                if a.code != rumqttc::ConnectReturnCode::Success {
                    return None;
                }
                // (re)subscribe after every connect (clean session)
                let _ = client.subscribe(&answer_topic, QoS::AtLeastOnce);
            }
            Ok(Ok(Event::Incoming(Packet::SubAck(_)))) => {
                if !published {
                    published = true;
                    let _ = client.publish(&req_topic, QoS::AtLeastOnce, false, req.to_string().into_bytes());
                }
            }
            Ok(Ok(Event::Incoming(Packet::Publish(p)))) => {
                if p.topic == answer_topic {
                    let a = String::from_utf8_lossy(&p.payload).trim().to_ascii_lowercase();
                    if a == "allow" || a == "deny" {
                        answer = Some(a);
                        break;
                    }
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(_)) => {
                // broker unreachable: give up early so the PC dialog isn't delayed for nothing
                connect_errors += 1;
                if !published && connect_errors >= 3 {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(_) => {}
        }
    }
    // remove the notification on the phone (answered, timed out or back at the PC)
    if published {
        let closed = json!({"kind": "closed", "id": id, "tag": req["tag"]});
        let _ = client.publish(&req_topic, QoS::AtLeastOnce, false, closed.to_string().into_bytes());
        let _ = client.disconnect();
        let until = Instant::now() + Duration::from_millis(800);
        while Instant::now() < until {
            match conn.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(Event::Outgoing(rumqttc::Outgoing::Disconnect))) | Ok(Err(_)) => break,
                _ => {}
            }
        }
    }
    answer
}

/// What the request is about, only with `send_details`: command (secrets
/// masked, paths reduced to file names), file name, or web host. Max 150 chars.
pub fn details(tool: &str, input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let d = match tool {
        "Bash" | "PowerShell" => mask_command(&s("command")),
        "Edit" | "Write" | "Read" | "MultiEdit" | "NotebookEdit" => {
            let p = if s("file_path").is_empty() { s("notebook_path") } else { s("file_path") };
            p.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("").to_string()
        }
        "WebFetch" => host_of(&s("url")),
        "WebSearch" => s("query"),
        _ => String::new(),
    };
    text::shorten(&d.split_whitespace().collect::<Vec<_>>().join(" "), 150)
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.rsplit('@').next().unwrap_or("").to_string()
}

const SECRET_WORDS: [&str; 9] = ["pass", "pwd", "token", "secret", "key", "auth", "cred", "bearer", "cookie"];

/// Masks likely secrets in a command line; paths -> file names, URLs -> host.
pub fn mask_command(cmd: &str) -> String {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut mask_next = false;
    for w in words {
        let lw = w.to_ascii_lowercase();
        let bare = lw.trim_matches(|c| "\"'".contains(c));
        if mask_next {
            // "Authorization: Bearer <token>": the scheme stays, the token goes
            if bare == "bearer" || bare == "basic" {
                out.push(w.to_string());
            } else {
                out.push("•••".into());
                mask_next = false;
            }
            continue;
        }
        if lw.contains("://") {
            let lead: String = w.chars().take_while(|c| "\"'(".contains(*c)).collect();
            out.push(format!("{lead}{}", host_of(w.trim_start_matches(|c| "\"'(".contains(c)))));
            continue;
        }
        // --password xyz, -p xyz, Authorization: Bearer xyz, -H "Authorization: …"
        if bare.starts_with('-') && SECRET_WORDS.iter().any(|k| bare.contains(k)) && !bare.contains('=') || bare == "-p" {
            out.push(w.to_string());
            mask_next = true;
            continue;
        }
        if bare.ends_with(':') && SECRET_WORDS.iter().any(|k| bare.contains(k)) || bare == "bearer" || bare == "basic" {
            out.push(w.to_string());
            mask_next = true;
            continue;
        }
        // key=value with a secret-like key
        if let Some((k, _)) = w.split_once('=') {
            let lk = k.to_ascii_lowercase();
            if SECRET_WORDS.iter().any(|s| lk.contains(s)) {
                out.push(format!("{k}=•••"));
                continue;
            }
        }
        if looks_random(w) {
            out.push("•••".into());
            continue;
        }
        out.push(text::scrub_path(w));
    }
    out.join(" ")
}

/// Long token mixing letters and digits (API keys, hashes, passwords).
fn looks_random(w: &str) -> bool {
    let t = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    t.len() >= 20
        && t.chars().all(|c| c.is_ascii_alphanumeric() || "-_+/=.".contains(c))
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| c.is_ascii_alphabetic())
        && !t.contains('/')
        && !t.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_secrets() {
        let m = mask_command("curl -H 'Authorization: Bearer abc123' -u x --password hunter2 https://user:pw@example.com/api?k=1");
        assert!(!m.contains("abc123"), "{m}");
        assert!(!m.contains("hunter2"), "{m}");
        assert!(!m.contains("user:pw"), "{m}");
        assert!(m.contains("example.com"), "{m}");
        // the mask must survive the markdown cleanup of the status text
        assert!(crate::text::clean_message(&m).contains("•••"), "{m}");
        let m = mask_command("mysql -p s3cret TOKEN=xyz123 API_KEY=foo ghp_a1b2c3d4e5f6g7h8i9j0k1l2");
        assert!(!m.contains("s3cret") && !m.contains("xyz123") && !m.contains("foo") && !m.contains("ghp_"), "{m}");
        assert_eq!(mask_command("git push origin main"), "git push origin main");
        let m = mask_command(r"type C:\Users\me\secret\notes.txt");
        assert_eq!(m, "type notes.txt");
    }

    #[test]
    fn details_per_tool() {
        assert_eq!(details("Edit", &json!({"file_path": r"C:\x\y\main.rs"})), "main.rs");
        assert_eq!(details("WebFetch", &json!({"url": "https://docs.example.com/a?b"})), "docs.example.com");
        assert_eq!(details("mcp__x__y", &json!({"a": "b"})), "");
    }

    #[test]
    fn request_has_buttons() {
        let ids = Ids { node: "pc".into(), pc: "PC".into(), base: "b/pc".into(), discovery_prefix: "homeassistant".into() };
        let r = request_json(&ids, "ab12", "proj", "proj", "Bash", "", 300);
        assert_eq!(r["actions"][0]["action"], "CLNM|pc|ab12|allow");
        assert_eq!(r["actions"][1]["action"], "CLNM|pc|ab12|deny");
        assert_eq!(r["tag"], "claude-req-ab12");
        assert!(r["message"].as_str().unwrap().contains("Bash"));
        let id = new_id();
        assert_eq!(id.len(), 32);
        assert_ne!(id, new_id());
    }
}
