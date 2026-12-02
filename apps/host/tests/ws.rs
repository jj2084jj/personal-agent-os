//! Gateway: auth, version negotiation, replay-on-reconnect without duplicates.

use futures_util::{SinkExt, StreamExt};
use pao_host::engine::{Config, Engine};
use pao_protocol::*;
use std::path::PathBuf;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn server() -> (String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("pao-ws-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = dir.canonicalize().unwrap();
    let cfg = Config { approval_ttl_ms: 60_000, ..Config::new(dir.join("data")) };
    std::fs::create_dir_all(&cfg.data_dir).unwrap();
    let engine = Engine::spawn(cfg, pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    tokio::spawn(pao_host::server::serve(
        listener,
        pao_host::server::Gateway::local(engine, "secret".into(), dir.clone()),
    ));
    (url, dir.join("ws"))
}

async fn send(ws: &mut Ws, m: &ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(m).unwrap().into())).await.unwrap();
}

async fn recv(ws: &mut Ws) -> HostMsg {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("timeout").unwrap().unwrap();
        if let Message::Text(t) = m {
            return serde_json::from_str(t.as_str()).unwrap();
        }
    }
}

async fn connect(url: &str, token: &str, protocol: u16, resume_from: Option<u64>) -> (Ws, HostMsg) {
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    send(&mut ws, &ClientMsg::Hello { protocol, min_protocol: protocol, token: token.into(), resume_from }).await;
    let first = recv(&mut ws).await;
    (ws, first)
}

#[tokio::test]
async fn rejects_bad_token_and_incompatible_version() {
    let (url, _) = server().await;
    let (_, m) = connect(&url, "wrong", PROTOCOL_VERSION, None).await;
    assert!(matches!(m, HostMsg::Error { code: ErrorCode::Unauthorized, .. }));
    let (_, m) = connect(&url, "secret", 99, None).await;
    assert!(matches!(m, HostMsg::Error { code: ErrorCode::UnsupportedProtocol, .. }));
}

#[tokio::test]
async fn reconnect_replays_only_missed_events() {
    let (url, ws_dir) = server().await;
    let (mut ws, m) = connect(&url, "secret", PROTOCOL_VERSION, None).await;
    assert_eq!(m, HostMsg::Welcome { protocol: PROTOCOL_VERSION, latest_seq: 0 });

    let cmd_id = Uuid::now_v7();
    let create = Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: ws_dir };
    send(&mut ws, &ClientMsg::Command { cmd_id, cmd: create }).await;
    let mut session = None;
    let mut last_seq = 0;
    while session.is_none() || last_seq == 0 {
        match recv(&mut ws).await {
            HostMsg::CommandResult { outcome: Outcome::Ok { session_id, .. }, .. } => session = session_id,
            HostMsg::Event(e) => last_seq = e.seq,
            other => panic!("{other:?}"),
        }
    }
    drop(ws); // app killed / network dropped

    // Work continues on the host while the client is away.
    let (mut other, _) = connect(&url, "secret", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let text = Command::SendMessage { session_id: session.unwrap(), text: "while away".into() };
    send(&mut other, &ClientMsg::Command { cmd_id: Uuid::now_v7(), cmd: text }).await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    let (mut ws, m) = connect(&url, "secret", PROTOCOL_VERSION, Some(last_seq)).await;
    let HostMsg::Welcome { latest_seq, .. } = m else { panic!("{m:?}") };
    let mut seen = vec![];
    while seen.last().copied() != Some(latest_seq) {
        if let HostMsg::Event(e) = recv(&mut ws).await {
            seen.push(e.seq);
        }
    }
    assert!(seen[0] == last_seq + 1, "no duplicates of what the client already had: {seen:?}");
    assert!(seen.windows(2).all(|w| w[1] == w[0] + 1), "contiguous: {seen:?}");

    // Re-sending the same command id after reconnect does not create a 2nd session.
    let create = Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: "/tmp".into() };
    send(&mut ws, &ClientMsg::Command { cmd_id, cmd: create }).await;
    loop {
        if let HostMsg::CommandResult { outcome, .. } = recv(&mut ws).await {
            assert_eq!(outcome, Outcome::Ok { session_id: session, task_id: None });
            break;
        }
    }
}

#[tokio::test]
async fn device_role_cannot_pair_or_revoke_but_can_read() {
    let dir = std::env::temp_dir().join(format!("pao-ws-role-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let engine = Engine::spawn(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let gw = pao_host::server::Gateway {
        engine,
        owner_token: "owner".into(),
        device_token: Some("device".into()),
        data_dir: dir.join("data"),
        relay_url: None,
    };
    tokio::spawn(pao_host::server::serve(listener, gw));

    let ask = async |token: &str, query: Query| -> QueryResult {
        let (mut ws, first) = connect(&url, token, PROTOCOL_VERSION, Some(u64::MAX)).await;
        assert!(matches!(first, HostMsg::Welcome { .. }), "{first:?}");
        send(&mut ws, &ClientMsg::Query { query_id: Uuid::now_v7(), query }).await;
        loop {
            if let HostMsg::QueryResult { result, .. } = recv(&mut ws).await {
                return result;
            }
        }
    };
    assert_eq!(ask("device", Query::Devices).await, QueryResult::Devices { devices: vec![] });
    match ask("device", Query::Skills).await {
        QueryResult::Skills { skills } => {
            assert_eq!(skills.len(), 7);
            assert!(skills.iter().any(|s| s.id == "naver-blog"));
            assert!(skills.iter().any(|s| s.id == "blog-evaluator"));
        }
        other => panic!("expected skills, got {other:?}"),
    }
    for q in [Query::CreateInvite, Query::RevokeDevice { id: "x".into() }] {
        assert!(matches!(ask("device", q).await, QueryResult::Error { message } if message.contains("only the Mac")));
    }
    let owner_only_mutations = [
        Query::SaveAccount {
            account: AccountInfo {
                id: "acc1".into(),
                service: "naver".into(),
                alias: "main".into(),
                purpose: "blog".into(),
                allowed_origins: vec!["https://blog.naver.com".into()],
            },
            username: "user".into(),
            password: Some("pw".into()),
        },
        Query::DeleteAccount { id: "acc1".into() },
        Query::InstallSkill { path: PathBuf::from("/tmp/fake-skill") },
        Query::SetSkillEnabled { id: "naver-blog".into(), enabled: false },
    ];
    for q in owner_only_mutations {
        assert!(
            matches!(ask("device", q).await, QueryResult::Error { message } if message.contains("only be done on the Mac"))
        );
    }
    // The owner gets past the role check (and then fails only for lack of a relay).
    assert!(
        matches!(ask("owner", Query::CreateInvite).await, QueryResult::Error { message } if message.contains("no relay"))
    );
    assert!(matches!(ask("owner", Query::Stats).await, QueryResult::Stats { .. }));
}

#[tokio::test]
async fn per_device_session_token_authenticates_as_device_until_removed() {
    let dir = std::env::temp_dir().join(format!("pao-ws-dev-session-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let engine = Engine::spawn(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let sessions: pao_host::server::DeviceSessions = Default::default();
    let gw = pao_host::server::Gateway::local(engine, "owner".into(), dir.join("data"));
    tokio::spawn(pao_host::server::serve_with_sessions(listener, gw, sessions.clone()));

    let ephemeral = Uuid::new_v4().simple().to_string();
    sessions
        .write()
        .unwrap()
        .insert(ephemeral.clone(), pao_host::server::DeviceIdentity { id: "dev123".into(), name: "iPhone".into() });

    let ask = async |token: &str, query: Query| -> QueryResult {
        let (mut ws, first) = connect(&url, token, PROTOCOL_VERSION, Some(u64::MAX)).await;
        assert!(matches!(first, HostMsg::Welcome { .. }), "{first:?}");
        send(&mut ws, &ClientMsg::Query { query_id: Uuid::now_v7(), query }).await;
        loop {
            if let HostMsg::QueryResult { result, .. } = recv(&mut ws).await {
                return result;
            }
        }
    };

    assert_eq!(ask(&ephemeral, Query::Devices).await, QueryResult::Devices { devices: vec![] });
    match ask(&ephemeral, Query::Skills).await {
        QueryResult::Skills { skills } => {
            assert_eq!(skills.len(), 7);
            assert!(skills.iter().any(|s| s.id == "naver-blog"));
            assert!(skills.iter().any(|s| s.id == "blog-evaluator"));
        }
        other => panic!("expected skills, got {other:?}"),
    }
    for q in [
        Query::CreateInvite,
        Query::RevokeDevice { id: "x".into() },
        Query::DeleteAccount { id: "acc1".into() },
        Query::SetSkillEnabled { id: "naver-blog".into(), enabled: false },
    ] {
        assert!(matches!(ask(&ephemeral, q).await, QueryResult::Error { message } if message.contains("Mac")));
    }

    // Once unregistered from DeviceSessions (e.g. connection dropped/revoked), the token is rejected.
    sessions.write().unwrap().remove(&ephemeral);
    let (_, reply) = connect(&url, &ephemeral, PROTOCOL_VERSION, None).await;
    assert!(matches!(reply, HostMsg::Error { code: ErrorCode::Unauthorized, .. }), "{reply:?}");
}

#[tokio::test]
async fn artifacts_are_confined_to_the_session_workspace() {
    let dir = std::env::temp_dir().join(format!("pao-ws-art-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::write(dir.join("ws/report.md"), "# 결과\nok").unwrap();
    std::fs::write(dir.join("outside.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(dir.join("outside.txt"), dir.join("ws/link.txt")).unwrap();
    std::fs::write(dir.join("ws/pic.png"), [0x89, b'P', b'N', b'G']).unwrap();
    let engine = Engine::spawn(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    tokio::spawn(pao_host::server::serve(
        listener,
        pao_host::server::Gateway::local(engine, "secret".into(), dir.join("data")),
    ));

    let (mut ws, _) = connect(&url, "secret", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let create = Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: dir.join("ws") };
    send(&mut ws, &ClientMsg::Command { cmd_id: Uuid::now_v7(), cmd: create }).await;
    let session = loop {
        if let HostMsg::CommandResult { outcome: Outcome::Ok { session_id: Some(s), .. }, .. } = recv(&mut ws).await {
            break s;
        }
    };
    let mut read = async |path: PathBuf| {
        send(
            &mut ws,
            &ClientMsg::Query { query_id: Uuid::now_v7(), query: Query::ReadArtifact { session_id: session, path } },
        )
        .await;
        loop {
            if let HostMsg::QueryResult { result, .. } = recv(&mut ws).await {
                return result;
            }
        }
    };
    match read("report.md".into()).await {
        QueryResult::Artifact { artifact } => assert_eq!(artifact.text.as_deref(), Some("# 결과\nok")),
        r => panic!("{r:?}"),
    }
    match read(dir.join("ws/pic.png")).await {
        QueryResult::Artifact { artifact } => assert!(artifact.image_base64.is_some() && artifact.text.is_none()),
        r => panic!("{r:?}"),
    }
    for bad in [dir.join("outside.txt"), "../outside.txt".into(), "link.txt".into(), dir.join("data/events.db")] {
        assert!(matches!(read(bad.clone()).await, QueryResult::Error { .. }), "{bad:?}");
    }
}
