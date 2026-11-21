//! `claude-notify-mqtt.exe hook <stop|notification|prompt>`
//! Reads the Claude Code hook JSON from stdin and hands the needed fields to
//! the running tray program. Never blocks Claude: always exit 0, hard limit ~0.9 s.

use crate::ipc::{self, HookMsg};
use std::io::Read;
use std::time::{Duration, Instant};

pub fn run(ev: &str) -> ! {
    let start = Instant::now();
    // Watchdog: whatever happens, end within ~0.9 s with exit code 0.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(900));
        std::process::exit(0);
    });

    let ev = match ev {
        "stop" | "notification" | "prompt" => ev.to_string(),
        _ => std::process::exit(0),
    };

    // stdin is read in a thread so a never-closed stdin can't hold us.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = std::io::stdin().take(8 * 1024 * 1024).read_to_end(&mut s);
        let _ = tx.send(s);
    });
    let raw = rx.recv_timeout(Duration::from_millis(500)).unwrap_or_default();
    let body = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw); // UTF-8 BOM
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();

    // Only what the tray needs. The user's prompt text is NOT forwarded.
    let mut last = s("last_assistant_message");
    if last.len() > 8000 {
        let mut cut = 8000;
        while !last.is_char_boundary(cut) {
            cut -= 1;
        }
        last.truncate(cut);
    }
    let msg = HookMsg {
        ev,
        session_id: s("session_id"),
        cwd: s("cwd"),
        transcript_path: s("transcript_path"),
        message: s("message"),
        notification_type: s("notification_type"),
        last_assistant_message: last,
    };
    if !ipc::send(&msg, start + Duration::from_millis(600)) {
        // no tray program: hook-only mode sends by itself, in a detached
        // process so Claude does not wait for the MQTT round trip
        let cfg = crate::config::load();
        if cfg.direct {
            if let Some(arg) = encode(&msg) {
                crate::platform::spawn_detached(&["direct", &arg]);
            }
        }
    }
    std::process::exit(0);
}

/// HookMsg as one command-line argument (base64 of the JSON).
pub fn encode(msg: &HookMsg) -> Option<String> {
    use base64::Engine;
    let mut m = msg.clone();
    // keep the command line short (Windows limit 32k chars)
    if m.last_assistant_message.len() > 4000 {
        m.last_assistant_message = crate::text::first_sentence(&m.last_assistant_message);
    }
    if !m.last_assistant_message.is_empty() {
        m.transcript_path.clear(); // only needed as fallback for old Claude Code
    }
    let j = serde_json::to_vec(&m).ok()?;
    Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(j))
}

pub fn decode(arg: &str) -> Option<HookMsg> {
    use base64::Engine;
    let b = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(arg.trim()).ok()?;
    serde_json::from_slice(&b).ok()
}
