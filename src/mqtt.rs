//! MQTT connection (rumqttc, own thread) and Home Assistant discovery.

use crate::config::Config;
use crate::i18n;
use rumqttc::{Client, Event, LastWill, MqttOptions, Outgoing, Packet, QoS, Transport};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Note {
    Connected,
    Disconnected(String),
    Command { topic: String, payload: String },
}

pub struct Ids {
    /// e.g. "my_pc"
    pub node: String,
    /// "My-PC"
    pub pc: String,
    /// "claude_notify_mqtt/my_pc" (or the configured topic base)
    pub base: String,
    pub discovery_prefix: String,
}

impl Ids {
    pub fn new(cfg: &Config) -> Ids {
        let pc = host_name();
        let mut node: String = pc
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let suf = crate::ipc::instance_suffix();
        if !suf.is_empty() {
            node.push('_');
            node.push_str(&suf[1..].to_lowercase());
        }
        let base = cfg.topic_base.trim().trim_end_matches('/').to_string();
        let base = if base.is_empty() { default_base(&node) } else { base };
        let prefix = cfg.discovery_prefix.trim().trim_end_matches('/').to_string();
        let discovery_prefix = if prefix.is_empty() { "homeassistant".into() } else { prefix };
        Ids { node, pc, base, discovery_prefix }
    }
    pub fn t(&self, sub: &str) -> String {
        format!("{}/{}", self.base, sub)
    }
    pub fn avail(&self) -> String {
        self.t("availability")
    }
}

pub fn default_base(node: &str) -> String {
    format!("claude_notify_mqtt/{node}")
}

/// Node id of this PC (for showing the default topic base).
pub fn this_node() -> String {
    Ids::new(&Config::default()).node
}

/// PC name (CLAUDE_NOTIFY_PCNAME overrides it, e.g. for neutral screenshots).
fn host_name() -> String {
    match std::env::var("CLAUDE_NOTIFY_PCNAME") {
        Ok(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ => crate::platform::host_name(),
    }
}

/// Switch keys (topic names). Payloads ON/OFF.
pub const SW_NOTIFY: &str = "notifications";
pub const SW_WAITING: &str = "notify_waiting";
pub const SW_DONE: &str = "notify_done";
pub const NUMBER_KEY: &str = "done_after_min";
/// away switch (only with remote answers switched on)
pub const SW_AWAY: &str = "away";

/// (component, object id) of all entities.
const OBJECTS: [(&str, &str); 9] = [
    ("switch", SW_AWAY),
    ("sensor", "status"),
    ("sensor", "last_message"),
    ("event", "event"),
    ("switch", SW_NOTIFY),
    ("switch", SW_WAITING),
    ("switch", SW_DONE),
    ("number", NUMBER_KEY),
    ("update", UPDATE_KEY),
];

/// Update entity (only published by the tray program, which can install).
pub const UPDATE_KEY: &str = "update";

pub fn config_topic(ids: &Ids, comp: &str, obj: &str) -> String {
    format!("{}/{comp}/claude_notify_mqtt_{}/{obj}/config", ids.discovery_prefix, ids.node)
}

/// Empty retained payloads that remove our entities (discovery switched off).
pub fn discovery_removal(ids: &Ids) -> Vec<String> {
    OBJECTS.iter().map(|(c, o)| config_topic(ids, c, o)).collect()
}

/// Discovery topics of the predecessor "claude-melder" (0.1.0).
pub fn legacy_topics(ids: &Ids) -> Vec<String> {
    let old = [
        ("sensor", "status"),
        ("sensor", "letzte_meldung"),
        ("event", "ereignis"),
        ("switch", "benachrichtigungen"),
        ("switch", "meldung_wartet"),
        ("switch", "meldung_fertig"),
        ("number", "fertig_ab"),
    ];
    old.iter()
        .map(|(c, o)| format!("{}/{c}/claude_melder_{}/{o}/config", ids.discovery_prefix, ids.node))
        .collect()
}

/// All retained discovery configs (topic, payload).
/// `direct`: hook-only mode – commands are sent retained and switches are
/// optimistic, because no program listens permanently.
/// `tray`: also the update entity (the hook-only mode leaves it untouched).
/// `remote`: also the away switch (answers from the phone switched on).
pub fn discovery(ids: &Ids, direct: bool, tray: bool, remote: bool) -> Vec<(String, String)> {
    let uid = format!("claude_notify_mqtt_{}", ids.node);
    let dev_slug = format!("claude_code_{}", ids.node);
    let device = json!({
        "identifiers": [uid.clone()],
        "name": format!("Claude Code ({})", ids.pc),
        "manufacturer": "claude-notify-mqtt",
        "model": "Claude Notify MQTT",
        "sw_version": env!("CARGO_PKG_VERSION"),
    });
    let origin = json!({
        "name": "claude-notify-mqtt",
        "sw_version": env!("CARGO_PKG_VERSION"),
        "support_url": "https://github.com/SkaFUU/claude-notify-mqtt",
    });
    let mut out = Vec::new();
    let mut add = |comp: &str, obj: &str, name: &str, extra: serde_json::Value| {
        let mut v = json!({
            "name": name,
            "unique_id": format!("{uid}_{obj}"),
            "default_entity_id": format!("{comp}.{dev_slug}_{obj}"),
            "availability_topic": ids.avail(),
            "device": device,
            "origin": origin,
        });
        if let (Some(m), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            for (k, x) in e {
                m.insert(k.clone(), x.clone());
            }
        }
        out.push((config_topic(ids, comp, obj), v.to_string()));
    };
    add(
        "sensor",
        "status",
        i18n::e_status(),
        json!({
            "state_topic": ids.t("status"),
            "json_attributes_topic": ids.t("status/attributes"),
            "device_class": "enum",
            "options": ["idle", "working", "waiting", "done"],
            "icon": "mdi:robot-outline",
        }),
    );
    add(
        "sensor",
        "last_message",
        i18n::e_last(),
        json!({"state_topic": ids.t("last_message"), "icon": "mdi:message-text-outline"}),
    );
    add(
        "event",
        "event",
        i18n::e_event(),
        json!({
            "state_topic": ids.t("event"),
            "event_types": ["waiting", "done"],
            "icon": "mdi:bell-ring-outline",
        }),
    );
    let mut switches = vec![
        (SW_NOTIFY, i18n::e_sw_notify()),
        (SW_WAITING, i18n::e_sw_waiting()),
        (SW_DONE, i18n::e_sw_done()),
    ];
    if remote {
        switches.push((SW_AWAY, i18n::e_sw_away()));
    }
    for (key, name) in switches {
        let icon = match key {
            SW_NOTIFY => "mdi:bell",
            SW_AWAY => "mdi:cellphone-message",
            _ => "mdi:bell-cog-outline",
        };
        let mut extra = json!({
            "state_topic": ids.t(key),
            "command_topic": ids.t(&format!("{key}/set")),
            "payload_on": "ON", "payload_off": "OFF",
            "state_on": "ON", "state_off": "OFF",
            "icon": icon,
            "retain": direct,
            "optimistic": direct,
        });
        // the away switch is an everyday control, the others are settings
        if key != SW_AWAY {
            extra["entity_category"] = json!("config");
        }
        add("switch", key, name, extra);
    }
    add(
        "number",
        NUMBER_KEY,
        i18n::e_min(),
        json!({
            "state_topic": ids.t(NUMBER_KEY),
            "command_topic": ids.t(&format!("{NUMBER_KEY}/set")),
            "min": 0, "max": 240, "step": 1, "mode": "box",
            "unit_of_measurement": "min",
            "entity_category": "config",
            "icon": "mdi:timer-outline",
            "retain": direct,
            "optimistic": direct,
        }),
    );
    if tray {
        add(
            "update",
            UPDATE_KEY,
            i18n::e_update(),
            json!({
                "state_topic": ids.t(UPDATE_KEY),
                "command_topic": ids.t(&format!("{UPDATE_KEY}/set")),
                "payload_install": "install",
                "title": crate::APP_NAME,
                "entity_category": "config",
            }),
        );
    }
    out
}

pub struct Mqtt {
    client: Option<Client>,
    generation: Arc<AtomicU64>,
    connected: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    notify: Arc<dyn Fn(Note) + Send + Sync>,
}

impl Mqtt {
    pub fn new(notify: impl Fn(Note) + Send + Sync + 'static) -> Mqtt {
        Mqtt {
            client: None,
            generation: Arc::new(AtomicU64::new(0)),
            connected: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(notify),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// (Re)connect with the given settings.
    pub fn start(&mut self, cfg: &Config, ids: &Ids) {
        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(c) = self.client.take() {
            let _ = c.try_disconnect();
        }
        self.connected.store(false, Ordering::SeqCst);
        self.done = Arc::new(AtomicBool::new(false));
        if cfg.host.trim().is_empty() {
            (self.notify)(Note::Disconnected(i18n::c_no_broker().into()));
            return;
        }
        if cfg.user.trim().is_empty() {
            // HA's Mosquitto add-on needs a login; don't knock without one
            (self.notify)(Note::Disconnected(i18n::c_no_login().into()));
            return;
        }
        let mut o = MqttOptions::new(format!("claude-notify-mqtt-{}", ids.node), cfg.host.trim(), cfg.port);
        o.set_keep_alive(Duration::from_secs(30));
        o.set_clean_session(true);
        o.set_last_will(LastWill::new(ids.avail(), "offline", QoS::AtLeastOnce, true));
        o.set_credentials(cfg.user.clone(), cfg.password());
        if cfg.tls {
            o.set_transport(Transport::tls_with_config(rumqttc::TlsConfiguration::Native));
        }
        let (client, mut conn) = Client::new(o, 128);
        self.client = Some(client);
        let generation = self.generation.clone();
        let connected = self.connected.clone();
        let done = self.done.clone();
        let notify = self.notify.clone();
        std::thread::spawn(move || {
            let mut backoff = 2u64;
            for ev in conn.iter() {
                if generation.load(Ordering::SeqCst) != my_gen {
                    break;
                }
                match ev {
                    Ok(Event::Incoming(Packet::ConnAck(a))) => {
                        if a.code == rumqttc::ConnectReturnCode::Success {
                            backoff = 2;
                            connected.store(true, Ordering::SeqCst);
                            notify(Note::Connected);
                        }
                    }
                    Ok(Event::Incoming(Packet::Publish(p))) => notify(Note::Command {
                        topic: p.topic.clone(),
                        payload: String::from_utf8_lossy(&p.payload).into_owned(),
                    }),
                    Ok(Event::Outgoing(Outgoing::Disconnect)) => {
                        done.store(true, Ordering::SeqCst);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        connected.store(false, Ordering::SeqCst);
                        if done.load(Ordering::SeqCst) {
                            break;
                        }
                        notify(Note::Disconnected(err_text(&e)));
                        // wait, but react quickly to a new configuration
                        let until = Instant::now() + Duration::from_secs(backoff);
                        while Instant::now() < until {
                            if generation.load(Ordering::SeqCst) != my_gen {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        backoff = (backoff * 2).min(30);
                    }
                }
            }
        });
    }

    pub fn publish(&self, topic: &str, payload: &str, retain: bool) {
        if !self.is_connected() {
            return;
        }
        if let Some(c) = &self.client {
            let _ = c.try_publish(topic, QoS::AtLeastOnce, retain, payload.as_bytes().to_vec());
        }
    }

    pub fn subscribe(&self, topic: &str) {
        if let Some(c) = &self.client {
            let _ = c.try_subscribe(topic, QoS::AtLeastOnce);
        }
    }

    /// Clean exit: publish "offline" and disconnect (waits at most ~1.5 s).
    pub fn shutdown(&mut self, ids: &Ids) {
        if let Some(c) = self.client.take() {
            if self.is_connected() {
                let _ = c.try_publish(ids.avail(), QoS::AtLeastOnce, true, b"offline".to_vec());
                let _ = c.try_disconnect();
                let until = Instant::now() + Duration::from_millis(1500);
                while Instant::now() < until && !self.done.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

fn err_text(e: &rumqttc::ConnectionError) -> String {
    use rumqttc::ConnectionError as E;
    match e {
        E::ConnectionRefused(c) => match c {
            rumqttc::ConnectReturnCode::BadUserNamePassword | rumqttc::ConnectReturnCode::NotAuthorized => {
                i18n::c_bad_login().into()
            }
            other => format!("{} ({other:?})", i18n::c_refused()),
        },
        E::Io(io) => format!("{}: {io}", i18n::c_network()),
        E::NetworkTimeout | E::FlushTimeout => i18n::c_timeout().into(),
        E::Tls(t) => format!("TLS: {t}"),
        other => format!("{other}"),
    }
}
