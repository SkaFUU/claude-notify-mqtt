//! Local MQTT test broker (no Home Assistant needed).
//!   cargo run --example testbroker -- [port]
//! Listens on 127.0.0.1:<port> (default 18830), user "test" / password "test123",
//! and prints every message (topic, retain flag, payload) to stdout.

use rumqttc::{Client, Event, MqttOptions, Packet, QoS};
use std::time::Duration;

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(18830);
    let cfg = serde_json::json!({
        "id": 0,
        "router": {
            "id": 0,
            "max_connections": 100,
            "max_outgoing_packet_count": 200,
            "max_segment_size": 1048576,
            "max_segment_count": 10
        },
        "v4": {
            "1": {
                "name": "v4-1",
                "listen": format!("127.0.0.1:{port}"),
                "next_connection_delay_ms": 1,
                "connections": {
                    "connection_timeout_ms": 60000,
                    "max_payload_size": 65536,
                    "max_inflight_count": 100,
                    "dynamic_filters": true,
                    "auth": { "test": "test123", "mon": "mon" }
                }
            }
        }
    });
    let config: rumqttd::Config = serde_json::from_value(cfg).expect("config");
    let mut broker = rumqttd::Broker::new(config);
    std::thread::spawn(move || broker.start().expect("broker"));
    std::thread::sleep(Duration::from_millis(300));

    let mut o = MqttOptions::new("monitor", "127.0.0.1", port);
    o.set_credentials("mon", "mon");
    o.set_keep_alive(Duration::from_secs(30));
    o.set_max_packet_size(65536, 65536);
    let (client, mut conn) = Client::new(o, 10);
    client.subscribe("#", QoS::AtLeastOnce).unwrap();
    println!("broker on 127.0.0.1:{port}");
    for ev in conn.iter() {
        match ev {
            Ok(Event::Incoming(Packet::Publish(p))) => {
                println!(
                    "{} {} {}",
                    if p.retain { "R" } else { "-" },
                    p.topic,
                    String::from_utf8_lossy(&p.payload)
                );
            }
            Ok(_) => {}
            Err(e) => {
                println!("monitor error: {e}");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}
