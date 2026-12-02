//! Shared integration test harness for `apps/host/tests/*`.
#![allow(dead_code)]

use pao_host::engine::{Config, Engine, EngineHandle};
use pao_protocol::*;
use pao_store::Store;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

pub struct Harness {
    pub engine: EngineHandle,
    pub live: Receiver<HostMsg>,
    pub dir: PathBuf,
    pub ws: PathBuf,
}

pub fn tmp(prefix: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::now_v7()));
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("ws")).unwrap();
    d.canonicalize().unwrap()
}

pub async fn boot(dir: PathBuf, ttl_ms: i64) -> Harness {
    let cfg = Config { approval_ttl_ms: ttl_ms, ..Config::new(dir.join("data")) };
    boot_with(dir, cfg).await
}

pub async fn boot_with(dir: PathBuf, cfg: Config) -> Harness {
    let engine = Engine::spawn(cfg, Store::open(&dir.join("data/events.db")).unwrap()).unwrap();
    let live = engine.subscribe(u64::MAX).await.unwrap().live;
    Harness { engine, live, ws: dir.join("ws"), dir }
}

impl Harness {
    pub async fn cmd(&self, cmd: Command) -> Outcome {
        self.engine.command(Uuid::now_v7(), cmd).await
    }

    pub async fn session(&self) -> SessionId {
        match self.cmd(Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: self.ws.clone() }).await
        {
            Outcome::Ok { session_id: Some(s), .. } => s,
            o => panic!("{o:?}"),
        }
    }

    pub async fn send(&self, session_id: SessionId, text: &str) -> TaskId {
        match self.cmd(Command::SendMessage { session_id, text: text.into() }).await {
            Outcome::Ok { task_id: Some(t), .. } => t,
            o => panic!("{o:?}"),
        }
    }

    /// Next persisted event matching `f`, skipping others.
    pub async fn wait<F: Fn(&EventBody) -> bool>(&mut self, f: F) -> Event {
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

    pub async fn approval(&mut self) -> ApprovalRequest {
        match self.wait(|b| matches!(b, EventBody::ApprovalRequested(_))).await.body {
            EventBody::ApprovalRequested(r) => r,
            _ => unreachable!(),
        }
    }

    pub async fn state(&mut self, s: TaskState) {
        self.wait(|b| matches!(b, EventBody::TaskStateChanged { state } if *state == s)).await;
    }

    pub fn events(&self) -> Vec<Event> {
        Store::open(&self.dir.join("data/events.db")).unwrap().events_after(0).unwrap()
    }
}

pub fn respond(r: &ApprovalRequest, response: ApprovalResponse) -> Command {
    Command::RespondApproval { approval_id: r.approval_id, action_hash: r.action_hash.clone(), response }
}
