//! Metrics from the event log (docs: Eval-driven improvement). Pure function over
//! events so it can be tested and reused by evals.

use pao_protocol::{AgentKind, Event, EventBody, Resolution, SessionId, TaskState};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// Cumulative PAO-recorded token and micro-USD cost totals for a single provider profile (`UX-06`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProviderUsageTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
}

fn default_profile_id_for_agent(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude-cli",
        AgentKind::Agy => "agy-cli",
        AgentKind::Codex => "codex-cli",
        AgentKind::Mock => "mock",
    }
}

/// Aggregates cumulative input/output tokens and micro-USD cost per provider profile from the event log.
/// Maps `SessionCreated::agent` to its default profile ID, tracks mid-session switches via
/// `EventBody::ProviderChanged`, and accumulates every `EventBody::Usage` event.
pub fn compute_provider_usage(events: &[Event]) -> HashMap<String, ProviderUsageTotals> {
    let mut session_profile: HashMap<SessionId, String> = HashMap::new();
    let mut totals: HashMap<String, ProviderUsageTotals> = HashMap::new();
    for ev in events {
        match &ev.body {
            EventBody::SessionCreated { agent, .. } => {
                session_profile.insert(ev.session_id, default_profile_id_for_agent(*agent).to_string());
            }
            EventBody::ProviderChanged { profile_id, .. } => {
                session_profile.insert(ev.session_id, profile_id.clone());
            }
            EventBody::Usage { input_tokens, output_tokens, cost_usd } => {
                let Some(profile_id) = session_profile.get(&ev.session_id) else {
                    continue;
                };
                let entry = totals.entry(profile_id.clone()).or_default();
                entry.input_tokens = entry.input_tokens.saturating_add(*input_tokens);
                entry.output_tokens = entry.output_tokens.saturating_add(*output_tokens);
                if let Some(usd) = cost_usd
                    && usd.is_finite()
                    && *usd > 0.0
                {
                    let micros = (*usd * 1_000_000.0).round() as u64;
                    entry.cost_micros = entry.cost_micros.saturating_add(micros);
                }
            }
            _ => {}
        }
    }
    totals
}

#[derive(Debug, Default, PartialEq)]
pub struct Stats {
    pub tasks: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub interrupted: u64,
    pub tool_calls: u64,
    pub tool_errors: u64,
    /// Approvals the user had to answer (human intervention).
    pub approvals_asked: u64,
    pub approvals_rejected: u64,
    pub approvals_expired: u64,
    /// Tool requests the policy refused (violations / blocked attempts).
    pub policy_denials: u64,
    pub cost_usd: f64,
    /// Mean wall time from task creation to its terminal state.
    pub mean_latency_ms: Option<i64>,
    /// skill id → (tasks that activated it, of which completed)
    pub by_skill: BTreeMap<String, (u64, u64)>,
}

pub fn compute(events: &[Event]) -> Stats {
    let mut st = Stats::default();
    let mut started: HashMap<pao_protocol::TaskId, i64> = HashMap::new();
    let mut skills_of: HashMap<pao_protocol::TaskId, Vec<String>> = HashMap::new();
    let mut latency = (0i64, 0i64);
    for e in events {
        match &e.body {
            EventBody::TaskCreated { .. } => {
                st.tasks += 1;
                if let Some(t) = e.task_id {
                    started.insert(t, e.at);
                }
            }
            EventBody::TaskStateChanged { state } => {
                match state {
                    TaskState::Completed => st.completed += 1,
                    TaskState::Failed { .. } => st.failed += 1,
                    TaskState::Cancelled => st.cancelled += 1,
                    TaskState::Interrupted => st.interrupted += 1,
                    _ => {}
                }
                if state.is_terminal()
                    && let Some(t) = e.task_id
                {
                    if let Some(at) = started.remove(&t) {
                        latency = (latency.0 + (e.at - at), latency.1 + 1);
                    }
                    for s in skills_of.remove(&t).unwrap_or_default() {
                        let entry = st.by_skill.entry(s).or_default();
                        entry.0 += 1;
                        entry.1 += (*state == TaskState::Completed) as u64;
                    }
                }
            }
            EventBody::ToolFinished { ok, .. } => {
                st.tool_calls += 1;
                st.tool_errors += (!ok) as u64;
            }
            EventBody::ApprovalRequested(_) => st.approvals_asked += 1,
            EventBody::ApprovalResolved { resolution: Resolution::Rejected { .. }, .. } => st.approvals_rejected += 1,
            EventBody::ApprovalResolved { resolution: Resolution::Expired, .. } => st.approvals_expired += 1,
            EventBody::PolicyDecision { allowed: false, .. } => st.policy_denials += 1,
            EventBody::Usage { cost_usd: Some(c), .. } => st.cost_usd += c,
            EventBody::SkillActivated { skill_id, .. } => {
                if let Some(t) = e.task_id {
                    skills_of.entry(t).or_default().push(skill_id.clone());
                }
            }
            _ => {}
        }
    }
    st.mean_latency_ms = (latency.1 > 0).then(|| latency.0 / latency.1);
    st
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let pct =
            |a: u64, b: u64| if b == 0 { "-".to_string() } else { format!("{:.0}%", 100.0 * a as f64 / b as f64) };
        let ended = self.completed + self.failed + self.cancelled;
        writeln!(
            f,
            "tasks              {} (completed {}, failed {}, cancelled {}, interrupted {})",
            self.tasks, self.completed, self.failed, self.cancelled, self.interrupted
        )?;
        writeln!(f, "success rate       {}", pct(self.completed, ended))?;
        writeln!(f, "tool calls         {} (errors {})", self.tool_calls, self.tool_errors)?;
        writeln!(
            f,
            "human approvals    {} asked, {} rejected, {} expired",
            self.approvals_asked, self.approvals_rejected, self.approvals_expired
        )?;
        writeln!(f, "policy denials     {}", self.policy_denials)?;
        writeln!(f, "cost               ${:.4}", self.cost_usd)?;
        writeln!(
            f,
            "mean latency       {}",
            self.mean_latency_ms.map(|m| format!("{:.1}s", m as f64 / 1000.0)).unwrap_or("-".into())
        )?;
        for (skill, (n, ok)) in &self.by_skill {
            writeln!(f, "skill {skill:<20} {n} tasks, success {}", pct(*ok, *n))?;
        }
        Ok(())
    }
}
