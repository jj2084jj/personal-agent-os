//! Skill evals: run a skill's `[[evals]]` against the real agent in a throwaway
//! host (temp data dir + temp workspace, all approvals auto-granted there) and
//! score them. Used to compare an installed version with a candidate before the
//! user installs it. Evals never touch the user's real data dir or workspace.

use crate::engine::{Config, Engine};
use pao_protocol::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Report {
    pub version: String,
    pub passed: usize,
    pub total: usize,
    pub cost_usd: f64,
    pub notes: Vec<String>,
}

pub struct EvalEnv {
    pub claude_bin: PathBuf,
    pub mcp_bin: PathBuf,
    pub ego_bin: PathBuf,
    pub model: String,
}

fn copy_skills(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Ok(lock) = std::fs::read(from.join("skills.lock.json")) {
        std::fs::write(to.join("skills.lock.json"), lock)?;
    }
    let src = from.join("skills");
    if src.is_dir() {
        let status = std::process::Command::new("cp").arg("-R").arg(&src).arg(to).status()?;
        if !status.success() {
            return Err(std::io::Error::other("copying skills failed"));
        }
    }
    Ok(())
}

/// `skills_from`: the data dir whose skills are the baseline. `candidate`: a skill
/// directory to install on top (in the temp copy only).
pub async fn run(
    env: &EvalEnv,
    skills_from: &Path,
    candidate: Option<&Path>,
    skill_id: &str,
) -> anyhow::Result<Report> {
    let root = std::env::temp_dir().join(format!("pao-eval-{}", Uuid::now_v7()));
    let data = root.join("data");
    std::fs::create_dir_all(&data)?;
    copy_skills(skills_from, &data)?;
    if let Some(c) = candidate {
        pao_skills::install(&data, c).map_err(anyhow::Error::msg)?;
    }
    let registry = pao_skills::Registry::load(&data).map_err(anyhow::Error::msg)?;
    let skill = registry.skills.get(skill_id).ok_or_else(|| anyhow::anyhow!("unknown skill {skill_id}"))?;
    let mut report = Report {
        version: skill.manifest.version.clone(),
        passed: 0,
        total: skill.manifest.evals.len(),
        cost_usd: 0.0,
        notes: vec![],
    };
    for (n, eval) in skill.manifest.evals.iter().enumerate() {
        let ws = root.join(format!("ws{n}"));
        std::fs::create_dir_all(&ws)?;
        let cfg = Config {
            claude_bin: env.claude_bin.clone(),
            mcp: Some((env.mcp_bin.clone(), env.ego_bin.clone())),
            ..Config::new(data.canonicalize()?)
        };
        let engine = Engine::spawn(cfg, pao_store::Store::open_in_memory()?)?;
        let mut live = engine.subscribe(u64::MAX).await.ok_or_else(|| anyhow::anyhow!("engine"))?.live;
        let create = Command::CreateSession { agent: AgentKind::Claude, model: Some(env.model.clone()), workspace: ws };
        let Outcome::Ok { session_id: Some(session_id), .. } = engine.command(Uuid::now_v7(), create).await else {
            anyhow::bail!("could not create eval session");
        };
        let text = format!("Load the host skill \"{skill_id}\" with skill_load, then do this task:\n{}", eval.prompt);
        engine.command(Uuid::now_v7(), Command::SendMessage { session_id, text }).await;
        let (mut tools, mut said, mut activated) = (vec![], String::new(), false);
        let finished = tokio::time::timeout(Duration::from_secs(240), async {
            loop {
                let Ok(HostMsg::Event(e)) = live.recv().await else { continue };
                match e.body {
                    EventBody::ApprovalRequested(r) => {
                        let respond = Command::RespondApproval {
                            approval_id: r.approval_id,
                            action_hash: r.action_hash,
                            response: ApprovalResponse::ApproveOnce,
                        };
                        engine.command(Uuid::now_v7(), respond).await;
                    }
                    EventBody::ToolStarted { name, .. } => tools.push(name),
                    EventBody::AgentMessage { text } => said.push_str(&text.to_lowercase()),
                    EventBody::SkillActivated { skill_id: s, .. } if s == skill_id => activated = true,
                    EventBody::Usage { cost_usd: Some(c), .. } => report.cost_usd += c,
                    EventBody::TaskStateChanged { state } if state.is_terminal() => return state,
                    _ => {}
                }
            }
        })
        .await;
        engine.shutdown();
        let mut fails = vec![];
        match finished {
            Ok(TaskState::Completed) => {}
            Ok(other) => fails.push(format!("task ended {other:?}")),
            Err(_) => fails.push("timed out".into()),
        }
        if !activated {
            fails.push("skill was not loaded".into());
        }
        fails.extend(eval.expect_tools.iter().filter(|t| !tools.contains(t)).map(|t| format!("did not use {t}")));
        fails.extend(
            eval.expect_text.iter().filter(|t| !said.contains(&t.to_lowercase())).map(|t| format!("did not say {t:?}")),
        );
        if fails.is_empty() {
            report.passed += 1;
        } else {
            report.notes.push(format!("eval {n}: {}", fails.join("; ")));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    Ok(report)
}
