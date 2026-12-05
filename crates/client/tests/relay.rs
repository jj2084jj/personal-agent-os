//! Phase 5: device ↔ relay ↔ host, end-to-end encrypted.

use pao_client::{ClientEvent, Connection, Target};
use pao_host::engine::{Config, Engine};
use pao_protocol::*;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

struct World {
    relay: String,
    host_public: Vec<u8>,
    data: PathBuf,
    ws: PathBuf,
    tap: UnboundedReceiver<Vec<u8>>,
}

async fn world() -> World {
    let dir = std::env::temp_dir().join(format!("pao-relay-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = dir.canonicalize().unwrap();

    // host: engine + local gateway
    let engine = Engine::spawn(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let local = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_ws = format!("ws://{}/ws", local.local_addr().unwrap());
    tokio::spawn(pao_host::server::serve(
        local,
        pao_host::server::Gateway {
            engine,
            owner_token: "owner-token".into(),
            device_token: Some("host-token".into()),
            data_dir: dir.join("data"),
            relay_url: Some("ws://unused".into()),
            ego_bin: None,
        },
    ));

    // relay (with a tap that sees every frame it forwards)
    let (tap_tx, tap) = tokio::sync::mpsc::unbounded_channel();
    let rl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("ws://{}", rl.local_addr().unwrap());
    tokio::spawn(pao_relay::serve(rl, Some(tap_tx)));

    // bridge (host key generated here; production keeps it in the Keychain)
    let host = pao_e2e::generate();
    let host_public = host.public.clone();
    tokio::spawn(pao_host::bridge::run(pao_host::bridge::BridgeConfig {
        relay_url: relay.clone(),
        host,
        data_dir: dir.join("data"),
        local_ws,
        token: "host-token".into(),
    }));
    tokio::time::sleep(Duration::from_millis(300)).await; // bridge registers its room
    World { relay, host_public, data: dir.join("data"), ws: dir.join("ws"), tap }
}

fn target(w: &World, device: &pao_e2e::Keypair, code: Option<String>) -> Target {
    Target::Relay {
        relay: w.relay.clone(),
        host_public: w.host_public.clone(),
        device: device.clone(),
        device_name: "test phone".into(),
        pair_code: code,
    }
}

async fn next(ev: &mut UnboundedReceiver<ClientEvent>) -> ClientEvent {
    tokio::time::timeout(Duration::from_secs(10), ev.recv()).await.expect("timeout").unwrap()
}

async fn first_disconnect_reason(ev: &mut UnboundedReceiver<ClientEvent>) -> String {
    loop {
        match next(ev).await {
            ClientEvent::Disconnected(r) => return r,
            ClientEvent::Connected => panic!("must not connect"),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_device_chats_through_relay_and_relay_sees_only_ciphertext() {
    let mut w = world().await;
    let code = pao_host::devices::new_pairing_code(&w.data).unwrap();
    let device = pao_e2e::generate();
    let (conn, mut ev) =
        Connection::spawn_target(&tokio::runtime::Handle::current(), target(&w, &device, Some(code.clone())));
    assert_eq!(next(&mut ev).await, ClientEvent::Connected);
    assert_eq!(pao_host::devices::list(&w.data).unwrap().len(), 1, "paired");

    conn.send(Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: w.ws.clone() });
    let session = loop {
        if let ClientEvent::Host(HostMsg::CommandResult { outcome: Outcome::Ok { session_id: Some(s), .. }, .. }) =
            next(&mut ev).await
        {
            break s;
        }
    };
    conn.send(Command::SendMessage { session_id: session, text: "secret plan 7731".into() });
    loop {
        if let ClientEvent::Host(HostMsg::Event(Event { body: EventBody::AgentMessage { text }, .. })) =
            next(&mut ev).await
        {
            assert_eq!(text, "echo: secret plan 7731");
            break;
        }
    }
    let mut frames = 0;
    while let Ok(f) = w.tap.try_recv() {
        frames += 1;
        let s = String::from_utf8_lossy(&f);
        for plain in ["secret plan", "7731", "create_session", "host-token", "echo:", "hello"] {
            assert!(!s.contains(plain), "relay saw plaintext {plain:?}");
        }
    }
    assert!(frames > 4);

    // The same code can't pair a second device; an unknown device without a code is refused.
    let other = pao_e2e::generate();
    let (_c2, mut ev2) = Connection::spawn_target(&tokio::runtime::Handle::current(), target(&w, &other, Some(code)));
    assert!(first_disconnect_reason(&mut ev2).await.contains("pairing code"));
    let (_c3, mut ev3) = Connection::spawn_target(&tokio::runtime::Handle::current(), target(&w, &other, None));
    assert!(first_disconnect_reason(&mut ev3).await.contains("unknown device"));

    // Revoking the paired device drops its live connection and blocks reconnects.
    let id = pao_host::devices::list(&w.data).unwrap()[0].id.clone();
    assert!(pao_host::devices::revoke(&w.data, &id).unwrap());
    let reason = loop {
        if let ClientEvent::Disconnected(r) = next(&mut ev).await {
            break r;
        }
    };
    let _ = reason;
    assert!(first_disconnect_reason(&mut ev).await.contains("unknown device"));
}

#[tokio::test(flavor = "multi_thread")]
async fn device_pinned_to_the_wrong_host_key_cannot_connect() {
    let w = world().await;
    let code = pao_host::devices::new_pairing_code(&w.data).unwrap();
    let mut t = target(&w, &pao_e2e::generate(), Some(code));
    // Same room, but the device expects a different host key (e.g. a relay-side impostor).
    if let Target::Relay { host_public, .. } = &mut t {
        let mut fake = pao_e2e::generate().public;
        fake[..16].copy_from_slice(&w.host_public[..16]); // same room id
        *host_public = fake;
    }
    let (_c, mut ev) = Connection::spawn_target(&tokio::runtime::Handle::current(), t);
    first_disconnect_reason(&mut ev).await;
    assert!(pao_host::devices::list(&w.data).unwrap().is_empty());
}
