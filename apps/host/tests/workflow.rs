//! Phase 4 orchestration against the mock agent.

use pao_host::engine::{Config, Engine, EngineHandle};
use pao_protocol::*;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

struct H {
    engine: EngineHandle,
    live: Receiver<HostMsg>,
    dir: PathBuf,
}

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("pao-wf-{}", Uuid::now_v7()));
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("ws")).unwrap();
    d.canonicalize().unwrap()
}

async fn boot(dir: PathBuf) -> H {
    let cfg = Config { approval_ttl_ms: 60_000, ..Config::new(dir.join("data")) };
    let engine = Engine::spawn(cfg, pao_store::Store::open(&dir.join("data/events.db")).unwrap()).unwrap();
    let live = engine.subscribe(u64::MAX).await.unwrap().live;
    H { engine, live, dir }
}

fn step(id: &str, prompt: &str, deps: &[&str]) -> StepSpec {
    StepSpec {
        id: id.into(),
        prompt: prompt.into(),
        depends_on: deps.iter().map(|d| d.to_string()).collect(),
        isolate: false,
        timeout_secs: None,
    }
}

fn spec(ws: &Path, steps: Vec<StepSpec>) -> WorkflowSpec {
    WorkflowSpec {
        name: "t".into(),
        workspace: ws.into(),
        steps,
        max_parallel: 2,
        budget_usd: None,
        model: None,
        agent: AgentKind::Mock,
    }
}

impl H {
    async fn run(&mut self, w: WorkflowSpec) -> WorkflowId {
        match self.engine.command(Uuid::now_v7(), Command::RunWorkflow { workflow: w }).await {
            Outcome::Ok { session_id: Some(id), .. } => id,
            o => panic!("{o:?}"),
        }
    }

    /// Collects step states until the workflow finishes.
    async fn finish(&mut self, wf: WorkflowId) -> (bool, Vec<(String, StepState)>) {
        let mut steps = vec![];
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let HostMsg::Event(e) = self.live.recv().await.unwrap() else { continue };
                if e.session_id != wf {
                    continue;
                }
                match e.body {
                    EventBody::WorkflowStepChanged { step_id, state } => steps.push((step_id, state)),
                    EventBody::WorkflowFinished { ok, .. } => return ok,
                    _ => {}
                }
            }
        })
        .await
        .map(|ok| (ok, steps))
        .expect("workflow did not finish")
    }

    fn events(&self) -> Vec<Event> {
        pao_store::Store::open(&self.dir.join("data/events.db")).unwrap().events_after(0).unwrap()
    }
}

fn final_state<'a>(steps: &'a [(String, StepState)], id: &str) -> &'a StepState {
    &steps.iter().rev().find(|(s, _)| s == id).unwrap().1
}

#[tokio::test]
async fn diamond_runs_in_dependency_order_with_context() {
    let mut h = boot(tmp()).await;
    let w = spec(
        &h.dir.join("ws"),
        vec![
            step("d", "echo", &["b", "c"]),
            step("b", "echo", &["a"]),
            step("c", "echo", &["a"]),
            step("a", "echo", &[]),
        ],
    );
    let wf = h.run(w).await;
    let (ok, steps) = h.finish(wf).await;
    assert!(ok, "{steps:#?}");
    let order: Vec<&str> =
        steps.iter().filter(|(_, s)| matches!(s, StepState::Running { .. })).map(|(id, _)| id.as_str()).collect();
    assert_eq!(order[0], "a");
    assert_eq!(order[3], "d");
    // d got b's and c's results as context.
    let d_prompt = h
        .events()
        .iter()
        .filter_map(|e| match &e.body {
            EventBody::TaskCreated { text } if text.contains("step \"d\"") => Some(text.clone()),
            _ => None,
        })
        .next()
        .unwrap();
    assert!(d_prompt.contains("Result of step \"b\"") && d_prompt.contains("Result of step \"c\""), "{d_prompt}");
}

#[tokio::test]
async fn failure_skips_dependents_but_not_independent_steps() {
    let mut h = boot(tmp()).await;
    let w = spec(&h.dir.join("ws"), vec![step("a", "fail", &[]), step("b", "echo", &["a"]), step("c", "echo", &[])]);
    let wf = h.run(w).await;
    let (ok, steps) = h.finish(wf).await;
    assert!(!ok);
    assert!(matches!(final_state(&steps, "a"), StepState::Failed { .. }));
    assert!(matches!(final_state(&steps, "b"), StepState::Skipped { .. }));
    assert_eq!(final_state(&steps, "c"), &StepState::Done);
}

#[tokio::test]
async fn budget_stops_the_workflow() {
    let mut h = boot(tmp()).await;
    let mut w = spec(
        &h.dir.join("ws"),
        vec![step("a", "cost 0.6", &[]), step("b", "cost 0.6", &["a"]), step("c", "echo", &["b"])],
    );
    w.budget_usd = Some(1.0);
    let wf = h.run(w).await;
    let (ok, steps) = h.finish(wf).await;
    assert!(!ok);
    assert_eq!(final_state(&steps, "a"), &StepState::Done);
    assert!(
        matches!(final_state(&steps, "b"), StepState::Failed { reason } if reason.contains("budget")),
        "{steps:#?}"
    );
    assert!(matches!(final_state(&steps, "c"), StepState::Skipped { .. }));
}

#[tokio::test]
async fn isolated_steps_get_their_own_git_worktrees() {
    let mut h = boot(tmp()).await;
    let repo = h.dir.join("ws");
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap().status.success())
    };
    git(&["init", "-q"]);
    git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"]);
    let mut a = step("a", "echo", &[]);
    let mut b = step("b", "echo", &[]);
    a.isolate = true;
    b.isolate = true;
    let wf = h.run(spec(&repo, vec![a, b])).await;
    let (ok, steps) = h.finish(wf).await;
    assert!(ok, "{steps:#?}");
    let dirs: Vec<PathBuf> = steps
        .iter()
        .filter_map(|(_, s)| match s {
            StepState::Running { workspace, .. } => Some(workspace.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(dirs.len(), 2);
    assert_ne!(dirs[0], dirs[1]);
    for d in &dirs {
        assert_ne!(d, &repo);
        assert!(d.join(".git").exists(), "{d:?} is a worktree");
    }
}

#[tokio::test]
async fn ai_proposed_workflow_is_validated_and_needs_approval() {
    let mut h = boot(tmp()).await;
    let s = match h
        .engine
        .command(
            Uuid::now_v7(),
            Command::CreateSession { agent: AgentKind::Mock, model: None, workspace: h.dir.join("ws") },
        )
        .await
    {
        Outcome::Ok { session_id: Some(s), .. } => s,
        o => panic!("{o:?}"),
    };
    // A cyclic plan is refused by policy without bothering the user.
    let cyclic = r#"workflow {"name":"x","steps":[{"id":"a","prompt":"p","depends_on":["b"]},{"id":"b","prompt":"p","depends_on":["a"]}]}"#;
    h.engine.command(Uuid::now_v7(), Command::SendMessage { session_id: s, text: cyclic.into() }).await;
    loop {
        if let HostMsg::Event(Event { body: EventBody::PolicyDecision { tool, allowed, reason }, .. }) =
            h.live.recv().await.unwrap()
        {
            assert_eq!((tool.as_str(), allowed), ("mcp__pao__workflow_run", false));
            assert!(reason.contains("cycle"));
            break;
        }
    }
    // A valid plan asks the user; approving it starts the workflow on the host.
    let valid = r#"workflow {"name":"ok","workspace":"/etc","steps":[{"id":"a","prompt":"echo"}]}"#;
    loop {
        if let HostMsg::Event(Event { body: EventBody::TaskStateChanged { state: TaskState::Completed }, .. }) =
            h.live.recv().await.unwrap()
        {
            break;
        }
    }
    h.engine.command(Uuid::now_v7(), Command::SendMessage { session_id: s, text: valid.into() }).await;
    let r = loop {
        if let HostMsg::Event(Event { body: EventBody::ApprovalRequested(r), .. }) = h.live.recv().await.unwrap() {
            break r;
        }
    };
    assert_eq!(r.tool, "mcp__pao__workflow_run");
    assert_eq!(r.risk, Risk::Medium);
    let respond = Command::RespondApproval {
        approval_id: r.approval_id,
        action_hash: r.action_hash,
        response: ApprovalResponse::ApproveOnce,
    };
    h.engine.command(Uuid::now_v7(), respond).await;
    let started = loop {
        if let HostMsg::Event(Event { body: EventBody::WorkflowStarted { spec }, .. }) = h.live.recv().await.unwrap() {
            break spec;
        }
    };
    // The plan's "/etc" workspace was replaced by the session's own workspace.
    assert_eq!(started.workspace, h.dir.join("ws"));
}

#[tokio::test]
async fn cancel_and_restart_end_running_workflows() {
    let dir = tmp();
    let wf = {
        let mut h = boot(dir.clone()).await;
        let wf = h.run(spec(&dir.join("ws"), vec![step("a", "hang", &[]), step("b", "echo", &["a"])])).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        h.engine.shutdown();
        tokio::time::sleep(Duration::from_millis(100)).await;
        wf
    };
    let h = boot(dir.clone()).await;
    let finished = h
        .events()
        .iter()
        .any(|e| e.session_id == wf && matches!(&e.body, EventBody::WorkflowFinished { ok: false, .. }));
    assert!(finished, "restart must close the workflow");

    let mut h = h;
    let wf2 = h.run(spec(&dir.join("ws"), vec![step("a", "hang", &[]), step("b", "echo", &["a"])])).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let o = h.engine.command(Uuid::now_v7(), Command::CancelWorkflow { workflow_id: wf2 }).await;
    assert!(matches!(o, Outcome::Ok { .. }), "{o:?}");
    let (ok, steps) = h.finish(wf2).await;
    assert!(!ok);
    assert!(matches!(final_state(&steps, "b"), StepState::Skipped { .. }));
}
