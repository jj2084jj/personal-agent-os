//! Phase 1 acceptance against the mock agent (docs/ROADMAP.md).

use pao_host::engine::{Config, Engine, EngineHandle};
use pao_protocol::*;
use pao_store::Store;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

struct H {
    engine: EngineHandle,
    live: Receiver<HostMsg>,
    dir: PathBuf,
    ws: PathBuf,
}

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("pao-test-{}", Uuid::now_v7()));
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("ws")).unwrap();
    d.canonicalize().unwrap()
}

async fn boot(dir: PathBuf, ttl_ms: i64) -> H {
    let cfg = Config { approval_ttl_ms: ttl_ms, ..Config::new(dir.join("data")) };
    let engine = Engine::spawn(cfg, Store::open(&dir.join("data/events.db")).unwrap()).unwrap();
    let live = engine.subscribe(u64::MAX).await.unwrap().live;
    H { engine, live, ws: dir.join("ws"), dir }
}

impl H {
    async fn cmd(&self, cmd: Command) -> Outcome {
        self.engine.command(Uuid::now_v7(), cmd).await
    }

    async fn session(&self) -> SessionId {
        match self.cmd(Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: self.ws.clone() }).await
        {
            Outcome::Ok { session_id: Some(s), .. } => s,
            o => panic!("{o:?}"),
        }
    }

    async fn send(&self, session_id: SessionId, text: &str) -> TaskId {
        match self.cmd(Command::SendMessage { session_id, text: text.into() }).await {
            Outcome::Ok { task_id: Some(t), .. } => t,
            o => panic!("{o:?}"),
        }
    }

    /// Next persisted event matching `f`, skipping others.
    async fn wait<F: Fn(&EventBody) -> bool>(&mut self, f: F) -> Event {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let HostMsg::Event(e) = self.live.recv().await.unwrap()
                    && f(&e.body)
                {
                    return e;
                }
            }
        })
        .await
        .expect("timed out waiting for event")
    }

    async fn approval(&mut self) -> ApprovalRequest {
        match self.wait(|b| matches!(b, EventBody::ApprovalRequested(_))).await.body {
            EventBody::ApprovalRequested(r) => r,
            _ => unreachable!(),
        }
    }

    async fn state(&mut self, s: TaskState) {
        self.wait(|b| matches!(b, EventBody::TaskStateChanged { state } if *state == s)).await;
    }

    fn events(&self) -> Vec<Event> {
        Store::open(&self.dir.join("data/events.db")).unwrap().events_after(0).unwrap()
    }
}

fn respond(r: &ApprovalRequest, response: ApprovalResponse) -> Command {
    Command::RespondApproval { approval_id: r.approval_id, action_hash: r.action_hash.clone(), response }
}

#[tokio::test]
async fn chat_turn_completes() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    h.send(s, "hello").await;
    let m = h.wait(|b| matches!(b, EventBody::AgentMessage { .. })).await;
    assert_eq!(m.body, EventBody::AgentMessage { text: "echo: hello".into() });
    h.state(TaskState::Completed).await;
}

#[tokio::test]
async fn approve_runs_tool_reject_does_not() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;

    let t = h.send(s, "tool touch a").await;
    let r = h.approval().await;
    assert_eq!((r.task_id, r.tool.as_str(), r.risk), (t, "Bash", Risk::High));
    h.state(TaskState::WaitingForApproval { approval_id: r.approval_id }).await;
    assert!(matches!(h.cmd(respond(&r, ApprovalResponse::ApproveOnce)).await, Outcome::Ok { .. }));
    h.wait(|b| matches!(b, EventBody::ToolFinished { ok: true, .. })).await;
    h.state(TaskState::Completed).await;

    let t2 = h.send(s, "tool rm x").await;
    let r = h.approval().await;
    h.cmd(respond(&r, ApprovalResponse::Reject { reason: None })).await;
    h.wait(|b| matches!(b, EventBody::AgentMessage { text } if text == "denied")).await;
    h.state(TaskState::Completed).await;
    let ran = h.events().iter().any(|e| e.task_id == Some(t2) && matches!(e.body, EventBody::ToolStarted { .. }));
    assert!(!ran, "rejected tool must not start");
}

#[tokio::test]
async fn tampered_or_reused_approval_is_refused() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    h.send(s, "tool ls").await;
    let r = h.approval().await;

    let bad = Command::RespondApproval {
        approval_id: r.approval_id,
        action_hash: "00".repeat(32),
        response: ApprovalResponse::ApproveOnce,
    };
    assert!(matches!(h.cmd(bad).await, Outcome::Err { code: ErrorCode::ApprovalMismatch, .. }));
    // Still pending after a bad attempt; the genuine answer works once…
    assert!(matches!(h.cmd(respond(&r, ApprovalResponse::ApproveOnce)).await, Outcome::Ok { .. }));
    // …and only once, even with a fresh command id.
    assert!(matches!(
        h.cmd(respond(&r, ApprovalResponse::ApproveOnce)).await,
        Outcome::Err { code: ErrorCode::NotFound, .. }
    ));
}

#[tokio::test]
async fn duplicate_command_id_executes_once() {
    let h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    let id = Uuid::now_v7();
    let cmd = Command::SendMessage { session_id: s, text: "hello".into() };
    let a = h.engine.command(id, cmd.clone()).await;
    let b = h.engine.command(id, cmd).await;
    assert_eq!(a, b);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let created = h.events().iter().filter(|e| matches!(e.body, EventBody::TaskCreated { .. })).count();
    assert_eq!(created, 1);
}

#[tokio::test]
async fn approve_for_session_skips_next_prompt() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    h.send(s, "tool ls").await;
    let r = h.approval().await;
    h.cmd(respond(&r, ApprovalResponse::ApproveForSession)).await;
    h.state(TaskState::Completed).await;
    h.send(s, "tool pwd").await;
    h.wait(|b| matches!(b, EventBody::PolicyDecision { allowed: true, .. })).await;
    h.state(TaskState::Completed).await;
}

#[tokio::test]
async fn policy_hard_deny_never_asks() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    let t = h.send(s, "tool cat ~/.ssh/id_ed25519").await;
    h.wait(|b| matches!(b, EventBody::PolicyDecision { allowed: false, .. })).await;
    h.state(TaskState::Completed).await;
    assert!(!h.events().iter().any(|e| e.task_id == Some(t) && matches!(e.body, EventBody::ApprovalRequested(_))));
}

#[tokio::test]
async fn unanswered_approval_expires_as_deny() {
    let mut h = boot(tmp(), 300).await;
    let s = h.session().await;
    h.send(s, "tool deploy").await;
    let r = h.approval().await;
    h.wait(|b| matches!(b, EventBody::ApprovalResolved { resolution: Resolution::Expired, .. })).await;
    h.wait(|b| matches!(b, EventBody::AgentMessage { text } if text == "denied")).await;
    assert!(matches!(h.cmd(respond(&r, ApprovalResponse::ApproveOnce)).await, Outcome::Err { .. }));
}

#[tokio::test]
async fn host_restart_interrupts_and_keeps_history() {
    let dir = tmp();
    let (s, t, approval_id) = {
        let mut h = boot(dir.clone(), 60_000).await;
        let s = h.session().await;
        let t = h.send(s, "tool make deploy").await;
        let r = h.approval().await;
        h.engine.shutdown();
        tokio::time::sleep(Duration::from_millis(100)).await;
        (s, t, r.approval_id)
    };
    let mut h = boot(dir, 60_000).await;
    let ev = h.events();
    assert!(
        ev.iter()
            .any(|e| e.task_id == Some(t) && e.body == EventBody::TaskStateChanged { state: TaskState::Interrupted })
    );
    assert!(
        ev.iter().any(|e| e.body == EventBody::ApprovalResolved { approval_id, resolution: Resolution::Abandoned })
    );
    assert!(ev.iter().any(|e| matches!(e.body, EventBody::TaskCreated { .. })), "history survives");
    // The session is usable again: a new message respawns the agent (with its resume token).
    h.send(s, "after restart").await;
    h.wait(|b| matches!(b, EventBody::AgentMessage { text } if text == "echo: after restart")).await;
}

#[tokio::test]
async fn cancel_kills_agent_and_session_recovers() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    let t = h.send(s, "hang").await;
    assert!(matches!(
        h.cmd(Command::SendMessage { session_id: s, text: "x".into() }).await,
        Outcome::Err { code: ErrorCode::InvalidState, .. }
    ));
    h.cmd(Command::Cancel { task_id: t }).await;
    h.state(TaskState::Cancelled).await;
    h.send(s, "again").await;
    h.state(TaskState::Completed).await;
}

#[tokio::test]
async fn emergency_stop_cancels_everything() {
    let mut h = boot(tmp(), 60_000).await;
    let (a, b) = (h.session().await, h.session().await);
    h.send(a, "hang").await;
    h.send(b, "tool x").await;
    h.approval().await;
    h.cmd(Command::EmergencyStop).await;
    h.state(TaskState::Cancelled).await;
    h.state(TaskState::Cancelled).await;
}

#[tokio::test]
async fn workspace_validation() {
    let h = boot(tmp(), 60_000).await;
    let bad = [PathBuf::from("/definitely/not/here"), h.dir.join("data")];
    for workspace in bad {
        let o = h.cmd(Command::CreateSession { agent: AgentKind::Mock, model: None, workspace }).await;
        assert!(matches!(o, Outcome::Err { code: ErrorCode::BadRequest, .. }), "{o:?}");
    }
    for model in ["--dangerously-skip-permissions", "haiku; rm -rf /", ""] {
        let o = h
            .cmd(Command::CreateSession { agent: AgentKind::Mock, model: Some(model.into()), workspace: h.ws.clone() })
            .await;
        assert!(matches!(o, Outcome::Err { code: ErrorCode::BadRequest, .. }), "{model}: {o:?}");
    }
    let o = h
        .cmd(Command::CreateSession {
            agent: AgentKind::Mock,
            model: Some("claude-opus-5-5[1m]".into()),
            workspace: h.ws.clone(),
        })
        .await;
    assert!(matches!(o, Outcome::Ok { .. }), "{o:?}");
}

#[tokio::test]
async fn active_skill_restricts_tools_for_the_turn_only() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;

    // "reasoning" allows no tools: Bash is denied without asking.
    let t = h.send(s, "skill reasoning; tool ls").await;
    let a = h.wait(|b| matches!(b, EventBody::SkillActivated { .. })).await;
    assert!(
        matches!(a.body, EventBody::SkillActivated { ref skill_id, ref allowed_tools, .. } if skill_id == "reasoning" && allowed_tools.is_empty())
    );
    h.wait(|b| matches!(b, EventBody::PolicyDecision { tool, allowed: false, .. } if tool == "Bash")).await;
    h.state(TaskState::Completed).await;
    assert!(!h.events().iter().any(|e| e.task_id == Some(t) && matches!(e.body, EventBody::ApprovalRequested(_))));

    // A skill that lists Bash still needs the user's approval for it.
    h.send(s, "skill terminal-execution; tool ls").await;
    let r = h.approval().await;
    assert_eq!(r.tool, "Bash");
    h.cmd(respond(&r, ApprovalResponse::Reject { reason: None })).await;
    h.state(TaskState::Completed).await;

    // Next turn: no skill active, normal approval flow.
    h.send(s, "tool ls").await;
    assert_eq!(h.approval().await.tool, "Bash");

    let stats = pao_host::stats::compute(&h.events());
    assert_eq!(stats.by_skill.get("reasoning"), Some(&(1, 1)));
    assert!(stats.policy_denials >= 1 && stats.approvals_rejected == 1 && stats.approvals_asked == 2);
}

#[tokio::test]
async fn closed_session_rejects_messages() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    h.send(s, "hang").await;
    assert!(matches!(h.cmd(Command::CloseSession { session_id: s }).await, Outcome::Ok { .. }));
    h.state(TaskState::Cancelled).await;
    h.wait(|b| *b == EventBody::SessionClosed).await;
    let o = h.cmd(Command::SendMessage { session_id: s, text: "again".into() }).await;
    assert!(matches!(o, Outcome::Err { code: ErrorCode::InvalidState, .. }), "{o:?}");
}

#[tokio::test]
async fn task_budget_stops_a_runaway_task() {
    let dir = tmp();
    let cfg = Config { task_budget_usd: Some(1.0), ..Config::new(dir.join("data")) };
    let engine = Engine::spawn(cfg, Store::open(&dir.join("data/events.db")).unwrap()).unwrap();
    let live = engine.subscribe(u64::MAX).await.unwrap().live;
    let mut h = H { engine, live, ws: dir.join("ws"), dir };
    let s = h.session().await;
    h.send(s, "cost 0.5").await;
    h.state(TaskState::Completed).await;
    h.send(s, "cost 2.5").await;
    let e = h.wait(|b| matches!(b, EventBody::TaskStateChanged { state: TaskState::Failed { .. } })).await;
    assert!(
        matches!(e.body, EventBody::TaskStateChanged { state: TaskState::Failed { ref reason } } if reason.contains("비용 상한"))
    );
}

#[tokio::test]
async fn delete_artifact_only_inside_the_workspace() {
    let mut h = boot(tmp(), 60_000).await;
    let s = h.session().await;
    std::fs::write(h.ws.join("out.md"), "x").unwrap();
    std::fs::write(h.dir.join("outside.txt"), "keep").unwrap();
    std::os::unix::fs::symlink(h.dir.join("outside.txt"), h.ws.join("link.txt")).unwrap();
    std::fs::create_dir_all(h.ws.join("sub")).unwrap();

    let del = |path: PathBuf| Command::DeleteArtifact { session_id: s, path };
    assert!(matches!(h.cmd(del("out.md".into())).await, Outcome::Ok { .. }));
    assert!(!h.ws.join("out.md").exists());
    h.wait(|b| matches!(b, EventBody::ArtifactDeleted { .. })).await;
    for bad in [
        h.dir.join("outside.txt"),
        "../outside.txt".into(),
        "link.txt".into(),
        "sub".into(),
        h.dir.join("data/events.db"),
    ] {
        let o = h.cmd(del(bad.clone())).await;
        assert!(matches!(o, Outcome::Err { .. }), "{bad:?}: {o:?}");
    }
    assert!(h.dir.join("outside.txt").exists(), "symlink target must survive");
    assert!(h.dir.join("data/events.db").exists());
}
