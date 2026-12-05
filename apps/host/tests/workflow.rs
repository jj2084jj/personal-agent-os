//! Phase 4 orchestration against the mock agent.

mod common;

use common::Harness;
use pao_protocol::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn tmp() -> PathBuf {
    common::tmp("pao-wf")
}

async fn boot(dir: PathBuf) -> Harness {
    common::boot(dir, 60_000).await
}

fn step(id: &str, prompt: &str, deps: &[&str]) -> StepSpec {
    StepSpec {
        id: id.into(),
        prompt: prompt.into(),
        depends_on: deps.iter().map(|d| d.to_string()).collect(),
        isolate: false,
        timeout_secs: None,
        role_id: None,
        profile_id: None,
        model: None,
        agent: None,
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
        parent_session_id: None,
        batch_approved: false,
        office_room_id: None,
        office_task_id: None,
    }
}

async fn run_wf(h: &mut Harness, w: WorkflowSpec) -> WorkflowId {
    match h.cmd(Command::RunWorkflow { workflow: w }).await {
        Outcome::Ok { session_id: Some(id), .. } => id,
        o => panic!("{o:?}"),
    }
}

/// Collects step states until the workflow finishes.
async fn finish_wf(h: &mut Harness, wf: WorkflowId) -> (bool, Vec<(String, StepState)>) {
    let mut steps = vec![];
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let HostMsg::Event(e) = h.live.recv().await.unwrap() else { continue };
            if e.session_id != wf {
                continue;
            }
            match e.body {
                EventBody::WorkflowStepChanged { step_id, state, .. } => steps.push((step_id, state)),
                EventBody::WorkflowFinished { ok, .. } => return ok,
                _ => {}
            }
        }
    })
    .await
    .map(|ok| (ok, steps))
    .expect("workflow did not finish")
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
    let wf = run_wf(&mut h, w).await;
    let (ok, steps) = finish_wf(&mut h, wf).await;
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
    let wf = run_wf(&mut h, w).await;
    let (ok, steps) = finish_wf(&mut h, wf).await;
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
    let wf = run_wf(&mut h, w).await;
    let (ok, steps) = finish_wf(&mut h, wf).await;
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
    let wf = run_wf(&mut h, spec(&repo, vec![a, b])).await;
    let (ok, steps) = finish_wf(&mut h, wf).await;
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
async fn ai_proposed_workflow_is_validated_then_auto_starts() {
    let mut h = boot(tmp()).await;
    let s = h.session().await;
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
    // A valid plan starts on the host without asking (D-030).
    let valid = r#"workflow {"name":"ok","workspace":"/etc","steps":[{"id":"a","prompt":"echo"}]}"#;
    loop {
        if let HostMsg::Event(Event { body: EventBody::TaskStateChanged { state: TaskState::Completed }, .. }) =
            h.live.recv().await.unwrap()
        {
            break;
        }
    }
    h.engine.command(Uuid::now_v7(), Command::SendMessage { session_id: s, text: valid.into() }).await;
    let started = loop {
        if let HostMsg::Event(Event { body: EventBody::WorkflowStarted { spec, .. }, .. }) =
            h.live.recv().await.unwrap()
        {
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
        let wf = run_wf(&mut h, spec(&dir.join("ws"), vec![step("a", "hang", &[]), step("b", "echo", &["a"])])).await;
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
    let wf2 = run_wf(&mut h, spec(&dir.join("ws"), vec![step("a", "hang", &[]), step("b", "echo", &["a"])])).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let o = h.cmd(Command::CancelWorkflow { workflow_id: wf2 }).await;
    assert!(matches!(o, Outcome::Ok { .. }), "{o:?}");
    let (ok, steps) = finish_wf(&mut h, wf2).await;
    assert!(!ok);
    assert!(matches!(final_state(&steps, "b"), StepState::Skipped { .. }));
}

#[tokio::test]
async fn waiting_for_approval_does_not_count_toward_step_timeout() {
    let mut h = boot(tmp()).await;
    let mut s = step("a", "tool deploy", &[]);
    s.timeout_secs = Some(1);
    let w = spec(&h.ws, vec![s]);
    let wf = run_wf(&mut h, w).await;
    let r = h.approval().await;
    // Sit on the approval for twice the step's limit.
    tokio::time::sleep(Duration::from_millis(2_200)).await;
    h.engine.approve_once(&r).await;
    let (ok, steps) = finish_wf(&mut h, wf).await;
    assert!(ok, "{steps:?}");
}
