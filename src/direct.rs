//! Hook-only ("direct") mode: no background program. One short MQTT session
//! per event: connect, read retained commands from Home Assistant, publish
//! status/event, disconnect. State between events lives in a small file.

use crate::config;
use crate::core::{self, Core, Out};
use crate::ipc::HookMsg;
use crate::mqtt::{self, Ids};
use rumqttc::{Client, Event, MqttOptions, Outgoing, Packet, QoS, Transport};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct State {
    core: Option<Core>,
    /// hash of the last published discovery config
    discovery_hash: u64,
    discovery_time: u64,
}

fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("CLAUDE_NOTIFY_DIR") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    crate::platform::state_base().join(config::APP_DIR)
}

/// Exclusive lock so parallel hooks (several sessions) don't mix up the state.
fn lock(dir: &std::path::Path, deadline: Instant) -> Option<File> {
    let f = File::create(dir.join("state.lock")).ok()?;
    loop {
        match f.try_lock() {
            Ok(()) => return Some(f),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
}

fn hash(s: &str) -> u64 {
    // FNV-1a, stable across runs
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Runs one event. Returns a human-readable result (for the `test` command).
pub fn run(mut msg: HookMsg) -> Result<String, String> {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(10);
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let _lock = lock(&dir, deadline).ok_or("state locked")?;
    let state_file = dir.join("state.json");
    let mut st: State = std::fs::read(&state_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut core = st.core.take().unwrap_or_else(Core::new);

    if msg.ev == "stop" && msg.last_assistant_message.is_empty() && !msg.transcript_path.is_empty() {
        std::thread::sleep(Duration::from_millis(300));
        msg.last_assistant_message = crate::text::last_assistant_text(&msg.transcript_path).unwrap_or_default();
    }

    let mut cfg = config::load();
    if cfg.host.trim().is_empty() {
        return Err("no broker configured".into());
    }
    let ids = Ids::new(&cfg);
    let mut o = MqttOptions::new(
        format!("claude-notify-mqtt-{}-{}", ids.node, std::process::id()),
        cfg.host.trim(),
        cfg.port,
    );
    o.set_keep_alive(Duration::from_secs(10));
    o.set_clean_session(true);
    if !cfg.user.trim().is_empty() {
        o.set_credentials(cfg.user.clone(), cfg.password());
    }
    if cfg.tls {
        o.set_transport(Transport::tls_with_config(rumqttc::TlsConfiguration::Native));
    }
    let (client, mut conn) = Client::new(o, 256);
    let set_filter = ids.t("+/set");
    client.subscribe(&set_filter, QoS::AtLeastOnce).map_err(|e| e.to_string())?;

    // 1) connect, subscribe, collect retained commands
    let mut commands: Vec<(String, String)> = Vec::new();
    let mut suback_at: Option<Instant> = None;
    loop {
        let now = Instant::now();
        if now > deadline {
            return Err("timeout".into());
        }
        if let Some(t) = suback_at {
            if now > t + Duration::from_millis(200) {
                break;
            }
        }
        match conn.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(Event::Incoming(Packet::ConnAck(a)))) => {
                if a.code != rumqttc::ConnectReturnCode::Success {
                    return Err(format!("broker refused: {:?}", a.code));
                }
            }
            Ok(Ok(Event::Incoming(Packet::SubAck(_)))) => suback_at = Some(Instant::now()),
            Ok(Ok(Event::Incoming(Packet::Publish(p)))) => {
                commands.push((p.topic.clone(), String::from_utf8_lossy(&p.payload).into_owned()));
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => {} // timeout of this poll step
        }
    }

    // 2) what to publish
    let mut outs: Vec<Out> = Vec::new();
    let mut cfg_changed = false;
    for (t, p) in &commands {
        if let Some(v) = core::apply_command(&mut cfg, &ids, t, p) {
            outs.extend(v);
            cfg_changed = true;
        }
    }
    let disc_text: String = mqtt::discovery(&ids, cfg.direct, false, cfg.remote_answer).iter().map(|(t, p)| format!("{t}{p}")).collect();
    let disc_hash = hash(&format!("{}{}{}", disc_text, cfg.discovery, ids.discovery_prefix));
    let now = core::now_secs();
    let legacy = !cfg.legacy_cleaned;
    if disc_hash != st.discovery_hash || now.saturating_sub(st.discovery_time) > 24 * 3600 || legacy {
        outs.extend(core.connect_msgs(&cfg, &ids, legacy, false));
        st.discovery_hash = disc_hash;
        st.discovery_time = now;
        if legacy {
            cfg.legacy_cleaned = true;
            cfg_changed = true;
        }
    } else {
        outs.push(Out { topic: ids.avail(), payload: "online".into(), retain: true });
    }
    outs.extend(core.on_hook(&msg, &cfg, &ids));
    if cfg_changed {
        config::save(&cfg);
    }

    // 3) publish (QoS 1) and wait for all acknowledgements
    let n = outs.len();
    for o in &outs {
        client
            .publish(o.topic.clone(), QoS::AtLeastOnce, o.retain, o.payload.clone().into_bytes())
            .map_err(|e| e.to_string())?;
    }
    let mut acked = 0;
    while acked < n && Instant::now() < deadline {
        match conn.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(Event::Incoming(Packet::PubAck(_)))) => acked += 1,
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => {}
        }
    }
    let _ = client.disconnect();
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until {
        match conn.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(Event::Outgoing(Outgoing::Disconnect))) | Ok(Err(_)) => break,
            _ => {}
        }
    }

    st.core = Some(core);
    if let Ok(b) = serde_json::to_vec(&st) {
        let _ = std::fs::write(&state_file, b);
    }
    if acked < n {
        return Err(format!("only {acked}/{n} messages confirmed"));
    }
    Ok(format!(
        "OK: {n} messages to {}:{} in {} ms (topics {}/…)",
        cfg.host,
        cfg.port,
        started.elapsed().as_millis(),
        ids.base
    ))
}
