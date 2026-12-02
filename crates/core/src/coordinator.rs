//! Coordinator DAG, Decision Gate, Parallel Fan-Out, and Candidate-Only Reflection (ADR-027).
//!
//! Incorporates battle-tested patterns while strictly preserving PAO invariants:
//! - From Orca (`stablyai/orca`):
//!   * Durable `CoordinatorRun` task DAG (`Pending -> Ready -> Dispatched <-> Blocked(DecisionGate) -> Completed/Failed/Skipped`)
//!   * Blocking `DecisionGate` (`ask/reply`) so workers halt instead of guessing on ambiguity
//!   * Bounded `ParallelFanOut` (isolated worktree compete-and-pick with hard candidate & budget caps)
//! - From Hermes (`NousResearch/hermes-agent`), adapted to PAO fail-closed security:
//!   * Layered memory taxonomy (`AuthorProfile`, `SiteMemory`, `ProjectMemory`, `ExecutionTrace`, `EvaluationRecord`)
//!   * Post-run `ImprovementCandidate` extraction that **never auto-promotes**: requires BOTH
//!     immutable holdout evaluation pass AND explicit Owner/Author approval.
//!
//! Pure domain module: zero IO, zero duplication of `orchestration::AgentRegistry`.

use crate::orchestration::{AgentRegistry, OrchestrationError};
use std::collections::{BTreeMap, HashSet};
use std::fmt;

/// Coordinator-owned blocking question raised by a worker instead of guessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionGate {
    pub gate_id: String,
    pub task_id: String,
    pub requester_agent_id: String,
    pub question: String,
    pub requires_owner_approval: bool,
    pub resolved_answer: Option<String>,
}

/// Lifecycle state of a single task inside a `CoordinatorRun`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunTaskStatus {
    Pending,
    Ready,
    Dispatched,
    Blocked(DecisionGate),
    Completed { winner_ref: Option<String> },
    Failed { reason: String },
    Skipped { reason: String },
}

impl RunTaskStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed { .. } | Self::Failed { .. } | Self::Skipped { .. })
    }
}

/// Strategy for executing a single task node.
#[derive(Debug, Clone, PartialEq)]
pub enum ExecutionStrategy {
    /// Standard single worker execution.
    Single,
    /// Orca-style parallel fan-out across isolated worktrees/branches, compared before picking 1 winner.
    /// Bounded strictly to `2..=3` candidates with an explicit budget ceiling.
    ParallelFanOut { candidates: u8, max_budget_usd: f64 },
}

impl ExecutionStrategy {
    pub fn validate(&self) -> Result<(), CoordinatorError> {
        match self {
            Self::Single => Ok(()),
            Self::ParallelFanOut { candidates, max_budget_usd } => {
                if !(2..=3).contains(candidates) {
                    return Err(CoordinatorError::InvalidStrategy("fan-out candidates must be within 2..=3".into()));
                }
                if !(*max_budget_usd > 0.0 && max_budget_usd.is_finite()) {
                    return Err(CoordinatorError::InvalidStrategy(
                        "fan-out max_budget_usd must be positive and finite".into(),
                    ));
                }
                Ok(())
            }
        }
    }
}

/// Node in a durable coordinator DAG.
#[derive(Debug, Clone, PartialEq)]
pub struct RunTask {
    pub id: String,
    pub agent_id: String,
    pub depends_on: Vec<String>,
    pub isolate_worktree: bool,
    pub strategy: ExecutionStrategy,
    pub status: RunTaskStatus,
    pub gate_rounds_used: u8,
}

/// Errors returned by the pure coordinator state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordinatorError {
    InvalidTaskId(String),
    DuplicateTaskId(String),
    UnknownTask(String),
    UnknownDependency { task_id: String, dep_id: String },
    CycleDetected(String),
    UnknownAgent(String),
    InvalidStrategy(String),
    InvalidTransition { task_id: String, reason: String },
    GateLimitExceeded { task_id: String, max_rounds: u8 },
    GateMismatch { expected: String, actual: String },
    OwnerApprovalRequired(String),
    BudgetExceeded(String),
}

impl fmt::Display for CoordinatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTaskId(id) => write!(f, "invalid task id `{id}`"),
            Self::DuplicateTaskId(id) => write!(f, "duplicate task id `{id}`"),
            Self::UnknownTask(id) => write!(f, "unknown task `{id}`"),
            Self::UnknownDependency { task_id, dep_id } => {
                write!(f, "task `{task_id}` depends on unknown task `{dep_id}`")
            }
            Self::CycleDetected(msg) => write!(f, "dependency cycle detected: {msg}"),
            Self::UnknownAgent(id) => write!(f, "unknown agent `{id}` in registry"),
            Self::InvalidStrategy(msg) => write!(f, "invalid execution strategy: {msg}"),
            Self::InvalidTransition { task_id, reason } => write!(f, "invalid transition for `{task_id}`: {reason}"),
            Self::GateLimitExceeded { task_id, max_rounds } => {
                write!(f, "task `{task_id}` exceeded max decision gate rounds ({max_rounds})")
            }
            Self::GateMismatch { expected, actual } => {
                write!(f, "decision gate mismatch: expected `{expected}`, got `{actual}`")
            }
            Self::OwnerApprovalRequired(id) => write!(f, "decision gate `{id}` requires explicit owner approval"),
            Self::BudgetExceeded(msg) => write!(f, "coordinator run budget exceeded: {msg}"),
        }
    }
}

impl std::error::Error for CoordinatorError {}

/// Durable Coordinator Run managing DAG scheduling, worktree exclusivity,
/// DecisionGate `ask/reply` pausing, and root budget enforcement.
#[derive(Debug, Clone)]
pub struct CoordinatorRun {
    pub run_id: String,
    pub max_parallel: u8,
    pub max_gate_rounds: u8,
    pub root_budget_usd: f64,
    pub spent_usd: f64,
    reserved_usd: BTreeMap<String, f64>,
    tasks: BTreeMap<String, RunTask>,
}

impl CoordinatorRun {
    pub fn new(
        run_id: impl Into<String>,
        max_parallel: u8,
        max_gate_rounds: u8,
        root_budget_usd: f64,
    ) -> Result<Self, CoordinatorError> {
        if !(1..=4).contains(&max_parallel) {
            return Err(CoordinatorError::InvalidStrategy("max_parallel must be 1..=4".into()));
        }
        if !(1..=5).contains(&max_gate_rounds) {
            return Err(CoordinatorError::InvalidStrategy("max_gate_rounds must be 1..=5".into()));
        }
        if !(root_budget_usd > 0.0 && root_budget_usd.is_finite()) {
            return Err(CoordinatorError::InvalidStrategy("root_budget_usd must be positive and finite".into()));
        }
        Ok(Self {
            run_id: run_id.into(),
            max_parallel,
            max_gate_rounds,
            root_budget_usd,
            spent_usd: 0.0,
            reserved_usd: BTreeMap::new(),
            tasks: BTreeMap::new(),
        })
    }

    /// Total USD currently reserved by in-flight (Dispatched / Blocked) tasks.
    pub fn total_reserved_usd(&self) -> f64 {
        self.reserved_usd.values().sum()
    }

    /// Remaining unallocated USD headroom under `root_budget_usd`.
    pub fn available_budget_usd(&self) -> f64 {
        (self.root_budget_usd - self.spent_usd - self.total_reserved_usd()).max(0.0)
    }

    /// Registers a validated task into the run DAG.
    pub fn add_task(
        &mut self,
        registry: &AgentRegistry,
        id: impl Into<String>,
        agent_id: impl Into<String>,
        depends_on: Vec<String>,
        isolate_worktree: bool,
        strategy: ExecutionStrategy,
    ) -> Result<(), CoordinatorError> {
        let id = id.into();
        let agent_id = agent_id.into();
        if id.is_empty()
            || id.len() > 48
            || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(CoordinatorError::InvalidTaskId(id));
        }
        if self.tasks.contains_key(&id) {
            return Err(CoordinatorError::DuplicateTaskId(id));
        }
        if registry.get(&agent_id).is_none() {
            return Err(CoordinatorError::UnknownAgent(agent_id));
        }
        strategy.validate()?;
        if let ExecutionStrategy::ParallelFanOut { max_budget_usd, .. } = &strategy {
            if !isolate_worktree {
                return Err(CoordinatorError::InvalidStrategy(
                    "ParallelFanOut requires isolate_worktree=true to prevent shared workspace races".into(),
                ));
            }
            if *max_budget_usd > self.root_budget_usd {
                return Err(CoordinatorError::BudgetExceeded(format!(
                    "fan-out budget ${max_budget_usd:.2} exceeds root budget ${:.2}",
                    self.root_budget_usd
                )));
            }
        }
        for dep in &depends_on {
            if dep == &id {
                return Err(CoordinatorError::CycleDetected(format!("task `{id}` depends on itself")));
            }
            if !self.tasks.contains_key(dep) {
                return Err(CoordinatorError::UnknownDependency { task_id: id, dep_id: dep.clone() });
            }
        }
        let initial = if depends_on.is_empty() { RunTaskStatus::Ready } else { RunTaskStatus::Pending };
        self.tasks.insert(
            id.clone(),
            RunTask { id, agent_id, depends_on, isolate_worktree, strategy, status: initial, gate_rounds_used: 0 },
        );
        Ok(())
    }

    pub fn task(&self, task_id: &str) -> Option<&RunTask> {
        self.tasks.get(task_id)
    }

    /// Returns task IDs eligible to dispatch right now, respecting:
    /// - `max_parallel` concurrency cap
    /// - exclusive shared-workspace lock (only 1 non-isolated task active at a time)
    /// - upstream dependency completion
    pub fn dispatchable_tasks(&self) -> Vec<String> {
        let active: Vec<&RunTask> = self
            .tasks
            .values()
            .filter(|t| matches!(t.status, RunTaskStatus::Dispatched | RunTaskStatus::Blocked(_)))
            .collect();
        let slots = (self.max_parallel as usize).saturating_sub(active.len());
        if slots == 0 {
            return vec![];
        }
        let mut shared_busy = active.iter().any(|t| !t.isolate_worktree);
        let mut ready = Vec::new();
        for task in self.tasks.values() {
            if ready.len() >= slots {
                break;
            }
            if !matches!(task.status, RunTaskStatus::Pending | RunTaskStatus::Ready) {
                continue;
            }
            let deps_done = task
                .depends_on
                .iter()
                .all(|d| self.tasks.get(d).is_some_and(|dt| matches!(dt.status, RunTaskStatus::Completed { .. })));
            if !deps_done {
                continue;
            }
            if !task.isolate_worktree && shared_busy {
                continue;
            }
            if !task.isolate_worktree {
                shared_busy = true;
            }
            ready.push(task.id.clone());
        }
        ready
    }

    /// Transitions an eligible task into `Dispatched` after atomically reserving budget headroom.
    pub fn dispatch(&mut self, task_id: &str, estimated_usd: f64) -> Result<(), CoordinatorError> {
        if !estimated_usd.is_finite() || estimated_usd < 0.0 {
            return Err(CoordinatorError::BudgetExceeded("estimated_usd must be finite and non-negative".into()));
        }
        let committed = self.spent_usd + self.total_reserved_usd();
        if committed + estimated_usd > self.root_budget_usd {
            return Err(CoordinatorError::BudgetExceeded(format!(
                "spent ${:.2} + reserved ${:.2} + est ${:.2} exceeds root budget ${:.2}",
                self.spent_usd,
                self.total_reserved_usd(),
                estimated_usd,
                self.root_budget_usd
            )));
        }
        let allowed = self.dispatchable_tasks();
        if !allowed.iter().any(|id| id == task_id) {
            return Err(CoordinatorError::InvalidTransition {
                task_id: task_id.into(),
                reason: "task is not dispatchable (dependencies, concurrency, or shared workspace lock)".into(),
            });
        }
        let task = self.tasks.get_mut(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
        task.status = RunTaskStatus::Dispatched;
        self.reserved_usd.insert(task_id.to_string(), estimated_usd);
        Ok(())
    }

    /// Worker raises a blocking `DecisionGate` instead of guessing on ambiguity.
    pub fn block_with_gate(
        &mut self,
        task_id: &str,
        gate_id: impl Into<String>,
        question: impl Into<String>,
        requires_owner_approval: bool,
    ) -> Result<(), CoordinatorError> {
        let max_rounds = self.max_gate_rounds;
        let task = self.tasks.get_mut(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
        if task.status != RunTaskStatus::Dispatched {
            return Err(CoordinatorError::InvalidTransition {
                task_id: task_id.into(),
                reason: "only a Dispatched task can open a DecisionGate".into(),
            });
        }
        if task.gate_rounds_used >= max_rounds {
            return Err(CoordinatorError::GateLimitExceeded { task_id: task_id.into(), max_rounds });
        }
        task.gate_rounds_used += 1;
        task.status = RunTaskStatus::Blocked(DecisionGate {
            gate_id: gate_id.into(),
            task_id: task.id.clone(),
            requester_agent_id: task.agent_id.clone(),
            question: question.into(),
            requires_owner_approval,
            resolved_answer: None,
        });
        Ok(())
    }

    /// Coordinator (and Owner when required) answers the `DecisionGate`, returning the task to `Dispatched`.
    pub fn resolve_gate(
        &mut self,
        task_id: &str,
        gate_id: &str,
        answer: impl Into<String>,
        owner_approved: bool,
    ) -> Result<DecisionGate, CoordinatorError> {
        let task = self.tasks.get_mut(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
        let mut gate = match &task.status {
            RunTaskStatus::Blocked(g) => g.clone(),
            _ => {
                return Err(CoordinatorError::InvalidTransition {
                    task_id: task_id.into(),
                    reason: "task is not blocked on a DecisionGate".into(),
                });
            }
        };
        if gate.gate_id != gate_id {
            return Err(CoordinatorError::GateMismatch { expected: gate.gate_id, actual: gate_id.into() });
        }
        if gate.requires_owner_approval && !owner_approved {
            return Err(CoordinatorError::OwnerApprovalRequired(gate.gate_id));
        }
        gate.resolved_answer = Some(answer.into());
        task.status = RunTaskStatus::Dispatched;
        Ok(gate)
    }

    /// Marks a dispatched task completed, records actual spend, and promotes newly unblocked dependents to `Ready`.
    pub fn complete(
        &mut self,
        task_id: &str,
        actual_usd: f64,
        winner_ref: Option<String>,
    ) -> Result<(), CoordinatorError> {
        if !actual_usd.is_finite() || actual_usd < 0.0 {
            return Err(CoordinatorError::BudgetExceeded("actual_usd must be finite and non-negative".into()));
        }
        {
            let task = self.tasks.get_mut(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
            if task.status != RunTaskStatus::Dispatched {
                return Err(CoordinatorError::InvalidTransition {
                    task_id: task_id.into(),
                    reason: "only a Dispatched task can complete".into(),
                });
            }
            task.status = RunTaskStatus::Completed { winner_ref };
        }
        self.reserved_usd.remove(task_id);
        self.spent_usd += actual_usd;
        self.refresh_ready_states();
        Ok(())
    }

    /// Fails a task with unknown usage (conservatively charges its reserved budget per POL-BUDGET-01)
    /// and transitively skips every downstream dependent.
    pub fn fail_and_skip_dependents(
        &mut self,
        task_id: &str,
        reason: impl Into<String>,
    ) -> Result<Vec<String>, CoordinatorError> {
        self.fail_and_skip_dependents_with_cost(task_id, reason, None)
    }

    /// Fails a task and settles budget: if `actual_usd` is `Some(c)`, releases the reservation
    /// and charges `c`; if `None` (unknown/crashed), conservatively retains the reserved amount
    /// as spent so unmeasured failures can never free budget headroom.
    pub fn fail_and_skip_dependents_with_cost(
        &mut self,
        task_id: &str,
        reason: impl Into<String>,
        actual_usd: Option<f64>,
    ) -> Result<Vec<String>, CoordinatorError> {
        if let Some(c) = actual_usd
            && (!c.is_finite() || c < 0.0)
        {
            return Err(CoordinatorError::BudgetExceeded("actual_usd must be finite and non-negative".into()));
        }
        let reason = reason.into();
        {
            let task = self.tasks.get_mut(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
            if task.status.is_terminal() {
                return Err(CoordinatorError::InvalidTransition {
                    task_id: task_id.into(),
                    reason: "task is already terminal".into(),
                });
            }
            task.status = RunTaskStatus::Failed { reason: reason.clone() };
        }
        let reserved = self.reserved_usd.remove(task_id).unwrap_or(0.0);
        self.spent_usd += actual_usd.unwrap_or(reserved);
        let mut skipped = Vec::new();
        let mut frontier = vec![task_id.to_string()];
        let mut seen: HashSet<String> = HashSet::from([task_id.to_string()]);
        while let Some(failed_id) = frontier.pop() {
            let dependents: Vec<String> = self
                .tasks
                .values()
                .filter(|t| !t.status.is_terminal() && t.depends_on.iter().any(|d| d == &failed_id))
                .map(|t| t.id.clone())
                .collect();
            for dep_id in dependents {
                if seen.insert(dep_id.clone()) {
                    if let Some(t) = self.tasks.get_mut(&dep_id) {
                        t.status =
                            RunTaskStatus::Skipped { reason: format!("upstream task `{failed_id}` did not complete") };
                    }
                    skipped.push(dep_id.clone());
                    frontier.push(dep_id);
                }
            }
        }
        Ok(skipped)
    }

    pub fn is_finished(&self) -> bool {
        !self.tasks.is_empty() && self.tasks.values().all(|t| t.status.is_terminal())
    }

    fn refresh_ready_states(&mut self) {
        let completed: HashSet<String> = self
            .tasks
            .values()
            .filter(|t| matches!(t.status, RunTaskStatus::Completed { .. }))
            .map(|t| t.id.clone())
            .collect();
        for task in self.tasks.values_mut() {
            if task.status == RunTaskStatus::Pending && task.depends_on.iter().all(|d| completed.contains(d)) {
                task.status = RunTaskStatus::Ready;
            }
        }
    }
}

// ============================================================================
// Hermes-inspired Layered Memory & PAO-Safe Candidate-Only Reflection Gate
// ============================================================================

/// Layered memory taxonomy combining Hermes (`USER`/`MEMORY` + FTS5) with PAO v2.1 & Author isolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryLayer {
    /// Per-author preferences & `AuthorRubric` (isolated by `author_id`, never shared across users).
    AuthorProfile,
    /// Origin/UI-version bound selectors and observations (e.g. Naver/Tistory editor quirks).
    SiteMemory,
    /// Workspace/project operational facts (`MEMORY.md` equivalent).
    ProjectMemory,
    /// Reproducible execution traces.
    ExecutionTrace,
    /// Versioned skill/recipe evaluation outcomes and cost metrics.
    EvaluationRecord,
}

/// Artifact class targeted by a post-run reflection proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImprovementTarget {
    SkillPrompt,
    ChannelRecipe,
    AuthorRubric,
    MemoryEntry,
}

/// Promotion lifecycle for an extracted improvement candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateStatus {
    Proposed,
    HoldoutEvaluated { passed: bool, summary: String },
    ApprovedForPromotion,
    Rejected { reason: String },
    RolledBack { reason: String },
}

/// Candidate-only reflection output extracted after a meaningful run (0 idle LLM calls).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImprovementCandidate {
    pub id: String,
    /// Mandatory isolation scope for `AuthorProfile` / `AuthorRubric` candidates.
    pub author_id: Option<String>,
    pub target: ImprovementTarget,
    pub memory_layer: MemoryLayer,
    pub source_task_id: String,
    pub proposal: String,
    pub status: CandidateStatus,
}

/// Enforces PAO's anti-poisoning invariant: a reflection candidate can **never**
/// auto-promote itself (unlike unconstrained self-curating loops). Promotion requires:
/// 1. Candidate is not already terminal (`ApprovedForPromotion` / `Rejected` / `RolledBack`).
/// 2. Target and memory layer are coherent (`AuthorRubric` <-> `AuthorProfile`).
/// 3. Non-empty `author_id` whenever targeting `AuthorProfile` or `AuthorRubric`.
/// 4. Passing an immutable holdout evaluation (`holdout_passed == true`).
/// 5. Explicit Owner/Author approval (`owner_approved == true`).
pub fn promote_candidate(
    candidate: &mut ImprovementCandidate,
    holdout_passed: bool,
    holdout_summary: impl Into<String>,
    owner_approved: bool,
) -> Result<&CandidateStatus, OrchestrationError> {
    if matches!(
        candidate.status,
        CandidateStatus::ApprovedForPromotion | CandidateStatus::Rejected { .. } | CandidateStatus::RolledBack { .. }
    ) {
        return Err(OrchestrationError::CapabilityViolation(format!(
            "candidate `{}` is already in terminal status and cannot be re-promoted",
            candidate.id
        )));
    }
    if candidate.target == ImprovementTarget::AuthorRubric && candidate.memory_layer != MemoryLayer::AuthorProfile {
        return Err(OrchestrationError::CapabilityViolation(
            "AuthorRubric candidate must target MemoryLayer::AuthorProfile".into(),
        ));
    }
    if candidate.target == ImprovementTarget::ChannelRecipe
        && !matches!(candidate.memory_layer, MemoryLayer::SiteMemory | MemoryLayer::ExecutionTrace)
    {
        return Err(OrchestrationError::CapabilityViolation(
            "ChannelRecipe candidate must target SiteMemory or ExecutionTrace".into(),
        ));
    }
    if (candidate.memory_layer == MemoryLayer::AuthorProfile || candidate.target == ImprovementTarget::AuthorRubric)
        && candidate.author_id.as_deref().is_none_or(|a| a.trim().is_empty())
    {
        return Err(OrchestrationError::CapabilityViolation(
            "AuthorProfile/AuthorRubric candidate requires an explicit author_id for tenant isolation".into(),
        ));
    }
    if !holdout_passed {
        candidate.status = CandidateStatus::Rejected {
            reason: format!("failed immutable holdout evaluation: {}", holdout_summary.into()),
        };
        return Err(OrchestrationError::CapabilityViolation(
            "cannot promote candidate that failed immutable holdout evaluation".into(),
        ));
    }
    if !owner_approved {
        candidate.status = CandidateStatus::HoldoutEvaluated { passed: true, summary: holdout_summary.into() };
        return Err(OrchestrationError::CapabilityViolation(
            "self-curating auto-promotion is forbidden; explicit owner/author approval is required".into(),
        ));
    }
    candidate.status = CandidateStatus::ApprovedForPromotion;
    Ok(&candidate.status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinator_enforces_dag_shared_lock_and_decision_gate_lifecycle() {
        let reg = AgentRegistry::with_defaults();
        let mut run = CoordinatorRun::new("run-p0", 2, 2, 5.0).unwrap();

        run.add_task(&reg, "plan", "pm", vec![], false, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "impl-a", "developer", vec!["plan".into()], false, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "impl-b", "developer", vec!["plan".into()], false, ExecutionStrategy::Single).unwrap();
        run.add_task(
            &reg,
            "compete",
            "developer",
            vec!["plan".into()],
            true,
            ExecutionStrategy::ParallelFanOut { candidates: 2, max_budget_usd: 2.0 },
        )
        .unwrap();

        // Only `plan` is dispatchable initially.
        assert_eq!(run.dispatchable_tasks(), vec!["plan"]);
        run.dispatch("plan", 0.5).unwrap();

        // Worker opens a DecisionGate instead of guessing.
        run.block_with_gate("plan", "g-1", "Should Android use UniFFI or JSON-RPC?", true).unwrap();
        assert!(matches!(run.task("plan").unwrap().status, RunTaskStatus::Blocked(_)));

        // Gate requiring owner approval cannot be resolved without owner_approved=true.
        assert_eq!(
            run.resolve_gate("plan", "g-1", "Use UniFFI", false),
            Err(CoordinatorError::OwnerApprovalRequired("g-1".into()))
        );
        let resolved = run.resolve_gate("plan", "g-1", "Use UniFFI", true).unwrap();
        assert_eq!(resolved.resolved_answer.as_deref(), Some("Use UniFFI"));

        run.complete("plan", 0.4, None).unwrap();

        // After `plan` completes: `compete` (isolated) + only ONE shared task (`impl-a`) can run concurrently.
        assert_eq!(run.dispatchable_tasks(), vec!["compete", "impl-a"]);

        // Fan-out requires isolate_worktree=true and candidates within 2..=3.
        assert!(matches!(
            run.add_task(
                &reg,
                "bad-fanout",
                "developer",
                vec![],
                false,
                ExecutionStrategy::ParallelFanOut { candidates: 2, max_budget_usd: 1.0 },
            ),
            Err(CoordinatorError::InvalidStrategy(_))
        ));
        assert!(matches!(
            run.add_task(
                &reg,
                "too-many",
                "developer",
                vec![],
                true,
                ExecutionStrategy::ParallelFanOut { candidates: 5, max_budget_usd: 1.0 },
            ),
            Err(CoordinatorError::InvalidStrategy(_))
        ));
    }

    #[test]
    fn coordinator_skips_dependents_on_failure_and_blocks_over_budget() {
        let reg = AgentRegistry::with_defaults();
        let mut run = CoordinatorRun::new("run-fail", 2, 1, 1.0).unwrap();
        run.add_task(&reg, "step-1", "qa", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "step-2", "developer", vec!["step-1".into()], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "step-3", "verifier", vec!["step-2".into()], true, ExecutionStrategy::Single).unwrap();

        // Over-budget dispatch rejected immediately.
        assert!(matches!(run.dispatch("step-1", 1.5), Err(CoordinatorError::BudgetExceeded(_))));

        run.dispatch("step-1", 0.5).unwrap();
        let skipped = run.fail_and_skip_dependents("step-1", "failing test setup broken").unwrap();
        assert_eq!(skipped, vec!["step-2", "step-3"]);
        assert!(run.is_finished());
    }

    #[test]
    fn candidate_only_reflection_forbids_auto_promotion_and_enforces_author_isolation() {
        let mut unscoped = ImprovementCandidate {
            id: "cand-1".into(),
            author_id: None,
            target: ImprovementTarget::AuthorRubric,
            memory_layer: MemoryLayer::AuthorProfile,
            source_task_id: "t-1".into(),
            proposal: "Prefer shorter openings".into(),
            status: CandidateStatus::Proposed,
        };
        assert!(matches!(
            promote_candidate(&mut unscoped, true, "ok", true),
            Err(OrchestrationError::CapabilityViolation(_))
        ));

        let mut scoped = ImprovementCandidate { author_id: Some("friend-a".into()), ..unscoped };
        // Failed holdout blocks promotion and moves candidate to terminal Rejected.
        let mut rejected_cand = scoped.clone();
        assert!(matches!(
            promote_candidate(&mut rejected_cand, false, "factuality regressed", true),
            Err(OrchestrationError::CapabilityViolation(_))
        ));
        assert!(matches!(rejected_cand.status, CandidateStatus::Rejected { .. }));
        // Rejected candidate cannot be re-promoted.
        assert!(matches!(
            promote_candidate(&mut rejected_cand, true, "retry", true),
            Err(OrchestrationError::CapabilityViolation(_))
        ));

        // Mismatched target <-> layer is blocked.
        let mut bad_layer = ImprovementCandidate { memory_layer: MemoryLayer::ProjectMemory, ..scoped.clone() };
        assert!(matches!(
            promote_candidate(&mut bad_layer, true, "ok", true),
            Err(OrchestrationError::CapabilityViolation(_))
        ));

        // Passed holdout WITHOUT owner approval pauses at HoldoutEvaluated (no auto-overwrite!).
        assert!(matches!(
            promote_candidate(&mut scoped, true, "pass^3 on holdout", false),
            Err(OrchestrationError::CapabilityViolation(_))
        ));
        assert!(matches!(scoped.status, CandidateStatus::HoldoutEvaluated { passed: true, .. }));

        // Only BOTH holdout pass AND owner approval promotes (once).
        let status = promote_candidate(&mut scoped, true, "pass^3 on holdout", true).unwrap();
        assert_eq!(*status, CandidateStatus::ApprovedForPromotion);
        assert!(matches!(
            promote_candidate(&mut scoped, true, "re-promote", true),
            Err(OrchestrationError::CapabilityViolation(_))
        ));
    }

    #[test]
    fn coordinator_parallel_budget_reservation_and_conservative_failure_settlement() {
        let reg = AgentRegistry::with_defaults();
        let mut run = CoordinatorRun::new("run-res", 3, 1, 1.0).unwrap();
        run.add_task(&reg, "a", "developer", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "b", "developer", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "c", "developer", vec![], true, ExecutionStrategy::Single).unwrap();

        run.dispatch("a", 0.6).unwrap();
        assert!((run.total_reserved_usd() - 0.6).abs() < 1e-9);
        assert!((run.available_budget_usd() - 0.4).abs() < 1e-9);

        // Concurrent dispatch exceeding remaining unreserved headroom is rejected.
        assert!(matches!(run.dispatch("b", 0.5), Err(CoordinatorError::BudgetExceeded(_))));
        run.dispatch("b", 0.4).unwrap();
        assert!((run.available_budget_usd()).abs() < 1e-9);

        // Task `a` fails with unknown cost -> conservatively retains its $0.60 reservation as spent.
        run.fail_and_skip_dependents("a", "crashed").unwrap();
        assert!((run.spent_usd - 0.6).abs() < 1e-9);
        assert!((run.total_reserved_usd() - 0.4).abs() < 1e-9);

        // Task `b` completes costing only $0.10 -> releases $0.30 headroom for `c`.
        run.complete("b", 0.1, None).unwrap();
        assert!((run.spent_usd - 0.7).abs() < 1e-9);
        assert!((run.available_budget_usd() - 0.3).abs() < 1e-9);
        run.dispatch("c", 0.3).unwrap();
    }
}
