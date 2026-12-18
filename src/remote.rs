//! Answering from the phone (opt-in, `remote_answer` + `away`).
//!
//! Three Claude Code hooks, all ending at once without output unless switched
//! on and away (the normal case: Claude shows its dialog as usual):
//! - `hook permission` (PermissionRequest): Allow / Deny.
//! - `hook question` (PreToolUse on AskUserQuestion): the options as buttons,
//!   or a text reply (number(s) or an own answer).
//! - `hook continue` (Stop): "done – continue?" with Continue / instruction / Done.
//!
//! Away: the request goes to `<base>/request`, the answer comes on
//! `<base>/answer/<id>` (random one-time id). No answer in time, away switched
//! off or no broker: no output, the normal behaviour on the PC.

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

/// Tools whose permission needs more than allow/deny: AskUserQuestion has its
/// own hook (`question`), plan approval stays on the PC.
const SKIP_TOOLS: [&str; 2] = ["AskUserQuestion", "ExitPlanMode"];

fn ms_since(t: Instant) -> u64 {
    t.elapsed().as_millis() as u64
}

/// Everything a remote hook needs once it is clear that it has to ask.
struct Ctx {
    cfg: Config,
    ids: Ids,
    v: Value,
    name: String,
    project: String,
    wait: u64,
    base_msg: HookMsg,
    start: Instant,
    limit: Arc<AtomicU64>,
}

impl Ctx {
    fn s(&self, k: &str) -> String {
        self.v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
    }
    /// Moves the watchdog out to `secs` (+5 s) from now.
    fn allow_secs(&self, secs: u64) {
        self.limit.store(ms_since(self.start) + secs * 1000 + 5000, Ordering::SeqCst);
    }
}

/// Watchdog, stdin, config. Exits (no output) unless remote answering is on
/// and the user is away, or the session is muted.
fn prepare() -> Ctx {
    let start = Instant::now();
    // Watchdog: normally ends after ~0.9 s; while waiting for the phone the
    // limit is moved out. Exit without output = normal behaviour on the PC.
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
    let cwd = s("cwd");
    let transcript = s("transcript_path");
    let project = if cwd.is_empty() { "?".to_string() } else { text::project_name(&cwd) };
    let title = if transcript.is_empty() {
        String::new()
    } else {
        text::scan_custom_title(&transcript, 0).0.map(|t| text::shorten(&t, 60)).unwrap_or_default()
    };
    let name = if title.is_empty() { project.clone() } else { title };
    if cfg.is_muted(&name) {
        std::process::exit(0);
    }
    let base_msg = HookMsg { session_id: s("session_id"), cwd, transcript_path: transcript, ..Default::default() };
    let ids = Ids::new(&cfg);
    Ctx { cfg, ids, v, name, project, wait, base_msg, start, limit }
}

fn print_and_exit(ctx: &Ctx, out: Option<Value>) -> ! {
    if let Some(o) = out {
        tell(&ctx.cfg, HookMsg { ev: "answered".into(), ..ctx.base_msg.clone() });
        let mut so = std::io::stdout();
        let _ = so.write_all(o.to_string().as_bytes());
        let _ = so.flush();
    }
    std::process::exit(0);
}

/// PermissionRequest: Allow / Deny.
pub fn run_permission() -> ! {
    let ctx = prepare();
    let tool = ctx.s("tool_name");
    if tool.is_empty() || SKIP_TOOLS.contains(&tool.as_str()) {
        std::process::exit(0);
    }
    let id = new_id();
    let detail = if ctx.cfg.send_details { details(&tool, ctx.v.get("tool_input").unwrap_or(&Value::Null)) } else { String::new() };
    let req = request_json(&ctx.ids, &id, &ctx.name, &ctx.project, &tool, &detail, ctx.wait);
    tell(&ctx.cfg, HookMsg { ev: "request".into(), message: req["message"].as_str().unwrap_or("").into(), ..ctx.base_msg.clone() });
    let answer = ask(&ctx, &id, &req, Duration::from_secs(ctx.wait), &|a| {
        let a = a.to_ascii_lowercase();
        a == "allow" || a == "deny"
    });
    let out = match answer.map(|a| a.to_ascii_lowercase()).as_deref() {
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
    print_and_exit(&ctx, out)
}

/// PreToolUse on AskUserQuestion: one phone question per question, the
/// answers go back to Claude as `updatedInput.answers`.
pub fn run_question() -> ! {
    let ctx = prepare();
    if ctx.s("tool_name") != "AskUserQuestion" {
        std::process::exit(0);
    }
    let input = ctx.v.get("tool_input").cloned().unwrap_or(Value::Null);
    let questions = input.get("questions").and_then(|q| q.as_array()).cloned().unwrap_or_default();
    if questions.is_empty() {
        std::process::exit(0);
    }
    // all questions together within the hook timeout
    let total = (ctx.wait * questions.len() as u64).min(config::ANSWER_WAIT_MAX as u64);
    ctx.allow_secs(total);
    let deadline = Instant::now() + Duration::from_secs(total);
    let mut answers = serde_json::Map::new();
    for q in &questions {
        let qtext = q.get("question").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let labels: Vec<String> = q
            .get("options")
            .and_then(|o| o.as_array())
            .map(|a| a.iter().filter_map(|o| o.get("label").and_then(|l| l.as_str()).map(String::from)).collect())
            .unwrap_or_default();
        let multi = q.get("multiSelect").and_then(|m| m.as_bool()).unwrap_or(false);
        let id = new_id();
        let req = question_json(&ctx.ids, &id, &ctx.name, &ctx.project, q, ctx.wait);
        tell(&ctx.cfg, HookMsg { ev: "request".into(), message: qtext.clone(), ..ctx.base_msg.clone() });
        let left = deadline.saturating_duration_since(Instant::now());
        let wait = left.min(Duration::from_secs(ctx.wait));
        let answer = ask(&ctx, &id, &req, wait, &|a| parse_choice(a, &labels, multi).is_some());
        match answer.and_then(|a| parse_choice(&a, &labels, multi)) {
            Some(a) => {
                answers.insert(qtext, Value::String(a));
            }
            // not answered: the questions appear on the PC as usual
            None => std::process::exit(0),
        }
    }
    let mut updated = input.clone();
    if let Some(o) = updated.as_object_mut() {
        o.insert("answers".into(), Value::Object(answers));
    }
    print_and_exit(
        &ctx,
        Some(json!({
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "allow",
                "permissionDecisionReason": i18n::c_reason_prefix().trim_end_matches([' ', ':']),
                "updatedInput": updated
            }
        })),
    )
}

/// Stop: "done – continue?". Continue / own instruction -> Claude goes on
/// (`decision: block` + reason); Done or no answer -> Claude stops as usual.
pub fn run_continue() -> ! {
    let ctx = prepare();
    let last = ctx.s("last_assistant_message");
    let msg = if ctx.cfg.send_details { text::excerpt_tail(&last, 400) } else { text::first_sentence(&last) };
    let id = new_id();
    let req = continue_json(&ctx.ids, &id, &ctx.name, &ctx.project, &msg, ctx.wait);
    tell(&ctx.cfg, HookMsg { ev: "request".into(), message: msg.clone(), ..ctx.base_msg.clone() });
    let answer = ask(&ctx, &id, &req, Duration::from_secs(ctx.wait), &|a| parse_continue(a).is_some());
    let out = match answer.and_then(|a| parse_continue(&a)) {
        Some(Some(reason)) => Some(json!({"decision": "block", "reason": reason})),
        _ => None,
    };
    print_and_exit(&ctx, out)
}

/// Phone answer to a question: "a<k>" = option k, "t:<text>" = number(s)
/// ("2", "1,3") or an own answer. Multi-select answers: labels joined by ", ".
pub fn parse_choice(a: &str, labels: &[String], multi: bool) -> Option<String> {
    let a = a.trim();
    if let Some(k) = a.strip_prefix('a').and_then(|k| k.parse::<usize>().ok()) {
        return labels.get(k).cloned();
    }
    let t = a.strip_prefix("t:")?.trim();
    if t.is_empty() {
        return None;
    }
    let nums: Vec<&str> = t.split([',', ';', ' ']).filter(|x| !x.is_empty()).collect();
    let picked: Option<Vec<String>> = nums
        .iter()
        .map(|n| n.trim_end_matches(['.', ')']).parse::<usize>().ok().filter(|n| *n >= 1).and_then(|n| labels.get(n - 1).cloned()))
        .collect();
    match picked {
        Some(p) if !p.is_empty() && (multi || p.len() == 1) => Some(p.join(", ")),
        _ => Some(t.to_string()),
    }
}

/// Phone answer to "continue?": Some(Some(reason)) = go on, Some(None) = done.
pub fn parse_continue(a: &str) -> Option<Option<String>> {
    let a = a.trim();
    match a {
        "continue" => Some(Some(i18n::c_reason_continue().to_string())),
        "stop" => Some(None),
        _ => {
            let t = a.strip_prefix("t:")?.trim();
            if t.is_empty() { None } else { Some(Some(format!("{}{t}", i18n::c_reason_prefix()))) }
        }
    }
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

fn base_json(kind: &str, id: &str, name: &str, project: &str, title: String, message: String, wait_s: u64, actions: Vec<Value>) -> Value {
    json!({
        "kind": kind,
        "id": id,
        "name": name,
        "project": project,
        "title": title,
        "message": message,
        "tag": format!("claude-req-{id}"),
        "expires": core::now_secs() + wait_s,
        "actions": actions,
    })
}

/// Text-input button (Android + iOS: `behavior: textInput`).
fn reply_action(pre: &str, id: &str, title: &str, hint: &str) -> Value {
    json!({
        "action": format!("{pre}{id}|reply"),
        "title": title,
        "behavior": "textInput",
        "textInputButtonTitle": title.trim_end_matches([' ', '…']),
        "textInputPlaceholder": hint,
    })
}

pub fn request_json(ids: &Ids, id: &str, name: &str, project: &str, tool: &str, detail: &str, wait_s: u64) -> Value {
    let message = if detail.is_empty() { i18n::r_wants(tool) } else { format!("{tool}: {detail}") };
    let pre = core::action_prefix(ids);
    let mut v = base_json(
        "permission",
        id,
        name,
        project,
        format!("🔐 {name}: {}", i18n::r_title()),
        message,
        wait_s,
        vec![
            json!({"action": format!("{pre}{id}|allow"), "title": i18n::r_allow()}),
            json!({"action": format!("{pre}{id}|deny"), "title": i18n::r_deny()}),
        ],
    );
    v["tool"] = json!(tool);
    v["detail"] = json!(detail);
    v
}

/// One AskUserQuestion question. Up to 3 single-choice options: one button
/// each (Android shows at most 3). Otherwise: the first 2 options as buttons
/// (single choice) plus a text reply for number(s) or an own answer.
pub fn question_json(ids: &Ids, id: &str, name: &str, project: &str, q: &Value, wait_s: u64) -> Value {
    let s = |k: &str| q.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let header = s("header");
    let multi = q.get("multiSelect").and_then(|m| m.as_bool()).unwrap_or(false);
    let opts: Vec<(String, String)> = q
        .get("options")
        .and_then(|o| o.as_array())
        .map(|a| {
            a.iter()
                .map(|o| {
                    let g = |k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                    (g("label"), g("description"))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut message = text::excerpt(&s("question"), 300);
    for (i, (label, desc)) in opts.iter().enumerate() {
        message.push_str(&format!("\n{}) {}", i + 1, text::shorten(&text::clean_message(label), 60)));
        let d = text::shorten(&text::clean_message(desc), 80);
        if !d.is_empty() {
            message.push_str(&format!(" – {d}"));
        }
    }
    let pre = core::action_prefix(ids);
    let button = |i: usize| json!({"action": format!("{pre}{id}|a{i}"), "title": text::shorten(&text::clean_message(&opts[i].0), 30)});
    let actions: Vec<Value> = if !multi && !opts.is_empty() && opts.len() <= 3 {
        (0..opts.len()).map(button).collect()
    } else {
        let mut a: Vec<Value> = if multi { vec![] } else { (0..opts.len().min(2)).map(button).collect() };
        a.push(reply_action(&pre, id, i18n::q_reply(), i18n::q_reply_hint()));
        a
    };
    let head = if header.trim().is_empty() { i18n::q_title().to_string() } else { text::shorten(&text::clean_message(&header), 30) };
    let mut v = base_json("question", id, name, project, format!("❓ {name}: {head}"), message, wait_s, actions);
    v["multi"] = json!(multi);
    v
}

pub fn continue_json(ids: &Ids, id: &str, name: &str, project: &str, msg: &str, wait_s: u64) -> Value {
    let pre = core::action_prefix(ids);
    base_json(
        "continue",
        id,
        name,
        project,
        format!("💬 {name}: {}", i18n::c_title()),
        if msg.is_empty() { i18n::c_title().to_string() } else { msg.to_string() },
        wait_s,
        vec![
            json!({"action": format!("{pre}{id}|continue"), "title": i18n::c_continue()}),
            reply_action(&pre, id, i18n::c_reply(), i18n::c_reply_hint()),
            json!({"action": format!("{pre}{id}|stop"), "title": i18n::c_stop()}),
        ],
    )
}

/// Publishes the request and waits for an answer `accept` likes. None = no answer.
fn ask(ctx: &Ctx, id: &str, req: &Value, wait: Duration, accept: &dyn Fn(&str) -> bool) -> Option<String> {
    let (cfg, ids) = (&ctx.cfg, &ctx.ids);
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
        // away switched off (back at the PC): stop waiting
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
                    let a = String::from_utf8_lossy(&p.payload).trim().to_string();
                    if accept(&a) {
                        answer = Some(a);
                        break;
                    }
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(_)) => {
                // broker unreachable: give up early so the PC isn't delayed for nothing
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

    fn ids() -> Ids {
        Ids { node: "pc".into(), pc: "PC".into(), base: "b/pc".into(), discovery_prefix: "homeassistant".into() }
    }

    #[test]
    fn question_buttons_and_reply() {
        let q3 = json!({"question": "Which DB?", "header": "DB", "multiSelect": false,
            "options": [{"label": "SQLite", "description": "file"}, {"label": "Postgres"}, {"label": "None"}]});
        let r = question_json(&ids(), "q1", "proj", "proj", &q3, 300);
        assert_eq!(r["kind"], "question");
        assert_eq!(r["actions"].as_array().unwrap().len(), 3);
        assert_eq!(r["actions"][1]["action"], "CLNM|pc|q1|a1");
        assert!(r["message"].as_str().unwrap().contains("1) SQLite – file"));
        let q4 = json!({"question": "Pick", "options": [{"label": "A"}, {"label": "B"}, {"label": "C"}, {"label": "D"}]});
        let r = question_json(&ids(), "q2", "p", "p", &q4, 300);
        let a = r["actions"].as_array().unwrap();
        assert_eq!(a.len(), 3);
        assert_eq!(a[2]["action"], "CLNM|pc|q2|reply");
        assert_eq!(a[2]["behavior"], "textInput");
        let qm = json!({"question": "Pick", "multiSelect": true, "options": [{"label": "A"}, {"label": "B"}]});
        let r = question_json(&ids(), "q3", "p", "p", &qm, 300);
        assert_eq!(r["actions"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn parses_answers() {
        let l: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_choice("a2", &l, false).as_deref(), Some("C"));
        assert_eq!(parse_choice("a9", &l, false), None);
        assert_eq!(parse_choice("t: 4", &l, false).as_deref(), Some("D"));
        assert_eq!(parse_choice("t:1, 3", &l, true).as_deref(), Some("A, C"));
        assert_eq!(parse_choice("t:1, 3", &l, false).as_deref(), Some("1, 3"));
        assert_eq!(parse_choice("t:lieber Redis", &l, false).as_deref(), Some("lieber Redis"));
        assert_eq!(parse_choice("t: ", &l, false), None);
        assert_eq!(parse_choice("allow", &l, false), None);
        assert_eq!(parse_continue("stop"), Some(None));
        assert!(parse_continue("continue").unwrap().is_some());
        assert!(parse_continue("t:mach die Tests").unwrap().unwrap().ends_with("mach die Tests"));
        assert_eq!(parse_continue("t:"), None);
        let r = continue_json(&ids(), "c1", "p", "p", "", 300);
        assert_eq!(r["actions"].as_array().unwrap().len(), 3);
        assert_eq!(r["actions"][0]["action"], "CLNM|pc|c1|continue");
    }
}
