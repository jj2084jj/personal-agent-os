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
use pao_protocol::{ApprovalId, TaskId};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fmt;

/// Classification of why a worker opened a blocking `DecisionGate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecisionGateReason {
    #[default]
    Ambiguity,
    SkillUnavailable,
    FallbackDowngrade,
    AbandonOrSkip,
}

impl DecisionGateReason {
    /// Non-ambiguity reasons mechanically enforce explicit owner approval.
    pub fn requires_owner_approval(self) -> bool {
        !matches!(self, Self::Ambiguity)
    }
}

/// Coordinator-owned blocking question raised by a worker instead of guessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionGate {
    pub gate_id: String,
    pub task_id: String,
    pub requester_agent_id: String,
    pub reason: DecisionGateReason,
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
    pub approved_abandon_or_skip: bool,
    pub approved_fallback_downgrade: bool,
    pub approved_skill_bypass: bool,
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
            RunTask {
                id,
                agent_id,
                depends_on,
                isolate_worktree,
                strategy,
                status: initial,
                gate_rounds_used: 0,
                approved_abandon_or_skip: false,
                approved_fallback_downgrade: false,
                approved_skill_bypass: false,
            },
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
        self.block_with_reason(task_id, gate_id, DecisionGateReason::Ambiguity, question, requires_owner_approval)
    }

    /// Worker raises a typed blocking `DecisionGate`. Non-ambiguity reasons
    /// (`SkillUnavailable`, `FallbackDowngrade`, `AbandonOrSkip`) mechanically enforce
    /// `requires_owner_approval = true` even when the caller passes `false`.
    pub fn block_with_reason(
        &mut self,
        task_id: &str,
        gate_id: impl Into<String>,
        reason: DecisionGateReason,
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
        let enforced_owner = requires_owner_approval || reason.requires_owner_approval();
        task.gate_rounds_used += 1;
        task.status = RunTaskStatus::Blocked(DecisionGate {
            gate_id: gate_id.into(),
            task_id: task.id.clone(),
            requester_agent_id: task.agent_id.clone(),
            reason,
            question: question.into(),
            requires_owner_approval: enforced_owner,
            resolved_answer: None,
        });
        Ok(())
    }

    /// Coordinator (and Owner when required) answers the `DecisionGate`, returning the task to `Dispatched`.
    /// When `owner_approved` is `true`, this approves the requested gate action. Use
    /// [`Self::resolve_gate_with_decision`] when the owner declines an abandon/downgrade/bypass and instructs retry.
    pub fn resolve_gate(
        &mut self,
        task_id: &str,
        gate_id: &str,
        answer: impl Into<String>,
        owner_approved: bool,
    ) -> Result<DecisionGate, CoordinatorError> {
        self.resolve_gate_with_decision(task_id, gate_id, answer, owner_approved, owner_approved)
    }

    /// Resolves a `DecisionGate` separating owner authority (`owner_responded`) from whether the
    /// owner actually approved the requested abandon/downgrade/bypass (`allow_requested_action`).
    /// If the owner responds with `allow_requested_action = false` (e.g., "do not abandon; retry"),
    /// the task returns to `Dispatched` without unlocking abandon/downgrade/bypass transitions.
    pub fn resolve_gate_with_decision(
        &mut self,
        task_id: &str,
        gate_id: &str,
        answer: impl Into<String>,
        owner_responded: bool,
        allow_requested_action: bool,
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
        if gate.requires_owner_approval && !owner_responded {
            return Err(CoordinatorError::OwnerApprovalRequired(gate.gate_id));
        }
        if owner_responded && allow_requested_action {
            match gate.reason {
                DecisionGateReason::AbandonOrSkip => task.approved_abandon_or_skip = true,
                DecisionGateReason::FallbackDowngrade => task.approved_fallback_downgrade = true,
                DecisionGateReason::SkillUnavailable => task.approved_skill_bypass = true,
                DecisionGateReason::Ambiguity => {}
            }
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
            task.status = RunTaskStatus::Failed { reason };
        }
        let reserved = self.reserved_usd.remove(task_id).unwrap_or(0.0);
        self.spent_usd += actual_usd.unwrap_or(reserved);
        Ok(self.skip_dependents_transitively(task_id))
    }

    /// Fails/abandons a task only when an `AbandonOrSkip` `DecisionGate` has been
    /// explicitly approved by the owner.
    pub fn fail_with_owner_gate(
        &mut self,
        task_id: &str,
        reason: impl Into<String>,
        actual_usd: Option<f64>,
    ) -> Result<Vec<String>, CoordinatorError> {
        let task = self.tasks.get(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
        if !task.approved_abandon_or_skip {
            return Err(CoordinatorError::OwnerApprovalRequired(format!(
                "abandon/fail task `{task_id}` requires resolved AbandonOrSkip owner gate"
            )));
        }
        self.fail_and_skip_dependents_with_cost(task_id, reason, actual_usd)
    }

    /// Skips a task only when an `AbandonOrSkip` `DecisionGate` has been explicitly
    /// approved by the owner, conservatively settling any reserved budget (`POL-BUDGET-01`)
    /// and transitively skipping downstream dependents.
    pub fn skip_with_owner_gate(
        &mut self,
        task_id: &str,
        reason: impl Into<String>,
    ) -> Result<Vec<String>, CoordinatorError> {
        let reason = reason.into();
        {
            let task = self.tasks.get_mut(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
            if !task.approved_abandon_or_skip {
                return Err(CoordinatorError::OwnerApprovalRequired(format!(
                    "skip task `{task_id}` requires resolved AbandonOrSkip owner gate"
                )));
            }
            if task.status != RunTaskStatus::Dispatched {
                return Err(CoordinatorError::InvalidTransition {
                    task_id: task_id.into(),
                    reason: "only a Dispatched task can be skipped with owner gate".into(),
                });
            }
            task.status = RunTaskStatus::Skipped { reason };
        }
        let reserved = self.reserved_usd.remove(task_id).unwrap_or(0.0);
        self.spent_usd += reserved;
        Ok(self.skip_dependents_transitively(task_id))
    }

    /// Verifies that an owner-approved `FallbackDowngrade` `DecisionGate` has been resolved.
    pub fn confirm_fallback_downgrade(&self, task_id: &str) -> Result<(), CoordinatorError> {
        let task = self.tasks.get(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
        if !task.approved_fallback_downgrade {
            return Err(CoordinatorError::OwnerApprovalRequired(format!(
                "fallback/downgrade for task `{task_id}` requires resolved fallback owner gate"
            )));
        }
        Ok(())
    }

    /// Verifies that an owner-approved `SkillUnavailable` `DecisionGate` has been resolved.
    pub fn confirm_skill_bypass(&self, task_id: &str) -> Result<(), CoordinatorError> {
        let task = self.tasks.get(task_id).ok_or_else(|| CoordinatorError::UnknownTask(task_id.into()))?;
        if !task.approved_skill_bypass {
            return Err(CoordinatorError::OwnerApprovalRequired(format!(
                "skill bypass for task `{task_id}` requires resolved SkillUnavailable owner gate"
            )));
        }
        Ok(())
    }

    fn skip_dependents_transitively(&mut self, root_task_id: &str) -> Vec<String> {
        let mut skipped = Vec::new();
        let mut frontier = vec![root_task_id.to_string()];
        let mut seen: HashSet<String> = HashSet::from([root_task_id.to_string()]);
        while let Some(upstream_id) = frontier.pop() {
            let dependents: Vec<String> = self
                .tasks
                .values()
                .filter(|t| !t.status.is_terminal() && t.depends_on.iter().any(|d| d == &upstream_id))
                .map(|t| t.id.clone())
                .collect();
            for dep_id in dependents {
                if seen.insert(dep_id.clone()) {
                    if let Some(t) = self.tasks.get_mut(&dep_id) {
                        t.status = RunTaskStatus::Skipped {
                            reason: format!("upstream task `{upstream_id}` did not complete"),
                        };
                    }
                    skipped.push(dep_id.clone());
                    frontier.push(dep_id);
                }
            }
        }
        skipped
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

// ============================================================================
// Loop Fingerprint Governance (`POL-BUDGET-03`, `T13`)
// ============================================================================

/// Canonical step fingerprint tracking `(task_id, normalized_action, target, state_fingerprint)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LoopFingerprint {
    pub task_id: String,
    pub normalized_action: String,
    pub target: String,
    pub state_fingerprint: String,
}

impl LoopFingerprint {
    pub fn new(
        task_id: impl Into<String>,
        normalized_action: impl Into<String>,
        target: impl Into<String>,
        state_fingerprint: impl Into<String>,
    ) -> Self {
        Self {
            task_id: task_id.into().trim().to_string(),
            normalized_action: normalized_action.into().trim().to_ascii_lowercase(),
            target: target.into().trim().to_string(),
            state_fingerprint: state_fingerprint.into().trim().to_string(),
        }
    }
}

/// Decision emitted after observing a worker step in `LoopGuard`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopVerdict {
    Continue,
    Halt { reason: String },
}

/// Pure domain loop detector halting runaway retries (`max_identical_failures`)
/// and consecutive stagnant turns (`max_no_progress_steps`) (`POL-BUDGET-03`, `T13`).
#[derive(Debug, Clone)]
pub struct LoopGuard {
    pub max_identical_failures: u32,
    pub max_no_progress_steps: u32,
    identical_failures: BTreeMap<LoopFingerprint, u32>,
    consecutive_no_progress: BTreeMap<String, u32>,
}

impl Default for LoopGuard {
    fn default() -> Self {
        Self::new(2, 3)
    }
}

impl LoopGuard {
    pub fn new(max_identical_failures: u32, max_no_progress_steps: u32) -> Self {
        Self {
            max_identical_failures: max_identical_failures.max(1),
            max_no_progress_steps: max_no_progress_steps.max(1),
            identical_failures: BTreeMap::new(),
            consecutive_no_progress: BTreeMap::new(),
        }
    }

    /// Records a single execution step and immediately returns `LoopVerdict::Halt` once
    /// identical failure or consecutive no-progress thresholds are reached.
    pub fn record_step(&mut self, fingerprint: LoopFingerprint, succeeded: bool, made_progress: bool) -> LoopVerdict {
        let task_id = fingerprint.task_id.clone();
        if !succeeded {
            let failures = {
                let entry = self.identical_failures.entry(fingerprint.clone()).or_insert(0);
                *entry += 1;
                *entry
            };
            if failures >= self.max_identical_failures {
                return LoopVerdict::Halt {
                    reason: format!(
                        "task `{}` repeated identical failure {} times on action `{}` target `{}`",
                        task_id, failures, fingerprint.normalized_action, fingerprint.target
                    ),
                };
            }
        } else {
            self.identical_failures.remove(&fingerprint);
        }

        if made_progress {
            self.consecutive_no_progress.insert(task_id, 0);
            LoopVerdict::Continue
        } else {
            let steps = {
                let entry = self.consecutive_no_progress.entry(task_id.clone()).or_insert(0);
                *entry += 1;
                *entry
            };
            if steps >= self.max_no_progress_steps {
                LoopVerdict::Halt {
                    reason: format!(
                        "task `{task_id}` made no progress for {steps} consecutive steps (max {})",
                        self.max_no_progress_steps
                    ),
                }
            } else {
                LoopVerdict::Continue
            }
        }
    }

    pub fn identical_failure_count(&self, fingerprint: &LoopFingerprint) -> u32 {
        self.identical_failures.get(fingerprint).copied().unwrap_or(0)
    }

    pub fn consecutive_no_progress_count(&self, task_id: &str) -> u32 {
        self.consecutive_no_progress.get(task_id).copied().unwrap_or(0)
    }

    pub fn clear_task(&mut self, task_id: &str) {
        self.identical_failures.retain(|fp, _| fp.task_id != task_id);
        self.consecutive_no_progress.remove(task_id);
    }
}

// ============================================================================
// Blog Vertical Domain Contracts (`POL-AUTH-03`, `POL-EVAL-01`, `POL-PUB-02`)
// ============================================================================

/// Validation errors for blog pipeline domain contracts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlogContractError {
    MissingField(&'static str),
    InvalidRevisionRounds(u8),
    IntegrityMismatch(String),
    ScopeMismatch(String),
    InvalidVisibility(String),
    ExpiredApproval { now_ms: i64, expires_at_ms: i64 },
}

impl fmt::Display for BlogContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingField(field) => write!(f, "required blog contract field `{field}` is empty"),
            Self::InvalidRevisionRounds(r) => write!(f, "max_revision_rounds ({r}) must be within 1..=5"),
            Self::IntegrityMismatch(msg) => write!(f, "draft integrity mismatch: {msg}"),
            Self::ScopeMismatch(msg) => write!(f, "blog scope mismatch: {msg}"),
            Self::InvalidVisibility(v) => {
                write!(f, "invalid visibility `{v}` (expected private, protected, or public)")
            }
            Self::ExpiredApproval { now_ms, expires_at_ms } => {
                write!(f, "publish approval expired at {expires_at_ms} (now {now_ms})")
            }
        }
    }
}

impl std::error::Error for BlogContractError {}

/// Immutable orchestration brief locking `author_id`, `author_rubric_version`,
/// `authorized_sources`, and target channel metadata (`POL-AUTH-03`, `POL-DATA-01`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub brief_id: String,
    pub author_id: String,
    pub author_rubric_version: String,
    pub channel: String,
    pub account_alias: String,
    pub authorized_sources: Vec<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub max_revision_rounds: u8,
}

impl Brief {
    pub fn validate(&self) -> Result<(), BlogContractError> {
        for (name, val) in [
            ("brief_id", self.brief_id.as_str()),
            ("author_id", self.author_id.as_str()),
            ("author_rubric_version", self.author_rubric_version.as_str()),
            ("channel", self.channel.as_str()),
            ("account_alias", self.account_alias.as_str()),
        ] {
            if val.trim().is_empty() {
                return Err(BlogContractError::MissingField(name));
            }
        }
        if self.authorized_sources.is_empty() || self.authorized_sources.iter().any(|s| s.trim().is_empty()) {
            return Err(BlogContractError::MissingField("authorized_sources"));
        }
        if !(1..=5).contains(&self.max_revision_rounds) {
            return Err(BlogContractError::InvalidRevisionRounds(self.max_revision_rounds));
        }
        Ok(())
    }
}

/// Image/component caption slot bound to primary-source claims (`POL-AUTH-03`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaCaption {
    pub slot: String,
    pub caption: String,
    pub claim_ids: Vec<String>,
}

/// 1:1 link from an atomic factual claim in a draft to an authorized primary source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimCitation {
    pub claim_id: String,
    pub claim_text: String,
    pub source_ref: String,
    pub source_quote: String,
}

/// Complete, untruncated blog draft artifact handed across roles by `(revision_id, content_sha256)`
/// instead of `CONTEXT_LIMIT = 4000` chat truncation (`POL-AUTH-03`, `T25`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRevision {
    pub revision_id: String,
    pub parent_revision_id: Option<String>,
    pub brief_id: String,
    pub author_id: String,
    pub author_rubric_version: String,
    pub title: String,
    /// Full markdown manuscript preserved without truncation (supports arbitrarily >4,000 chars).
    pub body_markdown: String,
    pub media_captions: Vec<MediaCaption>,
    pub claim_citations: Vec<ClaimCitation>,
    pub unverified_gaps: Vec<String>,
    pub tags: Vec<String>,
    pub content_sha256: String,
}

impl DraftRevision {
    /// Computes canonical key-sorted SHA-256 over `brief_id`, `author_id`,
    /// `author_rubric_version`, `title`, `body_markdown`, `media_captions`, and `tags`.
    pub fn compute_content_sha256(&self) -> String {
        let captions: Vec<Value> = self
            .media_captions
            .iter()
            .map(|c| json!({ "caption": c.caption, "claim_ids": c.claim_ids, "slot": c.slot }))
            .collect();
        let canonical = json!({
            "author_id": self.author_id,
            "author_rubric_version": self.author_rubric_version,
            "body_markdown": self.body_markdown,
            "brief_id": self.brief_id,
            "media_captions": captions,
            "tags": self.tags,
            "title": self.title,
        });
        hex::encode(Sha256::digest(canonical.to_string()))
    }

    /// Host-side canonical sealing: overwrites `content_sha256` with the computed digest (`POL-AUTH-03`).
    pub fn seal_content_sha256(&mut self) -> &str {
        self.content_sha256 = self.compute_content_sha256();
        &self.content_sha256
    }

    /// Verifies required fields are non-empty and `content_sha256` matches the canonical content seal.
    pub fn verify_integrity(&self) -> bool {
        if self.revision_id.trim().is_empty()
            || self.brief_id.trim().is_empty()
            || self.author_id.trim().is_empty()
            || self.author_rubric_version.trim().is_empty()
            || self.title.trim().is_empty()
            || self.body_markdown.trim().is_empty()
            || self.content_sha256.trim().is_empty()
        {
            return false;
        }
        self.content_sha256 == self.compute_content_sha256()
    }

    /// Verifies both content integrity and immutable scope alignment with `Brief`.
    pub fn verify_against_brief(&self, brief: &Brief) -> Result<(), BlogContractError> {
        brief.validate()?;
        if !self.verify_integrity() {
            return Err(BlogContractError::IntegrityMismatch(self.revision_id.clone()));
        }
        if self.brief_id != brief.brief_id
            || self.author_id != brief.author_id
            || self.author_rubric_version != brief.author_rubric_version
        {
            return Err(BlogContractError::ScopeMismatch(format!(
                "revision `{}` scope ({}, {}, {}) does not match brief ({}, {}, {})",
                self.revision_id,
                self.brief_id,
                self.author_id,
                self.author_rubric_version,
                brief.brief_id,
                brief.author_id,
                brief.author_rubric_version
            )));
        }
        Ok(())
    }
}

/// Primary-source factuality verdict for a single atomic claim (`POL-EVAL-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactClaimVerdict {
    Supported,
    PartiallySupported,
    Contradicted,
    Unverifiable,
}

/// Evaluated atomic claim in `EvalReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactClaim {
    pub claim_id: String,
    pub location: String,
    pub claim_text: String,
    pub verdict: FactClaimVerdict,
    pub source_ref: Option<String>,
    pub evidence: String,
    pub fix_guidance: Option<String>,
}

/// Axis A gate result (`POL-EVAL-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactualityGate {
    Pass,
    Fail,
}

/// Combined non-compensatory evaluation outcome (`POL-EVAL-01`, `T26`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverallVerdict {
    Pass,
    Revise,
    Fail,
}

/// Read-only two-axis evaluation report strictly separating primary-source factuality
/// from `AuthorRubric` style (`POL-EVAL-01`, `T26`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalReport {
    pub eval_id: String,
    pub revision_id: String,
    pub revision_sha256: String,
    pub author_id: String,
    pub author_rubric_version: String,
    pub claims: Vec<FactClaim>,
    pub factuality_gate: FactualityGate,
    pub style_passed: bool,
    pub style_score: Option<u8>,
    pub style_feedback: Vec<String>,
    pub overall_verdict: OverallVerdict,
    pub blocking_issues: Vec<String>,
}

impl EvalReport {
    /// Evaluates a `DraftRevision` while strictly enforcing PAO's Non-Compensation invariant:
    /// - If `revision.verify_integrity() == false`, `claims.is_empty()`, or ANY claim is
    ///   `PartiallySupported | Contradicted | Unverifiable`, `factuality_gate` is `Fail`
    ///   and `overall_verdict` is `Fail` regardless of `style_passed` / `style_score`.
    /// - Only when `factuality_gate == Pass` does `style_passed == false` yield `Revise`
    ///   and `style_passed == true` yield `Pass`.
    pub fn evaluate(
        eval_id: impl Into<String>,
        revision: &DraftRevision,
        claims: Vec<FactClaim>,
        style_passed: bool,
        style_score: Option<u8>,
        style_feedback: Vec<String>,
    ) -> Self {
        let mut blocking_issues = Vec::new();
        let integrity_ok = revision.verify_integrity();
        if !integrity_ok {
            blocking_issues.push(format!("revision `{}` failed SHA-256 integrity verification", revision.revision_id));
        }
        if claims.is_empty() {
            blocking_issues.push("factuality evaluation requires at least one verified claim".into());
        }
        for claim in &claims {
            if claim.verdict != FactClaimVerdict::Supported {
                blocking_issues
                    .push(format!("claim `{}` ({}) verdict is {:?}", claim.claim_id, claim.location, claim.verdict));
            }
        }

        let factuality_gate = if blocking_issues.is_empty() { FactualityGate::Pass } else { FactualityGate::Fail };

        let overall_verdict = match (factuality_gate, style_passed) {
            (FactualityGate::Fail, _) => OverallVerdict::Fail,
            (FactualityGate::Pass, false) => OverallVerdict::Revise,
            (FactualityGate::Pass, true) => OverallVerdict::Pass,
        };

        Self {
            eval_id: eval_id.into(),
            revision_id: revision.revision_id.clone(),
            revision_sha256: revision.content_sha256.clone(),
            author_id: revision.author_id.clone(),
            author_rubric_version: revision.author_rubric_version.clone(),
            claims,
            factuality_gate,
            style_passed,
            style_score,
            style_feedback,
            overall_verdict,
            blocking_issues,
        }
    }

    /// True iff this report authorizes handing `revision` to `channel-editor` (`POL-AUTH-03`, `POL-EVAL-01`).
    /// Editing even a single character in `revision` invalidates `revision_sha256` and blocks reuse.
    pub fn allows_channel_handoff(&self, revision: &DraftRevision) -> bool {
        revision.verify_integrity()
            && self.revision_id == revision.revision_id
            && self.revision_sha256 == revision.content_sha256
            && self.author_id == revision.author_id
            && self.author_rubric_version == revision.author_rubric_version
            && self.factuality_gate == FactualityGate::Pass
            && self.overall_verdict == OverallVerdict::Pass
    }
}

/// Canonical 8+1 field payload bound into a one-time `mcp__pao__blog_publish` approval hash (`POL-PUB-02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishApprovalPayload {
    pub revision_id: String,
    pub content_sha256: String,
    pub channel: String,
    pub account_alias: String,
    pub visibility: String,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub recipe_version: String,
    pub expires_at_ms: i64,
}

impl PublishApprovalPayload {
    /// Serializes all 8+1 binding fields into deterministic key-sorted JSON suitable directly
    /// as the `input` parameter of `crate::action_hash`.
    pub fn to_action_input(&self) -> Value {
        json!({
            "account_alias": self.account_alias,
            "category": self.category,
            "channel": self.channel,
            "content_sha256": self.content_sha256,
            "expires_at_ms": self.expires_at_ms,
            "recipe_version": self.recipe_version,
            "revision_id": self.revision_id,
            "tags": self.tags,
            "visibility": self.visibility,
        })
    }

    /// Computes the one-time `action_hash` for `mcp__pao__blog_publish` via `crate::action_hash`.
    pub fn compute_action_hash(&self, approval_id: ApprovalId, task_id: TaskId) -> String {
        crate::action_hash(approval_id, task_id, "mcp__pao__blog_publish", &self.to_action_input())
    }

    /// Re-verifies payload bindings against the sealed `DraftRevision` and expiry timestamp
    /// immediately before entering `Dispatching` (`POL-PUB-02`).
    pub fn validate(&self, revision: &DraftRevision, now_ms: i64) -> Result<(), BlogContractError> {
        if !revision.verify_integrity() {
            return Err(BlogContractError::IntegrityMismatch(revision.revision_id.clone()));
        }
        if self.revision_id != revision.revision_id
            || self.content_sha256 != revision.content_sha256
            || self.tags != revision.tags
        {
            return Err(BlogContractError::IntegrityMismatch(format!(
                "publish payload ({}, {}) does not match sealed revision ({}, {})",
                self.revision_id, self.content_sha256, revision.revision_id, revision.content_sha256
            )));
        }
        for (name, val) in [
            ("channel", self.channel.as_str()),
            ("account_alias", self.account_alias.as_str()),
            ("recipe_version", self.recipe_version.as_str()),
        ] {
            if val.trim().is_empty() {
                return Err(BlogContractError::MissingField(name));
            }
        }
        if !matches!(self.visibility.as_str(), "private" | "protected" | "public") {
            return Err(BlogContractError::InvalidVisibility(self.visibility.clone()));
        }
        if now_ms > self.expires_at_ms {
            return Err(BlogContractError::ExpiredApproval { now_ms, expires_at_ms: self.expires_at_ms });
        }
        Ok(())
    }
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

    #[test]
    fn loop_guard_halts_on_repeated_failure_and_no_progress() {
        let mut guard = LoopGuard::new(2, 3);
        let fp = LoopFingerprint::new("task-1", "MCP__PAO__BROWSER_CLICK", "#publish-btn", "dom-hash-a");

        // First failure is tolerated so a deterministic single retry can run.
        assert_eq!(guard.record_step(fp.clone(), false, false), LoopVerdict::Continue);
        assert_eq!(guard.identical_failure_count(&fp), 1);

        // Second identical failure (normalized case-insensitively) halts immediately (`POL-BUDGET-03`).
        let fp_same = LoopFingerprint::new("task-1", "mcp__pao__browser_click", "#publish-btn", "dom-hash-a");
        assert!(matches!(guard.record_step(fp_same, false, false), LoopVerdict::Halt { .. }));

        // Consecutive no-progress detection across distinct actions on another task (`max_no_progress_steps = 3`).
        let s1 = LoopFingerprint::new("task-2", "read", "sources/a.md", "st-1");
        let s2 = LoopFingerprint::new("task-2", "read", "sources/b.md", "st-2");
        let s3 = LoopFingerprint::new("task-2", "read", "sources/c.md", "st-3");
        assert_eq!(guard.record_step(s1, true, false), LoopVerdict::Continue);
        assert_eq!(guard.record_step(s2, true, false), LoopVerdict::Continue);
        assert_eq!(guard.consecutive_no_progress_count("task-2"), 2);

        // Making real progress resets the consecutive counter.
        let progress_step = LoopFingerprint::new("task-2", "read", "sources/d.md", "st-4");
        assert_eq!(guard.record_step(progress_step, true, true), LoopVerdict::Continue);
        assert_eq!(guard.consecutive_no_progress_count("task-2"), 0);

        // Three consecutive stagnant steps trigger immediate halt.
        assert_eq!(guard.record_step(s3.clone(), true, false), LoopVerdict::Continue);
        assert_eq!(guard.record_step(s3.clone(), true, false), LoopVerdict::Continue);
        assert!(matches!(guard.record_step(s3, true, false), LoopVerdict::Halt { .. }));

        guard.clear_task("task-1");
        assert_eq!(guard.identical_failure_count(&fp), 0);
    }

    fn sample_long_revision() -> (Brief, DraftRevision) {
        let brief = Brief {
            brief_id: "brief-20261203-001".into(),
            author_id: "friend-a".into(),
            author_rubric_version: "v1.2.0".into(),
            channel: "naver-blog".into(),
            account_alias: "friend-naver".into(),
            authorized_sources: vec!["notes/visit-log.md".into()],
            category: Some("맛집".into()),
            tags: vec!["성수맛집".into(), "주말방문".into()],
            max_revision_rounds: 3,
        };
        let tail_clause = "\n\n[말미 필수 예외 조건]: 브레이크타임(15:00~17:00)에는 라스트오더가 불가합니다.";
        let long_body = format!("{}{}", "가나다라마바사아자차카타파하 ".repeat(350), tail_clause);
        assert!(long_body.chars().count() > 4_000);

        let mut rev = DraftRevision {
            revision_id: "rev-20261203-001-r1".into(),
            parent_revision_id: None,
            brief_id: brief.brief_id.clone(),
            author_id: brief.author_id.clone(),
            author_rubric_version: brief.author_rubric_version.clone(),
            title: "성수동 주말 방문 솔직 후기".into(),
            body_markdown: long_body,
            media_captions: vec![MediaCaption {
                slot: "image-1".into(),
                caption: "입구 안내판에 적힌 영업시간".into(),
                claim_ids: vec!["C01".into()],
            }],
            claim_citations: vec![ClaimCitation {
                claim_id: "C01".into(),
                claim_text: "브레이크타임은 15:00~17:00이다".into(),
                source_ref: "notes/visit-log.md#L12".into(),
                source_quote: "브레이크타임 15:00-17:00 라스트오더 불가".into(),
            }],
            unverified_gaps: vec![],
            tags: brief.tags.clone(),
            content_sha256: String::new(),
        };
        rev.seal_content_sha256();
        (brief, rev)
    }

    #[test]
    fn draft_revision_preserves_over_4000_chars_and_detects_tampering() {
        let (brief, rev) = sample_long_revision();
        assert!(rev.body_markdown.chars().count() > 4_000);
        assert!(rev.body_markdown.ends_with("라스트오더가 불가합니다."));
        assert!(rev.verify_integrity());
        assert_eq!(rev.verify_against_brief(&brief), Ok(()));

        // Tampering past the 4,000-character mark, title, captions, tags, or brief_id MUST break `verify_integrity()`.
        let mut body_tampered = rev.clone();
        body_tampered.body_markdown.push_str(" (임의 추가)");
        assert!(!body_tampered.verify_integrity());

        let mut title_tampered = rev.clone();
        title_tampered.title = "과장된 광고 제목".into();
        assert!(!title_tampered.verify_integrity());

        let mut caption_tampered = rev.clone();
        caption_tampered.media_captions[0].caption = "출처 없는 주차 무료 안내".into();
        assert!(!caption_tampered.verify_integrity());

        let mut tag_tampered = rev.clone();
        tag_tampered.tags.push("협찬".into());
        assert!(!tag_tampered.verify_integrity());

        // `PublishApprovalPayload` binds all 8+1 fields into `pao_core::action_hash`.
        let payload = PublishApprovalPayload {
            revision_id: rev.revision_id.clone(),
            content_sha256: rev.content_sha256.clone(),
            channel: brief.channel.clone(),
            account_alias: brief.account_alias.clone(),
            visibility: "private".into(),
            category: brief.category.clone(),
            tags: rev.tags.clone(),
            recipe_version: "2.0.0".into(),
            expires_at_ms: 10_000,
        };
        assert_eq!(payload.validate(&rev, 9_999), Ok(()));
        assert!(matches!(payload.validate(&rev, 10_001), Err(BlogContractError::ExpiredApproval { .. })));

        let (approval_id, task_id) = (pao_protocol::Uuid::nil(), pao_protocol::Uuid::nil());
        let base_hash = payload.compute_action_hash(approval_id, task_id);

        let mut vis_changed = payload.clone();
        vis_changed.visibility = "public".into();
        assert_ne!(base_hash, vis_changed.compute_action_hash(approval_id, task_id));

        let mut ttl_changed = payload.clone();
        ttl_changed.expires_at_ms = 20_000;
        assert_ne!(base_hash, ttl_changed.compute_action_hash(approval_id, task_id));
    }

    #[test]
    fn eval_report_enforces_non_compensation_even_when_style_passes() {
        let (_brief, rev) = sample_long_revision();
        let supported_claim = FactClaim {
            claim_id: "C01".into(),
            location: "body_markdown".into(),
            claim_text: "브레이크타임은 15:00~17:00이다".into(),
            verdict: FactClaimVerdict::Supported,
            source_ref: Some("notes/visit-log.md#L12".into()),
            evidence: "방문 기록 원문 일치".into(),
            fix_guidance: None,
        };

        // Any `PartiallySupported`, `Contradicted`, or `Unverifiable` claim forces `Fail` even at 100/100 style.
        for bad_verdict in
            [FactClaimVerdict::PartiallySupported, FactClaimVerdict::Contradicted, FactClaimVerdict::Unverifiable]
        {
            let bad_claim = FactClaim {
                claim_id: "C02".into(),
                location: "body_markdown".into(),
                claim_text: "웨이팅이 항상 5분 이내다".into(),
                verdict: bad_verdict,
                source_ref: None,
                evidence: "원출처에 근거 없음".into(),
                fix_guidance: Some("출처 없는 대기시간 단정 문구 삭제".into()),
            };
            let report = EvalReport::evaluate(
                "eval-non-comp",
                &rev,
                vec![supported_claim.clone(), bad_claim],
                true,
                Some(100),
                vec![],
            );
            assert_eq!(report.factuality_gate, FactualityGate::Fail);
            assert_eq!(report.overall_verdict, OverallVerdict::Fail);
            assert!(!report.allows_channel_handoff(&rev));
        }

        // Tampered `DraftRevision` also forces `Fail` even if all listed claims are `Supported` and style passes.
        let mut tampered_rev = rev.clone();
        tampered_rev.body_markdown.push_str("\n숨은 문장 변조");
        let tampered_report = EvalReport::evaluate(
            "eval-tampered",
            &tampered_rev,
            vec![supported_claim.clone()],
            true,
            Some(100),
            vec![],
        );
        assert_eq!(tampered_report.factuality_gate, FactualityGate::Fail);
        assert_eq!(tampered_report.overall_verdict, OverallVerdict::Fail);

        // All claims `Supported` + `style_passed == false` -> `FactualityGate::Pass` + `OverallVerdict::Revise`.
        let revise_report = EvalReport::evaluate(
            "eval-revise",
            &rev,
            vec![supported_claim.clone()],
            false,
            Some(65),
            vec!["도입부 인사를 저자 루브릭 톤으로 완화하세요".into()],
        );
        assert_eq!(revise_report.factuality_gate, FactualityGate::Pass);
        assert_eq!(revise_report.overall_verdict, OverallVerdict::Revise);
        assert!(!revise_report.allows_channel_handoff(&rev));

        // All claims `Supported` + `style_passed == true` -> `OverallVerdict::Pass` and handoff allowed.
        let pass_report = EvalReport::evaluate("eval-pass", &rev, vec![supported_claim], true, Some(94), vec![]);
        assert_eq!(pass_report.factuality_gate, FactualityGate::Pass);
        assert_eq!(pass_report.overall_verdict, OverallVerdict::Pass);
        assert!(pass_report.allows_channel_handoff(&rev));

        // Post-evaluation edit invalidates reuse of the prior `Pass` report (`POL-EVAL-01`).
        let mut edited_after_eval = rev;
        edited_after_eval.body_markdown.push_str("\n재봉인된 수정 문장");
        edited_after_eval.seal_content_sha256();
        assert!(!pass_report.allows_channel_handoff(&edited_after_eval));
    }

    #[test]
    fn abandon_skip_and_fallback_downgrade_require_owner_approved_gate() {
        assert_eq!(DecisionGateReason::default(), DecisionGateReason::Ambiguity);
        assert!(!DecisionGateReason::Ambiguity.requires_owner_approval());
        assert!(DecisionGateReason::SkillUnavailable.requires_owner_approval());
        assert!(DecisionGateReason::FallbackDowngrade.requires_owner_approval());
        assert!(DecisionGateReason::AbandonOrSkip.requires_owner_approval());

        let reg = AgentRegistry::with_defaults();
        let mut run = CoordinatorRun::new("run-owner-gates", 4, 2, 5.0).unwrap();
        run.add_task(&reg, "task-skill", "developer", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "task-fallback", "developer", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "task-abandon", "developer", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "dep-abandon", "verifier", vec!["task-abandon".into()], true, ExecutionStrategy::Single)
            .unwrap();
        run.add_task(&reg, "task-skip", "developer", vec![], true, ExecutionStrategy::Single).unwrap();
        run.add_task(&reg, "dep-skip", "verifier", vec!["task-skip".into()], true, ExecutionStrategy::Single).unwrap();

        run.dispatch("task-skill", 0.5).unwrap();
        run.dispatch("task-fallback", 0.5).unwrap();
        run.dispatch("task-abandon", 0.5).unwrap();
        run.dispatch("task-skip", 0.5).unwrap();

        // All gated transitions are blocked before owner approval.
        assert!(matches!(
            run.confirm_fallback_downgrade("task-skill"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        assert!(matches!(
            run.confirm_fallback_downgrade("task-fallback"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        assert!(matches!(
            run.fail_with_owner_gate("task-abandon", "cannot finish", Some(0.1)),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        assert!(matches!(
            run.skip_with_owner_gate("task-skip", "optional"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));

        // 1. SkillUnavailable forces requires_owner_approval = true even when caller passes false.
        run.block_with_reason(
            "task-skill",
            "g-skill",
            DecisionGateReason::SkillUnavailable,
            "Skill unavailable; allow fallback?",
            false,
        )
        .unwrap();
        match &run.task("task-skill").unwrap().status {
            RunTaskStatus::Blocked(gate) => {
                assert_eq!(gate.reason, DecisionGateReason::SkillUnavailable);
                assert!(gate.requires_owner_approval);
            }
            other => panic!("expected Blocked, got {other:?}"),
        }
        assert_eq!(
            run.resolve_gate("task-skill", "g-skill", "auto fallback", false),
            Err(CoordinatorError::OwnerApprovalRequired("g-skill".into()))
        );
        assert!(matches!(
            run.confirm_fallback_downgrade("task-skill"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        // Owner declining skill bypass (retry) must NOT unlock bypass or fallback downgrade.
        let declined = run.resolve_gate_with_decision("task-skill", "g-skill", "retry with MCP", true, false).unwrap();
        assert_eq!(declined.reason, DecisionGateReason::SkillUnavailable);
        assert!(!run.task("task-skill").unwrap().approved_skill_bypass);
        assert!(matches!(run.confirm_skill_bypass("task-skill"), Err(CoordinatorError::OwnerApprovalRequired(_))));

        run.block_with_reason(
            "task-skill",
            "g-skill-2",
            DecisionGateReason::SkillUnavailable,
            "Skill still unavailable; allow bypass?",
            false,
        )
        .unwrap();
        let resolved_skill = run.resolve_gate("task-skill", "g-skill-2", "approved bypass", true).unwrap();
        assert_eq!(resolved_skill.reason, DecisionGateReason::SkillUnavailable);
        assert!(run.task("task-skill").unwrap().approved_skill_bypass);
        assert!(!run.task("task-skill").unwrap().approved_fallback_downgrade);
        assert!(!run.task("task-skill").unwrap().approved_abandon_or_skip);
        assert_eq!(run.confirm_skill_bypass("task-skill"), Ok(()));
        assert!(matches!(
            run.confirm_fallback_downgrade("task-skill"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        assert!(matches!(
            run.fail_with_owner_gate("task-skill", "abandon", None),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));

        // 2. FallbackDowngrade forces requires_owner_approval = true even when caller passes false.
        run.block_with_reason(
            "task-fallback",
            "g-fb",
            DecisionGateReason::FallbackDowngrade,
            "Downgrade model tier?",
            false,
        )
        .unwrap();
        match &run.task("task-fallback").unwrap().status {
            RunTaskStatus::Blocked(gate) => {
                assert_eq!(gate.reason, DecisionGateReason::FallbackDowngrade);
                assert!(gate.requires_owner_approval);
            }
            other => panic!("expected Blocked, got {other:?}"),
        }
        assert_eq!(
            run.resolve_gate("task-fallback", "g-fb", "downgrade", false),
            Err(CoordinatorError::OwnerApprovalRequired("g-fb".into()))
        );
        run.resolve_gate("task-fallback", "g-fb", "downgrade approved", true).unwrap();
        assert_eq!(run.confirm_fallback_downgrade("task-fallback"), Ok(()));

        // 3. AbandonOrSkip -> fail_with_owner_gate requires owner-approved resolution.
        run.block_with_reason("task-abandon", "g-abandon", DecisionGateReason::AbandonOrSkip, "Abandon task?", false)
            .unwrap();
        match &run.task("task-abandon").unwrap().status {
            RunTaskStatus::Blocked(gate) => {
                assert_eq!(gate.reason, DecisionGateReason::AbandonOrSkip);
                assert!(gate.requires_owner_approval);
            }
            other => panic!("expected Blocked, got {other:?}"),
        }
        assert_eq!(
            run.resolve_gate("task-abandon", "g-abandon", "abandon", false),
            Err(CoordinatorError::OwnerApprovalRequired("g-abandon".into()))
        );
        assert!(matches!(
            run.fail_with_owner_gate("task-abandon", "owner approved abandon", Some(0.2)),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        run.resolve_gate("task-abandon", "g-abandon", "abandon approved", true).unwrap();
        assert!(run.task("task-abandon").unwrap().approved_abandon_or_skip);
        assert!(!run.task("task-abandon").unwrap().approved_fallback_downgrade);
        assert!(matches!(
            run.confirm_fallback_downgrade("task-abandon"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        let abandon_skipped = run.fail_with_owner_gate("task-abandon", "owner approved abandon", Some(0.2)).unwrap();
        assert_eq!(abandon_skipped, vec!["dep-abandon"]);
        assert_eq!(
            run.task("task-abandon").unwrap().status,
            RunTaskStatus::Failed { reason: "owner approved abandon".into() }
        );
        assert!(matches!(run.task("dep-abandon").unwrap().status, RunTaskStatus::Skipped { .. }));

        // 4. AbandonOrSkip -> skip_with_owner_gate requires owner-approved resolution & releases reservation.
        run.block_with_reason("task-skip", "g-skip", DecisionGateReason::AbandonOrSkip, "Skip task?", false).unwrap();
        match &run.task("task-skip").unwrap().status {
            RunTaskStatus::Blocked(gate) => {
                assert_eq!(gate.reason, DecisionGateReason::AbandonOrSkip);
                assert!(gate.requires_owner_approval);
            }
            other => panic!("expected Blocked, got {other:?}"),
        }
        assert_eq!(
            run.resolve_gate("task-skip", "g-skip", "skip", false),
            Err(CoordinatorError::OwnerApprovalRequired("g-skip".into()))
        );
        assert!(matches!(
            run.skip_with_owner_gate("task-skip", "owner approved skip"),
            Err(CoordinatorError::OwnerApprovalRequired(_))
        ));
        run.resolve_gate("task-skip", "g-skip", "skip approved", true).unwrap();
        let reserved_before = run.total_reserved_usd();
        let spent_before = run.spent_usd;
        let skip_dependents = run.skip_with_owner_gate("task-skip", "owner approved skip").unwrap();
        assert_eq!(skip_dependents, vec!["dep-skip"]);
        assert_eq!(
            run.task("task-skip").unwrap().status,
            RunTaskStatus::Skipped { reason: "owner approved skip".into() }
        );
        assert!(matches!(run.task("dep-skip").unwrap().status, RunTaskStatus::Skipped { .. }));
        assert!((run.total_reserved_usd() - (reserved_before - 0.5)).abs() < 1e-9);
        assert!((run.spent_usd - (spent_before + 0.5)).abs() < 1e-9);
    }
}
