//! A command sent while the host is down is delivered once it comes up, exactly once.

use pao_client::{ClientEvent, Connection};
use pao_host::engine::{Config, Engine};
use pao_protocol::*;
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn offline_command_is_delivered_once_host_starts() {
    let dir = std::env::temp_dir().join(format!("pao-client-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let dir = dir.canonicalize().unwrap();
    let addr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap(); // reserve a free port

    let (conn, mut events) =
        Connection::spawn(&tokio::runtime::Handle::current(), format!("ws://{addr}/ws"), "secret".into());
    let next = async |events: &mut tokio::sync::mpsc::UnboundedReceiver<ClientEvent>| {
        tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("timeout").unwrap()
    };
    assert!(matches!(next(&mut events).await, ClientEvent::Disconnected(_)));
    let cmd_id = conn.send(Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: dir.join("ws") });

    let cfg = Config { approval_ttl_ms: 60_000, ..Config::new(dir.join("data")) };
    let store = pao_store::Store::open(&dir.join("data/events.db")).unwrap();
    let engine = Engine::spawn(cfg, store).unwrap();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    tokio::spawn(pao_host::server::serve(
        listener,
        pao_host::server::Gateway::local(engine, "secret".into(), dir.clone()),
    ));

    let session = loop {
        if let ClientEvent::Host(HostMsg::CommandResult { cmd_id: id, outcome }) = next(&mut events).await {
            assert_eq!(id, cmd_id);
            let Outcome::Ok { session_id: Some(s), .. } = outcome else { panic!("{outcome:?}") };
            break s;
        }
    };
    conn.send(Command::SendMessage { session_id: session, text: "hi".into() });
    loop {
        if let ClientEvent::Host(HostMsg::Event(Event { body: EventBody::AgentMessage { text }, .. })) =
            next(&mut events).await
        {
            assert_eq!(text, "echo: hi");
            break;
        }
    }
    let db = pao_store::Store::open(&dir.join("data/events.db")).unwrap().events_after(0).unwrap();
    let created = db.iter().filter(|e| matches!(e.body, EventBody::SessionCreated { .. })).count();
    assert_eq!(created, 1, "resends must not duplicate");
}
