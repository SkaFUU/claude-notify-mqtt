//! Publish one message to the local test broker (simulates Home Assistant).
//!   cargo run --example mqttpub -- <topic> <payload> [port]

use rumqttc::{Client, Event, MqttOptions, Outgoing, QoS};
use std::time::Duration;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (topic, payload) = (a[1].clone(), a[2].clone());
    let port: u16 = a.get(3).and_then(|p| p.parse().ok()).unwrap_or(18830);
    let mut o = MqttOptions::new("pub", "127.0.0.1", port);
    o.set_credentials("mon", "mon");
    let (client, mut conn) = Client::new(o, 10);
    client.publish(topic, QoS::AtLeastOnce, false, payload.into_bytes()).unwrap();
    client.disconnect().unwrap();
    for ev in conn.iter() {
        match ev {
            Ok(Event::Outgoing(Outgoing::Disconnect)) | Err(_) => break,
            _ => {}
        }
    }
    std::thread::sleep(Duration::from_millis(100));
}
