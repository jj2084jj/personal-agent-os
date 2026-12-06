//! Gateway: auth, version negotiation, replay-on-reconnect without duplicates.

mod common;

use futures_util::{SinkExt, StreamExt};
use pao_host::engine::Config;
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
    let engine = common::spawn_with_skills(cfg, pao_store::Store::open_in_memory().unwrap()).unwrap();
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
    assert_eq!(
        m,
        HostMsg::Welcome {
            protocol: PROTOCOL_VERSION,
            latest_seq: 0,
            is_owner: true,
            office_access: pao_protocol::OfficeAccessLevel::Manage,
            local_cli_control: true,
        }
    );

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
    let engine =
        common::spawn_with_skills(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let gw = pao_host::server::Gateway {
        engine,
        owner_token: "owner".into(),
        device_token: Some("device".into()),
        data_dir: dir.join("data"),
        relay_url: None,
        ego_bin: None,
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
    let engine =
        common::spawn_with_skills(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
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
    let engine =
        common::spawn_with_skills(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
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

async fn send_cmd_collect(ws: &mut Ws, cmd: Command, seen_events: &mut Vec<HostMsg>) -> Outcome {
    let cmd_id = Uuid::now_v7();
    send(ws, &ClientMsg::Command { cmd_id, cmd }).await;
    loop {
        match recv(ws).await {
            HostMsg::CommandResult { cmd_id: id, outcome } if id == cmd_id => return outcome,
            m @ (HostMsg::Event(_) | HostMsg::Delta { .. }) => seen_events.push(m),
            _ => {}
        }
    }
}

async fn send_query_collect(ws: &mut Ws, query: Query, seen_events: &mut Vec<HostMsg>) -> QueryResult {
    let query_id = Uuid::now_v7();
    send(ws, &ClientMsg::Query { query_id, query }).await;
    loop {
        match recv(ws).await {
            HostMsg::QueryResult { query_id: id, result } if id == query_id => return result,
            m @ (HostMsg::Event(_) | HostMsg::Delta { .. }) => seen_events.push(m),
            _ => {}
        }
    }
}

#[tokio::test]
async fn device_role_command_and_query_scoped_to_owner_device() {
    let dir = std::env::temp_dir().join(format!("pao-ws-iso-{}", Uuid::now_v7()));
    let data_dir = dir.join("data");
    let owner_ws = dir.join("owner-ws");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&owner_ws).unwrap();
    let dir = dir.canonicalize().unwrap();
    let data_dir = dir.join("data");
    let owner_ws = dir.join("owner-ws");

    let pair = |name: &str| {
        let code = pao_host::devices::new_pairing_code(&data_dir).unwrap();
        let pub_key = pao_e2e::generate().public;
        let hello = pao_e2e::DeviceHello { pair_code: Some(code), device_name: name.into() };
        pao_host::devices::authorize(&data_dir, &pub_key, &hello).unwrap()
    };
    let dev_a = pair("Device A");
    let dev_b = pair("Device B");

    pao_vault::Registry::new(&data_dir)
        .upsert(pao_vault::Account {
            id: "owner-private".into(),
            service: "Naver".into(),
            alias: "owner".into(),
            purpose: "blog".into(),
            allowed_origins: vec!["https://blog.naver.com".into()],
            username: "owner".into(),
        })
        .unwrap();

    let engine =
        common::spawn_with_skills(Config::new(data_dir.clone()), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let sessions: pao_host::server::DeviceSessions = Default::default();
    {
        let mut guard = sessions.write().unwrap();
        guard.insert("tok-a".into(), pao_host::server::DeviceIdentity { id: dev_a.id.clone(), name: dev_a.name });
        guard.insert("tok-b".into(), pao_host::server::DeviceIdentity { id: dev_b.id.clone(), name: dev_b.name });
    }
    let gw = pao_host::server::Gateway::local(engine, "owner-secret".into(), data_dir.clone());
    tokio::spawn(pao_host::server::serve_with_sessions(listener, gw, sessions));

    let (mut ws_owner, _) = connect(&url, "owner-secret", PROTOCOL_VERSION, Some(0)).await;
    let (mut ws_a, _) = connect(&url, "tok-a", PROTOCOL_VERSION, Some(0)).await;
    let (mut ws_b, _) = connect(&url, "tok-b", PROTOCOL_VERSION, Some(0)).await;
    let (mut owner_ev, mut a_ev, mut b_ev) = (vec![], vec![], vec![]);

    // 1. Device A cannot trigger global EmergencyStop.
    assert!(matches!(
        send_cmd_collect(&mut ws_a, Command::EmergencyStop, &mut a_ev).await,
        Outcome::Err { code: ErrorCode::Unauthorized, .. }
    ));

    // 2. Device A cannot create a session on arbitrary external host paths or another device's dir.
    for forbidden_ws in [owner_ws.clone(), PathBuf::from("/etc"), data_dir.join("device-workspaces").join(&dev_b.id)] {
        let out = send_cmd_collect(
            &mut ws_a,
            Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: forbidden_ws.clone() },
            &mut a_ev,
        )
        .await;
        assert!(matches!(out, Outcome::Err { code: ErrorCode::Unauthorized, .. }), "{forbidden_ws:?}: {out:?}");
    }

    // 3. Device A creates a session using the default/isolated workspace and runs a message.
    let Outcome::Ok { session_id: Some(sess_a), .. } = send_cmd_collect(
        &mut ws_a,
        Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: PathBuf::new() },
        &mut a_ev,
    )
    .await
    else {
        panic!("Device A session creation should succeed");
    };
    let expected_ws_a = data_dir.join("device-workspaces").join(&dev_a.id).canonicalize().unwrap();
    let artifact_file = expected_ws_a.join("report.md");
    std::fs::write(&artifact_file, "device-a-artifact").unwrap();

    let msg_a = Command::SendMessage { session_id: sess_a, text: "hello A".into() };
    assert!(matches!(send_cmd_collect(&mut ws_a, msg_a, &mut a_ev).await, Outcome::Ok { task_id: Some(_), .. }));
    while !a_ev.iter().any(|m| {
        matches!(
            m,
            HostMsg::Event(Event {
                session_id,
                body: EventBody::TaskStateChanged { state: TaskState::Completed },
                ..
            }) if *session_id == sess_a
        )
    }) {
        a_ev.push(recv(&mut ws_a).await);
    }

    let read_report = Query::ReadArtifact { session_id: sess_a, path: "report.md".into() };
    match send_query_collect(&mut ws_a, read_report.clone(), &mut a_ev).await {
        QueryResult::Artifact { artifact } => assert_eq!(artifact.text.as_deref(), Some("device-a-artifact")),
        other => panic!("expected artifact for Device A, got {other:?}"),
    }

    // 4. Device B is rejected from controlling or reading Device A's session and receives no events.
    for forbidden_cmd in [
        Command::SendMessage { session_id: sess_a, text: "intrude".into() },
        Command::SetModel { session_id: sess_a, model: Some("haiku".into()) },
        Command::DeleteArtifact { session_id: sess_a, path: "report.md".into() },
        Command::CloseSession { session_id: sess_a },
    ] {
        let out = send_cmd_collect(&mut ws_b, forbidden_cmd, &mut b_ev).await;
        assert!(matches!(out, Outcome::Err { code: ErrorCode::Unauthorized, .. }), "{out:?}");
    }
    assert!(artifact_file.exists(), "Device B must not delete Device A's artifact");
    let read_b = send_query_collect(&mut ws_b, read_report.clone(), &mut b_ev).await;
    assert!(matches!(read_b, QueryResult::Error { .. }));

    // Flush live loop on ws_b via Ping -> Pong and verify zero leaked events; check backlog replay too.
    send(&mut ws_b, &ClientMsg::Ping).await;
    loop {
        match recv(&mut ws_b).await {
            HostMsg::Pong => break,
            m @ (HostMsg::Event(_) | HostMsg::Delta { .. }) => b_ev.push(m),
            _ => {}
        }
    }
    assert!(b_ev.is_empty(), "Device B must not receive Device A live events: {b_ev:?}");

    let (mut ws_b_replay, _) = connect(&url, "tok-b", PROTOCOL_VERSION, Some(0)).await;
    send(&mut ws_b_replay, &ClientMsg::Ping).await;
    assert_eq!(recv(&mut ws_b_replay).await, HostMsg::Pong, "Device B backlog must exclude Device A events");

    // 5. Device A can approve the publish prompt on its own session (only prompt left, D-030).
    let tool_cmd = Command::SendMessage { session_id: sess_a, text: "tool ls".into() };
    assert!(matches!(send_cmd_collect(&mut ws_a, tool_cmd, &mut a_ev).await, Outcome::Ok { .. }));
    let req = loop {
        let m = recv(&mut ws_a).await;
        if let HostMsg::Event(Event { body: EventBody::ApprovalRequested(r), .. }) = m {
            break r;
        }
        a_ev.push(m);
    };
    assert!(matches!(
        send_cmd_collect(
            &mut ws_a,
            Command::RespondApproval {
                approval_id: req.approval_id,
                action_hash: req.action_hash.clone(),
                response: ApprovalResponse::ApproveOnce,
            },
            &mut a_ev,
        )
        .await,
        Outcome::Ok { .. }
    ));

    // 6. Query::Devices, Query::Accounts, and Query::Stats are scoped per principal; Owner sees & controls all.
    match send_query_collect(&mut ws_a, Query::Devices, &mut a_ev).await {
        QueryResult::Devices { devices } => {
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].id, dev_a.id);
        }
        other => panic!("expected Device A only, got {other:?}"),
    }
    match send_query_collect(&mut ws_b, Query::Devices, &mut b_ev).await {
        QueryResult::Devices { devices } => {
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].id, dev_b.id);
        }
        other => panic!("expected Device B only, got {other:?}"),
    }
    let accounts_a = send_query_collect(&mut ws_a, Query::Accounts, &mut a_ev).await;
    assert_eq!(accounts_a, QueryResult::Accounts { accounts: vec![] });
    match send_query_collect(&mut ws_b, Query::Stats, &mut b_ev).await {
        QueryResult::Stats { stats } => assert_eq!(stats.tasks, 0),
        other => panic!("expected empty stats for Device B, got {other:?}"),
    }
    match send_query_collect(&mut ws_a, Query::Stats, &mut a_ev).await {
        QueryResult::Stats { stats } => assert_eq!(stats.tasks, 2),
        other => panic!("expected 2 tasks for Device A, got {other:?}"),
    }

    match send_query_collect(&mut ws_owner, Query::Devices, &mut owner_ev).await {
        QueryResult::Devices { devices } => assert_eq!(devices.len(), 2),
        other => panic!("expected 2 devices for Owner, got {other:?}"),
    }
    match send_query_collect(&mut ws_owner, Query::Accounts, &mut owner_ev).await {
        QueryResult::Accounts { accounts } => assert_eq!(accounts.len(), 1),
        other => panic!("expected 1 account for Owner, got {other:?}"),
    }
    assert!(matches!(
        send_cmd_collect(
            &mut ws_owner,
            Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: owner_ws },
            &mut owner_ev,
        )
        .await,
        Outcome::Ok { session_id: Some(_), .. }
    ));
    let owner_art = send_query_collect(&mut ws_owner, read_report, &mut owner_ev).await;
    assert!(matches!(owner_art, QueryResult::Artifact { .. }));
    let close_out = send_cmd_collect(&mut ws_owner, Command::CloseSession { session_id: sess_a }, &mut owner_ev).await;
    assert!(matches!(close_out, Outcome::Ok { session_id: Some(s), .. } if s == sess_a));
    let stop_out = send_cmd_collect(&mut ws_owner, Command::EmergencyStop, &mut owner_ev).await;
    assert!(matches!(stop_out, Outcome::Ok { .. }));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ws_protocol_v1_e2e_favorites_providers_and_isolation() {
    let dir = std::env::temp_dir().join(format!("pao-ws-v21-e2e-{}", Uuid::now_v7()));
    let data_dir = dir.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let data_dir = dir.join("data");

    let pair = |name: &str| {
        let code = pao_host::devices::new_pairing_code(&data_dir).unwrap();
        let pub_key = pao_e2e::generate().public;
        let hello = pao_e2e::DeviceHello { pair_code: Some(code), device_name: name.into() };
        pao_host::devices::authorize(&data_dir, &pub_key, &hello).unwrap()
    };
    let dev_a = pair("Device A");
    let dev_b = pair("Device B");

    let engine =
        common::spawn_with_skills(Config::new(data_dir.clone()), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let sessions: pao_host::server::DeviceSessions = Default::default();
    {
        let mut guard = sessions.write().unwrap();
        guard.insert("tok-a".into(), pao_host::server::DeviceIdentity { id: dev_a.id.clone(), name: dev_a.name });
        guard.insert("tok-b".into(), pao_host::server::DeviceIdentity { id: dev_b.id.clone(), name: dev_b.name });
    }
    let gw = pao_host::server::Gateway::local(engine, "owner-secret".into(), data_dir.clone());
    tokio::spawn(pao_host::server::serve_with_sessions(listener, gw, sessions));

    let (mut ws_a, _) = connect(&url, "tok-a", PROTOCOL_VERSION, Some(0)).await;
    let (mut ws_b, _) = connect(&url, "tok-b", PROTOCOL_VERSION, Some(0)).await;
    let (mut a_ev, mut b_ev) = (vec![], vec![]);

    // 1. Device A saves a favorite and reads it back via Query::PromptFavorites.
    let save_res = send_query_collect(
        &mut ws_a,
        Query::SavePromptFavorite {
            id: "fav-a-1".into(),
            label: "블로그 사실 점검".into(),
            body: "과장 표현을 빼고 원출처 기준으로 정리해줘".into(),
            mode: "blog_post".into(),
            pinned: true,
        },
        &mut a_ev,
    )
    .await;
    assert_eq!(save_res, QueryResult::Done);

    match send_query_collect(&mut ws_a, Query::PromptFavorites, &mut a_ev).await {
        QueryResult::PromptFavorites { favorites } => {
            assert_eq!(favorites.len(), 1);
            assert_eq!(favorites[0].id, "fav-a-1");
            assert_eq!(favorites[0].mode, "blog_post");
            assert!(favorites[0].pinned);
            assert!(!favorites[0].shared);
        }
        other => panic!("expected PromptFavorites for Device A, got {other:?}"),
    }

    // 2. Device B cannot see or delete Device A's personal favorite (author_id isolation).
    match send_query_collect(&mut ws_b, Query::PromptFavorites, &mut b_ev).await {
        QueryResult::PromptFavorites { favorites } => {
            assert!(favorites.is_empty(), "Device B must not see Device A favorites: {favorites:?}");
        }
        other => panic!("expected empty PromptFavorites for Device B, got {other:?}"),
    }
    assert!(matches!(
        send_query_collect(&mut ws_b, Query::DeletePromptFavorite { id: "fav-a-1".into() }, &mut b_ev).await,
        QueryResult::Error { .. }
    ));

    // 3. Secret in favorite (`sk-ant-...`) is rejected with QueryResult::Error (POL-UI-03).
    assert!(matches!(
        send_query_collect(
            &mut ws_a,
            Query::SavePromptFavorite {
                id: "fav-secret".into(),
                label: "Leak".into(),
                body: "use sk-ant-api03-secretvalue1234".into(),
                mode: "general_chat".into(),
                pinned: false,
            },
            &mut a_ev,
        )
        .await,
        QueryResult::Error { .. }
    ));

    // 4. Device A can delete its own favorite cleanly.
    assert_eq!(
        send_query_collect(&mut ws_a, Query::DeletePromptFavorite { id: "fav-a-1".into() }, &mut a_ev).await,
        QueryResult::Done
    );
    match send_query_collect(&mut ws_a, Query::PromptFavorites, &mut a_ev).await {
        QueryResult::PromptFavorites { favorites } => assert!(favorites.is_empty()),
        other => panic!("expected empty PromptFavorites after delete, got {other:?}"),
    }

    // 5. Query::Providers returns claude-cli gate_ready == true and agy-cli gate_ready == false (POL-AUTH-04).
    match send_query_collect(&mut ws_a, Query::Providers, &mut a_ev).await {
        QueryResult::Providers { providers } => {
            let claude = providers.iter().find(|p| p.id == "claude-cli").expect("claude-cli present");
            assert!(claude.gate_ready, "claude-cli must be gate_ready");
            assert!(claude.gate_reason.is_none());

            let agy = providers.iter().find(|p| p.id == "agy-cli").expect("agy-cli present");
            assert!(!agy.gate_ready, "agy-cli must be fail-closed (POL-AUTH-04)");
            assert!(agy.gate_reason.is_some());
        }
        other => panic!("expected Providers result, got {other:?}"),
    }

    // 6. Query::UncertainPublishes succeeds cleanly when no pending uncertain publishes exist.
    assert_eq!(
        send_query_collect(&mut ws_a, Query::UncertainPublishes, &mut a_ev).await,
        QueryResult::UncertainPublishes { publishes: vec![] }
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn set_model_respawns_idle_agent_and_switch_provider_enforces_gates_and_handoff() {
    let (url, ws_dir) = server().await;
    let (mut ws, _) = connect(&url, "secret", PROTOCOL_VERSION, Some(0)).await;
    let mut seen = vec![];

    // 1. Create a Mock session with initial model "sonnet".
    let Outcome::Ok { session_id: Some(sid), .. } = send_cmd_collect(
        &mut ws,
        Command::CreateSession { agent: AgentKind::Mock, model: Some("sonnet".into()), workspace: ws_dir },
        &mut seen,
    )
    .await
    else {
        panic!("session creation should succeed");
    };

    // Helper: send a prompt and wait for the next AgentMessage + Completed.
    async fn ask_turn(ws: &mut Ws, seen: &mut Vec<HostMsg>, sid: Uuid, prompt: &str) -> String {
        let out = send_cmd_collect(ws, Command::SendMessage { session_id: sid, text: prompt.into() }, seen).await;
        assert!(matches!(out, Outcome::Ok { task_id: Some(_), .. }), "{out:?}");
        let mut reply = String::new();
        loop {
            let msg = recv(ws).await;
            if let HostMsg::Event(Event { session_id, body, .. }) = &msg
                && *session_id == sid
            {
                match body {
                    EventBody::AgentMessage { text } => reply = text.clone(),
                    EventBody::TaskStateChanged { state: TaskState::Completed } => return reply,
                    _ => {}
                }
            }
            seen.push(msg);
        }
    }

    // Turn 1 runs on "sonnet".
    assert_eq!(ask_turn(&mut ws, &mut seen, sid, "model?").await, "model=sonnet handoff=0");

    // 2. Slice 1: Change model mid-session -> idle handle is dropped and next turn uses "opus".
    let out =
        send_cmd_collect(&mut ws, Command::SetModel { session_id: sid, model: Some("opus".into()) }, &mut seen).await;
    assert!(matches!(out, Outcome::Ok { session_id: Some(s), .. } if s == sid));
    assert_eq!(ask_turn(&mut ws, &mut seen, sid, "model?").await, "model=opus handoff=0");

    // 3. Slice 3: Unverified CLI profile (`agy-cli`) is rejected fail-closed by POL-AUTH-04.
    let blocked = send_cmd_collect(
        &mut ws,
        Command::SwitchProvider { session_id: sid, profile_id: "agy-cli".into(), model: Some("gemini-2.5-pro".into()) },
        &mut seen,
    )
    .await;
    assert!(matches!(blocked, Outcome::Err { code: ErrorCode::BadRequest, .. }), "{blocked:?}");

    // 4. Slice 3: Switching provider to `"mock"` with a new model clears resume_token and hands off prior turns.
    let switched = send_cmd_collect(
        &mut ws,
        Command::SwitchProvider { session_id: sid, profile_id: "mock".into(), model: Some("gpt-4.1".into()) },
        &mut seen,
    )
    .await;
    assert!(matches!(switched, Outcome::Ok { session_id: Some(s), .. } if s == sid));
    let reply = ask_turn(&mut ws, &mut seen, sid, "model?").await;
    assert!(reply.starts_with("model=gpt-4.1 handoff="), "expected handoff on switched provider: {reply}");
    assert!(!reply.ends_with("handoff=0"), "expected non-zero handoff messages: {reply}");
}

/// Stand-in for `ego-browser nodejs -e <script>`: connects back to the port in the script,
/// sends the token, then a frame for the first watched space every 100 ms (or idle if none).
const FAKE_EGO: &str = r#"#!/usr/bin/env python3
import json, os, re, socket, sys, time
src = sys.argv[3]
open(os.environ["PAO_FAKE_EGO_PIDS"], "a").write(f"{os.getpid()}\n")
names = json.loads(re.search(r"const NAMES = (.*);", src).group(1))
port = int(re.search(r"\.connect\((\d+),", src).group(1))
token = re.search(r'emit\(("[0-9a-f]+")\);', src).group(1)
s = socket.create_connection(("127.0.0.1", port))
s.sendall((json.loads(token) + "\n").encode())
while True:
    line = {"space": names[0], "title": "T", "url": "https://a", "data": "/9j/AA=="} if names else None
    s.sendall((("@@FRAME " + json.dumps(line)) if line else "@@IDLE").encode() + b"\n")
    time.sleep(0.1)
"#;

/// `UX-10@1`: frames reach only the watching connection, never the event log, and the
/// capture process is gone within 1 s of unwatching.
#[tokio::test]
async fn browser_live_view_streams_only_while_watching_and_is_never_stored() {
    let dir = std::env::temp_dir().join(format!("pao-ws-live-{}", Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = dir.canonicalize().unwrap();
    let ego = dir.join("fake-ego");
    std::fs::write(&ego, FAKE_EGO).unwrap();
    std::fs::set_permissions(&ego, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let pids = dir.join("pids");
    // SAFETY: set once before the host spawns any child; no other thread reads it concurrently.
    unsafe { std::env::set_var("PAO_FAKE_EGO_PIDS", &pids) };

    let engine =
        common::spawn_with_skills(Config::new(dir.join("data")), pao_store::Store::open_in_memory().unwrap()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let gw = pao_host::server::Gateway {
        ego_bin: Some(ego),
        device_token: Some("device".into()),
        ..pao_host::server::Gateway::local(engine, "owner".into(), dir.join("data"))
    };
    tokio::spawn(pao_host::server::serve(listener, gw));

    let (mut owner, _) = connect(&url, "owner", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let create = Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: dir.join("ws") };
    send(&mut owner, &ClientMsg::Command { cmd_id: Uuid::now_v7(), cmd: create }).await;
    let session = loop {
        if let HostMsg::CommandResult { outcome: Outcome::Ok { session_id: Some(s), .. }, .. } = recv(&mut owner).await
        {
            break s;
        }
    };
    let (_, welcome) = connect(&url, "owner", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let HostMsg::Welcome { latest_seq: seq_before, .. } = welcome else { panic!("{welcome:?}") };

    // A bystander connection that does not watch, and a device that owns no session.
    let (mut bystander, _) = connect(&url, "owner", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let (mut device, _) = connect(&url, "device", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let watch = |on| ClientMsg::Query { query_id: Uuid::now_v7(), query: Query::WatchBrowser { on } };
    send(&mut device, &watch(true)).await;
    send(&mut owner, &watch(true)).await;

    let mut frames = 0;
    while frames < 3 {
        match recv(&mut owner).await {
            HostMsg::BrowserFrame { session_id, jpeg_base64, .. } => {
                assert_eq!(session_id, session);
                assert_eq!(jpeg_base64, "/9j/AA==");
                frames += 1;
                if frames == 1 {
                    // Unacked: the host holds further frames (fake ego sends every 100 ms).
                    let held = tokio::time::timeout(Duration::from_millis(500), async {
                        loop {
                            if let HostMsg::BrowserFrame { .. } = recv(&mut owner).await {
                                break;
                            }
                        }
                    })
                    .await;
                    assert!(held.is_err(), "a second frame arrived before the ack");
                }
                let ack = ClientMsg::Query { query_id: Uuid::now_v7(), query: Query::BrowserFrameAck };
                send(&mut owner, &ack).await;
            }
            HostMsg::QueryResult { result: QueryResult::Done, .. } | HostMsg::Event(_) => {}
            other => panic!("{other:?}"),
        }
    }
    loop {
        match recv(&mut device).await {
            HostMsg::BrowserIdle => break,
            HostMsg::BrowserFrame { .. } => panic!("device must not see the owner's browser"),
            _ => {}
        }
    }
    send(&mut bystander, &ClientMsg::Ping).await;
    loop {
        match recv(&mut bystander).await {
            HostMsg::Pong => break,
            HostMsg::BrowserFrame { .. } | HostMsg::BrowserIdle => panic!("non-watching connection got a frame"),
            _ => {}
        }
    }

    send(&mut owner, &watch(false)).await;
    send(&mut device, &watch(false)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    for pid in std::fs::read_to_string(&pids).unwrap().lines() {
        let alive = std::process::Command::new("kill").args(["-0", pid]).status().unwrap().success();
        assert!(!alive, "capture process {pid} still running 1s after unwatch");
    }

    let (_, welcome) = connect(&url, "owner", PROTOCOL_VERSION, Some(u64::MAX)).await;
    let HostMsg::Welcome { latest_seq, .. } = welcome else { panic!("{welcome:?}") };
    assert_eq!(latest_seq, seq_before, "frames must not be written to the event log");
}

#[tokio::test]
async fn orch19_ux13_local_cli_control_opt_in_subfolder_creation_and_immediate_revoke() {
    let dir = std::env::temp_dir().join(format!("pao-orch19-ws-{}", Uuid::now_v7()));
    let data_dir = dir.join("data");
    let local_root = dir.join("local-projects");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&local_root).unwrap();
    let canon_dir = dir.canonicalize().unwrap();
    let canon_data = canon_dir.join("data");
    let canon_local = canon_dir.join("local-projects");

    let cfg = Config { approval_ttl_ms: 60_000, ..Config::new(canon_data.clone()) };
    let engine = common::spawn_with_skills(cfg, pao_store::Store::open_in_memory().unwrap()).unwrap();

    let code = pao_host::devices::new_pairing_code(&canon_data).unwrap();
    let kp = pao_e2e::generate();
    let dev = pao_host::devices::authorize(
        &canon_data,
        &kp.public,
        &pao_e2e::DeviceHello { pair_code: Some(code), device_name: "Owner iPhone".into() },
    )
    .unwrap();
    assert!(!dev.local_cli_control);

    let sessions: pao_host::server::DeviceSessions = Default::default();
    let dev_tok = "tok-iphone-1".to_string();
    sessions
        .write()
        .unwrap()
        .insert(dev_tok.clone(), pao_host::server::DeviceIdentity { id: dev.id.clone(), name: dev.name.clone() });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let gw = pao_host::server::Gateway::local(engine, "owner-secret".into(), canon_data.clone());
    tokio::spawn(pao_host::server::serve_with_sessions(listener, gw, sessions.clone()));

    let (mut owner, owner_welcome) = connect(&url, "owner-secret", PROTOCOL_VERSION, None).await;
    assert!(matches!(owner_welcome, HostMsg::Welcome { is_owner: true, local_cli_control: true, .. }));

    // 1. Default Fail-Closed: paired device starts with local_cli_control=false, cannot list or open Mac local folders.
    let (mut phone, phone_welcome) = connect(&url, &dev_tok, PROTOCOL_VERSION, None).await;
    assert!(matches!(phone_welcome, HostMsg::Welcome { is_owner: false, local_cli_control: false, .. }));

    send(&mut phone, &ClientMsg::Query { query_id: Uuid::now_v7(), query: Query::ListLocalWorkspaces }).await;
    let res = recv(&mut phone).await;
    assert!(matches!(res, HostMsg::QueryResult { result: QueryResult::Error { .. }, .. }));

    send(
        &mut phone,
        &ClientMsg::Command {
            cmd_id: Uuid::now_v7(),
            cmd: Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: canon_local.join("new-app") },
        },
    )
    .await;
    let outcome = recv(&mut phone).await;
    assert!(matches!(
        outcome,
        HostMsg::CommandResult { outcome: Outcome::Err { code: ErrorCode::Unauthorized, .. }, .. }
    ));
    assert!(!canon_local.join("new-app").exists());

    // Device cannot grant itself local_cli_control.
    send(
        &mut phone,
        &ClientMsg::Query {
            query_id: Uuid::now_v7(),
            query: Query::SetDeviceLocalCliControl { id: dev.id.clone(), enabled: true },
        },
    )
    .await;
    let deny_self = recv(&mut phone).await;
    assert!(matches!(deny_self, HostMsg::QueryResult { result: QueryResult::Error { .. }, .. }));

    // 2. Owner opts in device -> phone gets live event, can ListLocalWorkspaces, and auto-creates safe subfolder.
    send(
        &mut owner,
        &ClientMsg::Query {
            query_id: Uuid::now_v7(),
            query: Query::SetDeviceLocalCliControl { id: dev.id.clone(), enabled: true },
        },
    )
    .await;
    let mut enabled_ok = false;
    for _ in 0..4 {
        match recv(&mut owner).await {
            HostMsg::QueryResult { result: QueryResult::Done, .. } => {
                enabled_ok = true;
                break;
            }
            HostMsg::Event(Event {
                body: EventBody::DeviceLocalCliControlChanged { device_id, enabled: true },
                ..
            }) if device_id == dev.id => {}
            other => panic!("unexpected owner msg: {other:?}"),
        }
    }
    assert!(enabled_ok);

    // Phone receives live DeviceLocalCliControlChanged(true).
    match recv(&mut phone).await {
        HostMsg::Event(Event {
            body: EventBody::DeviceLocalCliControlChanged { device_id, enabled: true }, ..
        }) => {
            assert_eq!(device_id, dev.id);
        }
        other => panic!("expected live enable event on phone, got {other:?}"),
    }

    send(&mut phone, &ClientMsg::Query { query_id: Uuid::now_v7(), query: Query::ListLocalWorkspaces }).await;
    assert!(matches!(recv(&mut phone).await, HostMsg::QueryResult { result: QueryResult::LocalWorkspaces { .. }, .. }));

    // Forbidden paths (e.g. ~/.pao, ~ home root, ..) stay blocked even when opted in.
    for bad_ws in [canon_data.clone(), PathBuf::from("~"), canon_local.join("../data")] {
        send(
            &mut phone,
            &ClientMsg::Command {
                cmd_id: Uuid::now_v7(),
                cmd: Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: bad_ws },
            },
        )
        .await;
        assert!(matches!(
            recv(&mut phone).await,
            HostMsg::CommandResult { outcome: Outcome::Err { code: ErrorCode::Unauthorized, .. }, .. }
        ));
    }

    // Valid new project subfolder auto-creates directory and starts session cleanly.
    let new_proj = canon_local.join("brand-new-app");
    send(
        &mut phone,
        &ClientMsg::Command {
            cmd_id: Uuid::now_v7(),
            cmd: Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: new_proj.clone() },
        },
    )
    .await;
    let mut created_sid = None;
    for _ in 0..4 {
        match recv(&mut phone).await {
            HostMsg::CommandResult { outcome: Outcome::Ok { session_id: Some(sid), .. }, .. } => {
                created_sid = Some(sid);
                break;
            }
            HostMsg::Event(_) => {}
            other => panic!("unexpected phone create msg: {other:?}"),
        }
    }
    assert!(created_sid.is_some());
    assert!(new_proj.is_dir(), "new project subfolder should be auto-created");

    // 3. Owner revokes local_cli_control -> active connection is kicked and token purged immediately.
    send(
        &mut owner,
        &ClientMsg::Query {
            query_id: Uuid::now_v7(),
            query: Query::SetDeviceLocalCliControl { id: dev.id.clone(), enabled: false },
        },
    )
    .await;
    let mut disabled_ok = false;
    for _ in 0..4 {
        if matches!(recv(&mut owner).await, HostMsg::QueryResult { result: QueryResult::Done, .. }) {
            disabled_ok = true;
            break;
        }
    }
    assert!(disabled_ok);

    // Phone receives unauthorized kick or socket close.
    let mut kicked = false;
    for _ in 0..4 {
        match tokio::time::timeout(Duration::from_secs(3), phone.next()).await {
            Ok(Some(Ok(Message::Text(txt)))) => {
                if let Ok(HostMsg::Error { code: ErrorCode::Unauthorized, .. }) =
                    serde_json::from_str::<HostMsg>(txt.as_str())
                {
                    kicked = true;
                    break;
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                kicked = true;
                break;
            }
            _ => break,
        }
    }
    assert!(kicked, "active device socket must be immediately terminated on permission revocation");
    assert!(
        !sessions.read().unwrap().contains_key(&dev_tok),
        "ephemeral device session token must be purged on revocation"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
