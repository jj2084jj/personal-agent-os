//! The single actor that owns all state. Every change is an event: appended to
//! SQLite, applied to the in-memory projection, then broadcast. Boot = replay.

use crate::memory_bridge::HostMemory;
use pao_agents::{
    AgentControl, AgentEvent, AgentHandle, ChatMessage, DataEgressPolicy, DirectApiConfig, ModelVerificationState,
    ProviderKind, ProviderRegistry, ProviderSelectionRequest, RuntimeKind, StartSpec,
};
use pao_core::{
    ApprovalError, Decision, FastRouteCategory, LocalTaskClassification, ModelTier, PolicyCtx, TaskComplexity,
};
use pao_protocol::*;
use pao_store::{Store, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::process::Command as TokioCommand;
use tokio::sync::{broadcast, mpsc, oneshot};

mod attachments;
mod compaction;
mod office;
mod ownership;
mod plan_mode;
mod routing;
mod runtime_exec;
mod workflow;

pub(crate) use ownership::{
    OwnershipScope, device_id_from_workspace, is_forbidden_host_data_path, resolve_device_workspace,
    resolve_local_cli_workspace,
};
use ownership::{SessionOwners, can_access_map, host_home_dir};
use plan_mode::{
    clarification_message, infer_execution_role_for_plan, is_extremely_ambiguous, is_plan_approval_message,
    is_plan_cancel_message, make_plan_title, parse_explicit_plan_command,
};
pub use routing::{
    apply_provider_approvals, is_quota_exhausted_error, load_provider_registry, load_routing_preferences,
    save_routing_preferences,
};
use routing::{sanitize_routing_preferences, validate_model};
pub use runtime_exec::{
    HIGH_COST_REPEAT_LIMIT, PROVIDER_APPROVALS_FILE, ROUTING_PREFS_FILE, RUNTIME_NO_SILENT_ABANDON_INVARIANT,
    build_agent_system_prompt, detect_required_skill_for_prompt, is_high_cost_visual_tool,
    prompt_explicitly_allows_skill_bypass,
};
use runtime_exec::{
    agent_kind_for_profile, default_profile_for_agent, extract_artifact_from_tool_input,
    extract_artifact_from_tool_output, supports_permission_hook, truncate_artifact_id,
};

pub fn skill_infos_from_registry(reg: &pao_skills::Registry) -> Vec<SkillInfo> {
    reg.skills
        .values()
        .map(|s| SkillInfo {
            id: s.manifest.id.clone(),
            version: s.manifest.version.clone(),
            builtin: s.builtin,
            description: s.manifest.description.clone(),
            allowed_tools: s.manifest.allowed_tools.clone(),
            representative: s.manifest.representative,
            companion_skills: s.manifest.companion_skills.clone(),
            default_room: s.manifest.default_room.clone(),
        })
        .collect()
}

#[derive(Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub claude_bin: PathBuf,
    pub agy_bin: PathBuf,
    pub codex_bin: PathBuf,
    pub approval_ttl_ms: i64,
    /// `pao-host` binary + ego-browser path, to give agents the MCP tools.
    pub mcp: Option<(PathBuf, PathBuf)>,
    /// Stop a single task once its agent cost passes this (runaway loops).
    pub task_budget_usd: Option<f64>,
}

impl Config {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            claude_bin: "claude".into(),
            agy_bin: "agy".into(),
            codex_bin: "codex".into(),
            approval_ttl_ms: 10 * 60 * 1000,
            mcp: None,
            task_budget_usd: None,
        }
    }
}

enum Msg {
    Command {
        cmd_id: CommandId,
        cmd: Command,
        scope: OwnershipScope,
        reply: oneshot::Sender<Outcome>,
    },
    Subscribe {
        after: u64,
        reply: oneshot::Sender<Subscription>,
    },
    OfficeState {
        reply: oneshot::Sender<Result<OfficeSnapshotWire, String>>,
    },
    CompressSessionForEmployee {
        session_id: SessionId,
        scope: OwnershipScope,
        reply: oneshot::Sender<Result<QueryResult, String>>,
    },
    BroadcastLive {
        body: EventBody,
        ack: oneshot::Sender<()>,
    },
    TerminateDeviceSessions {
        device_id: String,
        local_cli_only: bool,
        reply: oneshot::Sender<usize>,
    },
    ListLocalWorkspaces {
        reply: oneshot::Sender<(Vec<LocalWorkspaceEntry>, Vec<LocalWorkspaceEntry>, String)>,
    },
    Agent {
        session_id: SessionId,
        generation: u64,
        ev: AgentEvent,
    },
    SessionCompactionReady(compaction::CompactionOutcome),
    Tick,
    Shutdown,
}

pub struct Subscription {
    pub latest_seq: u64,
    pub backlog: Vec<Event>,
    pub live: broadcast::Receiver<HostMsg>,
}

#[derive(Clone)]
pub struct EngineHandle {
    tx: mpsc::UnboundedSender<Msg>,
    owners: SessionOwners,
    data_dir: PathBuf,
    memory: HostMemory,
}

impl EngineHandle {
    pub fn memory(&self) -> &HostMemory {
        &self.memory
    }

    pub async fn command(&self, cmd_id: CommandId, cmd: Command) -> Outcome {
        self.command_scoped(cmd_id, cmd, OwnershipScope::Owner).await
    }

    pub(crate) async fn command_scoped(&self, cmd_id: CommandId, cmd: Command, scope: OwnershipScope) -> Outcome {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::Command { cmd_id, cmd, scope, reply });
        rx.await.unwrap_or_else(|_| err(ErrorCode::Internal, "engine stopped"))
    }

    pub(crate) fn can_access(&self, scope: &OwnershipScope, session_id: SessionId) -> bool {
        can_access_map(&self.owners, &self.data_dir, scope, session_id)
    }

    /// ego task space name → session, for every session this scope may watch (`UX-10@1`).
    pub(crate) fn browser_spaces(&self, scope: &OwnershipScope) -> crate::live_view::Spaces {
        let ids: Vec<SessionId> = self.owners.read().unwrap_or_else(|e| e.into_inner()).keys().copied().collect();
        ids.into_iter()
            .filter(|id| can_access_map(&self.owners, &self.data_dir, scope, *id))
            .map(|id| (pao_browser::live::space_name(&id.to_string()), id))
            .collect()
    }

    /// Backlog and live stream are taken in one engine step: no gap, no overlap.
    pub async fn subscribe(&self, after: u64) -> Option<Subscription> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::Subscribe { after, reply });
        rx.await.ok()
    }

    /// Reads the live AI Office snapshot (rooms, tasks, checklists, feed, schedules).
    pub async fn office_snapshot(&self) -> Result<OfficeSnapshotWire, String> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::OfficeState { reply });
        rx.await.unwrap_or_else(|_| Err("engine stopped".into()))
    }

    /// Compresses a chat session into a sequential employee subtask draft (`UX-11`).
    pub(crate) async fn compress_session_for_employee(
        &self,
        session_id: SessionId,
        scope: OwnershipScope,
    ) -> Result<QueryResult, String> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::CompressSessionForEmployee { session_id, scope, reply });
        rx.await.unwrap_or_else(|_| Err("engine stopped".into()))
    }

    /// Sends a live-only event (`seq: 0`) to connected subscribers without writing to `events.db`.
    pub async fn broadcast_live_event(&self, body: EventBody) {
        let (ack, rx) = oneshot::channel();
        if self.tx.send(Msg::BroadcastLive { body, ack }).is_ok() {
            let _ = rx.await;
        }
    }

    /// Immediately terminates active CLI sessions owned by `device_id` (`ORCH-19`).
    pub async fn terminate_device_sessions(&self, device_id: &str, local_cli_only: bool) -> usize {
        let (reply, rx) = oneshot::channel();
        if self
            .tx
            .send(Msg::TerminateDeviceSessions { device_id: device_id.to_string(), local_cli_only, reply })
            .is_err()
        {
            return 0;
        }
        rx.await.unwrap_or(0)
    }

    /// Returns recent Mac project directories and default base location presets (`UX-13`).
    pub async fn list_local_workspaces(&self) -> (Vec<LocalWorkspaceEntry>, Vec<LocalWorkspaceEntry>, String) {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(Msg::ListLocalWorkspaces { reply }).is_err() {
            return (Vec::new(), Vec::new(), host_home_dir().to_string_lossy().into_owned());
        }
        rx.await.unwrap_or_else(|_| (Vec::new(), Vec::new(), host_home_dir().to_string_lossy().into_owned()))
    }

    /// Responds to an approval request with `ApproveOnce` using a fresh command ID.
    pub async fn approve_once(&self, req: &ApprovalRequest) -> Outcome {
        self.command(
            Uuid::now_v7(),
            Command::RespondApproval {
                approval_id: req.approval_id,
                action_hash: req.action_hash.clone(),
                response: ApprovalResponse::ApproveOnce,
            },
        )
        .await
    }

    /// Stops without writing anything, like a crash (agents are killed on drop).
    pub fn shutdown(&self) {
        let _ = self.tx.send(Msg::Shutdown);
    }
}

#[derive(Clone, Debug)]
struct FallbackCandidate {
    profile_id: String,
    agent: AgentKind,
    tier: ModelTier,
    model: String,
    role_id: String,
    role_label: String,
    activity: String,
}

const PENDING_PLAN_TTL_MS: i64 = 15 * 60 * 1000;
const MAX_PENDING_PLANS: usize = 32;
pub(super) const MAX_TASK_ARTIFACTS: usize = 32;
pub(super) const MAX_ARTIFACT_ID_BYTES: usize = 256;

#[derive(Clone, Debug)]
enum PendingPlanExecution {
    /// Execute directly inside the existing parent session (`D-035`, `ORCH-10`).
    SingleSession { title: String, execution_tier: ModelTier, role_id: String, role_label: String },
    /// Explicit AI Office room, representative skill, or scheduled workflow (`ORCH-14`, `ORCH-15`).
    OfficeWorkflow { spec: WorkflowSpec, representative_skill: Option<String> },
}

#[derive(Clone, Debug)]
struct PendingWorkflowPlan {
    session_id: SessionId,
    plan_id: String,
    title: String,
    steps: Vec<PlannedStepWire>,
    execution: PendingPlanExecution,
    created_at_ms: i64,
}

struct Session {
    profile_id: String,
    agent: AgentKind,
    model: Option<String>,
    /// User-requested model selector (`"auto"` vs explicit manual pin vs `None`).
    requested_model: Option<String>,
    workspace: PathBuf,
    /// Optional orchestration role ID (`AgentRegistry` fixed ceiling enforced in `on_approval_request`).
    role_id: Option<String>,
    resume_token: Option<String>,
    agent_handle: Option<AgentHandle>,
    generation: u64,
    current_task: Option<TaskId>,
    /// Tools allowed by the skill active in the current turn.
    skill_tools: Option<Vec<String>>,
    /// All skill IDs currently contributing to `skill_tools` in this session.
    loaded_skills: Vec<String>,
    /// True after a cross-provider switch so the next spawn receives prior conversation context (`ADR-028`).
    pending_handoff: bool,
    /// Ordered remaining fallback candidates for the active Auto turn (`ORCH-09`).
    active_fallback_queue: Vec<FallbackCandidate>,
    /// Prompt text retained while an Auto turn is in flight so quota fallback can retry cleanly (`ORCH-09`).
    active_prompt_text: Option<String>,
    /// Latest route attribution applied to the session (`ORCH-07`).
    active_route: Option<RouteAttributionWire>,
    /// True while the parent session is in `/plan` mode (`D-035`, `ORCH-10`).
    in_plan_mode: bool,
    /// Active single-session `WorkflowPlanProposed` id awaiting owner confirmation or follow-up.
    active_plan_id: Option<String>,
    /// Title of the active `/plan` request.
    plan_title: Option<String>,
    /// Execution model tier selected for post-approval single-session execution.
    plan_execution_tier: Option<ModelTier>,
    /// Execution role (`role_id`, `role_label`) selected for post-approval single-session execution.
    plan_execution_role: Option<(String, String)>,
    /// Rolling structured core state block produced by auto-compaction.
    compacted_summary: Option<String>,
    /// Highest event seq folded into `compacted_summary`.
    compacted_through_seq: u64,
    /// Guard preventing overlapping background compaction tasks for this session.
    compacting: bool,
    closed: bool,
}

impl Session {
    fn clear_plan_state(&mut self) {
        self.in_plan_mode = false;
        self.active_plan_id = None;
        self.plan_title = None;
        self.plan_execution_tier = None;
        self.plan_execution_role = None;
    }
}

struct Pending {
    req: ApprovalRequest,
    original_input: Value,
    session_id: SessionId,
    native_id: String,
}

pub struct Engine {
    cfg: Config,
    store: Store,
    memory: HostMemory,
    sessions: HashMap<SessionId, Session>,
    owners: SessionOwners,
    approval_sessions: HashMap<ApprovalId, SessionId>,
    tasks: HashMap<TaskId, (SessionId, TaskState)>,
    pending: HashMap<ApprovalId, Pending>,
    skills: pao_skills::Registry,
    agent_registry: pao_core::orchestration::AgentRegistry,
    providers: ProviderRegistry,
    routing_preferences: RoutingPreferencesWire,
    pending_workflow_plans: HashMap<String, PendingWorkflowPlan>,
    workflows: HashMap<WorkflowId, workflow::Run>,
    /// Active single-session sequential employee subtask runs (`ORCH-18`, `UX-12`).
    employee_runs: HashMap<SessionId, office::EmployeeRun>,
    /// Last agent message per task (context handed to dependent workflow steps).
    last_message: HashMap<TaskId, String>,
    /// Per-command idempotency cache binding each `CommandId` to its issuing `OwnershipScope` (`F-07`).
    commands: HashMap<CommandId, (OwnershipScope, Outcome)>,
    /// FIFO eviction order for `commands` so long-running hosts stay memory-bounded.
    command_order: std::collections::VecDeque<CommandId>,
    /// Live AI Office room status + speech bubble overlays (`UX-07`).
    office_bubbles: HashMap<String, (OfficeRoomStatus, String)>,
    /// In-flight tool calls that may produce artifacts once `ToolFinished { ok: true }` arrives.
    pending_tool_artifacts: HashMap<(TaskId, String), (String, Option<String>)>,
    /// Produced artifact paths / IDs recorded per task (`ORCH-12`).
    task_artifacts: HashMap<TaskId, Vec<String>>,
    task_cost: HashMap<TaskId, f64>,
    live: broadcast::Sender<HostMsg>,
    tx: mpsc::UnboundedSender<Msg>,
}

type Res = Result<Outcome, Outcome>;

fn err(code: ErrorCode, message: impl Into<String>) -> Outcome {
    Outcome::Err { code, message: message.into() }
}

impl Engine {
    /// Returns the Host's `pao-memory` bridge handle (`<data_dir>/memory.db`).
    pub fn memory(&self) -> &HostMemory {
        &self.memory
    }

    /// Replays the log, marks work that was in flight as interrupted, starts the actor.
    pub fn spawn(cfg: Config, store: Store) -> pao_store::Result<EngineHandle> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (live, _) = broadcast::channel(4096);
        let cfg_dir = cfg.data_dir.clone();
        let owners = Arc::new(RwLock::new(Self::load_owners(&cfg_dir)));
        let memory = if cfg_dir.is_dir() { HostMemory::open_in_data_dir(&cfg_dir) } else { HostMemory::in_memory() }
            .map_err(|e| match e {
                pao_memory::MemoryError::Db(db_err) => db_err,
                other => pao_store::Error::InvalidParameterName(other.to_string()),
            })?;
        let mut e = Engine {
            cfg,
            store,
            memory: memory.clone(),
            sessions: HashMap::new(),
            owners: owners.clone(),
            approval_sessions: HashMap::new(),
            tasks: HashMap::new(),
            pending: HashMap::new(),
            skills: pao_skills::Registry::load(&cfg_dir).map_err(pao_store::Error::InvalidParameterName)?,
            agent_registry: pao_core::orchestration::AgentRegistry::with_defaults(),
            providers: load_provider_registry(&cfg_dir),
            routing_preferences: load_routing_preferences(&cfg_dir),
            pending_workflow_plans: HashMap::new(),
            workflows: HashMap::new(),
            employee_runs: HashMap::new(),
            last_message: HashMap::new(),
            commands: HashMap::new(),
            command_order: std::collections::VecDeque::new(),
            office_bubbles: HashMap::new(),
            pending_tool_artifacts: HashMap::new(),
            task_artifacts: HashMap::new(),
            task_cost: HashMap::new(),
            live,
            tx: tx.clone(),
        };
        for ev in e.store.events_after(0)? {
            e.apply(&ev);
        }
        e.recover()?;
        e.ensure_office_rooms_seeded()?;
        if let Ok(repaired) = e.store.refresh_future_office_schedules(DateTime::<Utc>::from(std::time::SystemTime::now()))
            && repaired > 0
        {
            tracing::info!(repaired, "recomputed future office schedule next_run_at in local timezone");
        }

        let ticker = tx.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_millis(200));
            while ticker.send(Msg::Tick).is_ok() {
                t.tick().await;
            }
        });
        let data_dir = e.cfg.data_dir.clone();
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if matches!(msg, Msg::Shutdown) {
                    break;
                }
                if let Err(e) = e.handle(msg).await {
                    tracing::error!("engine: {e}");
                }
            }
        });
        Ok(EngineHandle { tx, owners, data_dir, memory })
    }

    fn recover(&mut self) -> pao_store::Result<()> {
        let stale: Vec<(TaskId, SessionId, TaskState)> = self
            .tasks
            .iter()
            .filter(|(_, (_, s))| !s.is_terminal() && *s != TaskState::Interrupted)
            .map(|(t, (s, st))| (*t, *s, st.clone()))
            .collect();
        for (task_id, session_id, state) in stale {
            if let TaskState::WaitingForApproval { approval_id } = state {
                self.emit(
                    session_id,
                    Some(task_id),
                    EventBody::ApprovalResolved { approval_id, resolution: Resolution::Abandoned },
                )?;
            }
            self.set_state(task_id, TaskState::Interrupted)?;
        }
        self.recover_workflows()
    }

    /// Projection update. Must stay deterministic: it runs on replay too.
    fn apply(&mut self, ev: &Event) {
        match &ev.body {
            EventBody::SessionCreated { agent, model, workspace, .. } => {
                self.ensure_inferred_owner(ev.session_id, workspace);
                self.sessions.insert(
                    ev.session_id,
                    Session {
                        profile_id: default_profile_for_agent(*agent).to_string(),
                        agent: *agent,
                        model: model.clone(),
                        requested_model: model.clone(),
                        workspace: workspace.clone(),
                        role_id: None,
                        resume_token: None,
                        agent_handle: None,
                        generation: 0,
                        current_task: None,
                        skill_tools: None,
                        loaded_skills: Vec::new(),
                        pending_handoff: false,
                        active_fallback_queue: Vec::new(),
                        active_prompt_text: None,
                        active_route: None,
                        in_plan_mode: false,
                        active_plan_id: None,
                        plan_title: None,
                        plan_execution_tier: None,
                        plan_execution_role: None,
                        compacted_summary: None,
                        compacted_through_seq: 0,
                        compacting: false,
                        closed: false,
                    },
                );
            }
            EventBody::AgentAttached { resume_token } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    if let Some(t) = resume_token {
                        s.resume_token = Some(t.clone());
                    }
                    s.pending_handoff = false;
                }
            }
            EventBody::AgentExited { .. } => {}
            EventBody::TaskCreated { .. } => {
                if let Some(t) = ev.task_id {
                    self.tasks.insert(t, (ev.session_id, TaskState::Queued));
                    if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                        s.current_task = Some(t);
                    }
                }
            }
            EventBody::TaskStateChanged { state } => {
                if let Some(entry) = ev.task_id.and_then(|t| self.tasks.get_mut(&t)) {
                    entry.1 = state.clone();
                }
            }
            EventBody::SessionClosed => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.closed = true;
                }
            }
            EventBody::ModelChanged { model } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.model = model.clone();
                    s.requested_model = model.clone();
                }
            }
            EventBody::ProviderChanged { profile_id, agent, model, handoff_messages } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.profile_id = profile_id.clone();
                    s.agent = *agent;
                    s.model = model.clone();
                    s.requested_model = model.clone();
                    s.resume_token = None;
                    s.skill_tools = None;
                    s.pending_handoff = *handoff_messages > 0;
                }
            }
            EventBody::SessionCompacted { summary, .. } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.compacted_summary = Some(summary.clone());
                    s.compacted_through_seq = ev.seq;
                    s.resume_token = None;
                    s.pending_handoff = true;
                }
            }
            EventBody::RouteAssigned { attribution } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.active_route = Some(attribution.clone());
                }
            }
            EventBody::AgentMessage { text } => {
                if let Some(t) = ev.task_id {
                    self.last_message.insert(t, text.clone());
                }
            }
            EventBody::ToolStarted { call_id, name, input } => {
                if let Some(t) = ev.task_id {
                    let candidate = extract_artifact_from_tool_input(name, input);
                    if candidate.is_some()
                        || matches!(name.as_str(), "mcp__pao__browser_screenshot" | "mcp__pao__blog_draft_save")
                    {
                        self.pending_tool_artifacts.insert((t, call_id.clone()), (name.clone(), candidate));
                    }
                }
            }
            EventBody::ToolFinished { call_id, ok, output } => {
                if let Some(t) = ev.task_id
                    && let Some((tool_name, candidate)) = self.pending_tool_artifacts.remove(&(t, call_id.clone()))
                    && *ok
                {
                    let artifact = candidate.or_else(|| extract_artifact_from_tool_output(&tool_name, output));
                    if let Some(raw_item) = artifact {
                        let item = truncate_artifact_id(&raw_item);
                        if !item.is_empty() {
                            let entry = self.task_artifacts.entry(t).or_default();
                            if entry.len() < MAX_TASK_ARTIFACTS && !entry.iter().any(|existing| existing == &item) {
                                entry.push(item);
                            }
                        }
                    }
                }
            }
            EventBody::ApprovalRequested(r) => {
                self.approval_sessions.insert(r.approval_id, ev.session_id);
            }
            _ => self.apply_workflow(ev),
        }
    }

    fn emit(&mut self, session_id: SessionId, task_id: Option<TaskId>, body: EventBody) -> pao_store::Result<()> {
        let ev = self.store.append(session_id, task_id, body)?;
        self.apply(&ev);
        let _ = self.live.send(HostMsg::Event(ev));
        Ok(())
    }

    fn set_state(&mut self, task_id: TaskId, to: TaskState) -> pao_store::Result<()> {
        let Some((session_id, from)) = self.tasks.get(&task_id).cloned() else { return Ok(()) };
        if !pao_core::can_transition(&from, &to) {
            tracing::warn!("ignored transition {from:?} -> {to:?} for {task_id}");
            return Ok(());
        }
        let terminal = to.is_terminal();
        self.emit(session_id, Some(task_id), EventBody::TaskStateChanged { state: to.clone() })?;
        if terminal || to == TaskState::Interrupted {
            self.workflow_task_ended(task_id, &to)?;
            self.prune_finished_task_caches(task_id);
        }
        Ok(())
    }

    /// Bounds long-running in-memory maps (`pending_tool_artifacts`, `last_message`,
    /// `task_cost`, `task_artifacts`, finished `workflows`) to prevent unbounded RAM growth.
    fn prune_finished_task_caches(&mut self, finished_task_id: TaskId) {
        const MAX_RETAINED_TASKS: usize = 512;
        const MAX_FINISHED_WORKFLOWS: usize = 64;
        self.pending_tool_artifacts.retain(|(tid, _), _| *tid != finished_task_id);
        if self.last_message.len() > MAX_RETAINED_TASKS {
            let to_drop: Vec<TaskId> = self
                .last_message
                .keys()
                .copied()
                .filter(|tid| *tid != finished_task_id && self.tasks.get(tid).is_some_and(|(_, st)| st.is_terminal()))
                .take(self.last_message.len() - MAX_RETAINED_TASKS)
                .collect();
            for tid in to_drop {
                self.last_message.remove(&tid);
                self.task_cost.remove(&tid);
                self.task_artifacts.remove(&tid);
            }
        }
        let finished_wf_count = self.workflows.values().filter(|w| w.finished).count();
        if finished_wf_count > MAX_FINISHED_WORKFLOWS {
            let drop_wf: Vec<WorkflowId> = self
                .workflows
                .iter()
                .filter(|(_, w)| w.finished)
                .map(|(id, _)| *id)
                .take(finished_wf_count - MAX_FINISHED_WORKFLOWS)
                .collect();
            for wid in drop_wf {
                self.workflows.remove(&wid);
            }
        }
    }

    fn cache_command_outcome(&mut self, cmd_id: CommandId, scope: OwnershipScope, outcome: Outcome) {
        const MAX_CACHED_COMMANDS: usize = 1_000;
        if !self.commands.contains_key(&cmd_id) {
            self.command_order.push_back(cmd_id);
        }
        self.commands.insert(cmd_id, (scope, outcome));
        while self.command_order.len() > MAX_CACHED_COMMANDS {
            if let Some(oldest) = self.command_order.pop_front() {
                self.commands.remove(&oldest);
            }
        }
    }

    async fn handle(&mut self, msg: Msg) -> pao_store::Result<()> {
        match msg {
            Msg::Command { cmd_id, cmd, scope, reply } => {
                let cached = match self.commands.get(&cmd_id) {
                    Some((_, o)) => Some(o.clone()),
                    None => self.store.command_outcome(cmd_id)?,
                };
                let outcome = match cached {
                    Some(prev) => self.authorize_cached_outcome(cmd_id, &scope, prev),
                    None => {
                        let o = self.command_scoped(cmd, &scope).await.unwrap_or_else(|e| e);
                        self.store.save_command(cmd_id, &o)?;
                        self.cache_command_outcome(cmd_id, scope, o.clone());
                        o
                    }
                };
                let _ = reply.send(outcome);
            }
            Msg::Subscribe { after, reply } => {
                let _ = reply.send(Subscription {
                    latest_seq: self.store.latest_seq()?,
                    backlog: self.store.events_after(after)?,
                    live: self.live.subscribe(),
                });
            }
            Msg::OfficeState { reply } => {
                let res = self.office_snapshot().map_err(|e| e.to_string());
                let _ = reply.send(res);
            }
            Msg::CompressSessionForEmployee { session_id, scope, reply } => {
                self.spawn_compress_session_for_employee(session_id, &scope, reply);
            }
            Msg::BroadcastLive { body, ack } => {
                self.broadcast_live_event(body);
                let _ = ack.send(());
            }
            Msg::TerminateDeviceSessions { device_id, local_cli_only, reply } => {
                let count = self.terminate_device_sessions(&device_id, local_cli_only);
                let _ = reply.send(count);
            }
            Msg::ListLocalWorkspaces { reply } => {
                let res = self.collect_local_workspaces();
                let _ = reply.send(res);
            }
            Msg::Agent { session_id, generation, ev } => {
                if self.sessions.get(&session_id).is_some_and(|s| s.generation == generation) {
                    self.agent_event(session_id, ev)?;
                }
            }
            Msg::SessionCompactionReady(out) => {
                self.apply_session_compaction_ready(out)?;
            }
            Msg::Tick => {
                self.expire_approvals()?;
                self.workflow_timeouts()?;
                self.run_due_office_schedules()?;
            }
            Msg::Shutdown => {}
        }
        Ok(())
    }

    fn authorize_cached_outcome(&self, cmd_id: CommandId, scope: &OwnershipScope, prev: Outcome) -> Outcome {
        if matches!(scope, OwnershipScope::Owner) {
            return prev;
        }
        if let Some((cached_scope, cached_outcome)) = self.commands.get(&cmd_id) {
            return if cached_scope == scope {
                cached_outcome.clone()
            } else {
                err(ErrorCode::Unauthorized, "command belongs to another principal")
            };
        }
        match &prev {
            Outcome::Ok { session_id: Some(sid), .. } if !self.has_access(scope, *sid) => {
                err(ErrorCode::Unauthorized, "command belongs to another principal")
            }
            Outcome::Ok { session_id: None, task_id: Some(tid) }
                if !self.tasks.get(tid).is_some_and(|(sid, _)| self.has_access(scope, *sid)) =>
            {
                err(ErrorCode::Unauthorized, "command belongs to another principal")
            }
            Outcome::Ok { session_id: None, task_id: None } => {
                err(ErrorCode::Unauthorized, "only the Mac owner can trigger global emergency stop")
            }
            _ => prev,
        }
    }

    pub(super) fn resolve_runtime_profile(&self, role_id: &str) -> Option<&pao_core::orchestration::AgentProfile> {
        use pao_core::orchestration::AgentPlane;
        self.agent_registry
            .get(role_id)
            .filter(|p| p.plane == AgentPlane::Runtime)
            .or_else(|| self.agent_registry.find_by_skill(role_id).into_iter().find(|p| p.plane == AgentPlane::Runtime))
    }

    async fn command_scoped(&mut self, cmd: Command, scope: &OwnershipScope) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        match cmd {
            Command::CreateSession { agent, model, workspace } => {
                let workspace = match scope {
                    OwnershipScope::Owner => workspace,
                    OwnershipScope::Device { device_id, .. } => {
                        let is_device_ws = device_id_from_workspace(&workspace, &self.cfg.data_dir).is_some()
                            || workspace.to_string_lossy().contains("pao-office-schedules");
                        if crate::devices::local_cli_control(&self.cfg.data_dir, device_id)
                            && !is_device_ws
                            && !workspace.as_os_str().is_empty()
                            && workspace != Path::new(".")
                        {
                            resolve_local_cli_workspace(&self.cfg.data_dir, &workspace)?
                        } else {
                            let req_ws = if is_device_ws { Path::new("") } else { workspace.as_path() };
                            resolve_device_workspace(&self.cfg.data_dir, device_id, req_ws, true)?
                        }
                    }
                };
                self.create_session_for(agent, model, workspace, scope.clone())
            }
            Command::SendMessage { session_id, text } => {
                self.require_session_access(scope, session_id)?;
                self.handle_send_message(session_id, text, scope).await
            }
            Command::RunWorkflow { mut workflow } => {
                if let OwnershipScope::Device { device_id, .. } = scope {
                    let is_device_ws = device_id_from_workspace(&workflow.workspace, &self.cfg.data_dir).is_some()
                        || workflow.workspace.to_string_lossy().contains("pao-office-schedules");
                    workflow.workspace = if crate::devices::local_cli_control(&self.cfg.data_dir, device_id)
                        && !is_device_ws
                        && !workflow.workspace.as_os_str().is_empty()
                        && workflow.workspace != Path::new(".")
                    {
                        resolve_local_cli_workspace(&self.cfg.data_dir, &workflow.workspace)?
                    } else {
                        let req_ws = if is_device_ws { Path::new("") } else { workflow.workspace.as_path() };
                        resolve_device_workspace(&self.cfg.data_dir, device_id, req_ws, true)?
                    };
                }
                self.start_workflow_for(workflow, scope.clone())
            }
            Command::CancelWorkflow { workflow_id } => {
                self.require_session_access(scope, workflow_id)?;
                if !self.workflows.get(&workflow_id).is_some_and(|w| !w.finished) {
                    return Err(err(ErrorCode::NotFound, "no running workflow with that id"));
                }
                self.cancel_workflow(workflow_id, "cancelled by user").map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(workflow_id), task_id: None })
            }
            Command::RespondApproval { approval_id, action_hash, response } => {
                if !matches!(scope, OwnershipScope::Owner) {
                    let Some(&sid) = self.approval_sessions.get(&approval_id) else {
                        return Err(err(ErrorCode::Unauthorized, "approval belongs to another principal"));
                    };
                    self.require_session_access(scope, sid)?;
                }
                let p =
                    self.pending.get(&approval_id).ok_or_else(|| err(ErrorCode::NotFound, "no pending approval"))?;
                match pao_core::verify_approval(&p.req, &action_hash, now_ms()) {
                    Err(ApprovalError::Mismatch) => {
                        return Err(err(ErrorCode::ApprovalMismatch, "action hash mismatch"));
                    }
                    Err(ApprovalError::Expired) => {
                        self.resolve(approval_id, false, Resolution::Expired).map_err(db)?;
                        return Err(err(ErrorCode::InvalidState, "approval expired"));
                    }
                    Ok(()) => {}
                }
                if matches!(response, ApprovalResponse::ApproveForSession)
                    && pao_core::requires_one_time_approval(&p.req.tool, &p.req.input)
                {
                    return Err(err(
                        ErrorCode::BadRequest,
                        format!("{} requires one-time approval and cannot be approved for session", p.req.tool),
                    ));
                }
                let (allow, resolution) = match response {
                    ApprovalResponse::ApproveOnce => (true, Resolution::Approved),
                    ApprovalResponse::ApproveForSession => (true, Resolution::ApprovedForSession),
                    ApprovalResponse::Reject { reason } => (false, Resolution::Rejected { reason }),
                };
                let task_id = p.req.task_id;
                self.resolve(approval_id, allow, resolution).map_err(db)?;
                Ok(Outcome::Ok { session_id: None, task_id: Some(task_id) })
            }
            Command::Cancel { task_id } => {
                if !matches!(scope, OwnershipScope::Owner) {
                    let Some((sid, _)) = self.tasks.get(&task_id) else {
                        return Err(err(ErrorCode::Unauthorized, "task belongs to another principal"));
                    };
                    self.require_session_access(scope, *sid)?;
                }
                let (session_id, state) =
                    self.tasks.get(&task_id).cloned().ok_or_else(|| err(ErrorCode::NotFound, "no such task"))?;
                if state.is_terminal() {
                    return Err(err(ErrorCode::InvalidState, "task already finished"));
                }
                self.cancel(session_id, task_id).map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) })
            }
            Command::CancelEmployeeRun { session_id } => {
                self.require_session_access(scope, session_id)?;
                if let Some(live_tid) = self.live_task(session_id) {
                    self.cancel(session_id, live_tid).map_err(db)?;
                }
                self.cleanup_employee_run_on_session(session_id, "사용자가 직원 작업을 종료했습니다.").map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
            }
            Command::CloseSession { session_id } => {
                self.require_session_access(scope, session_id)?;
                let s = self.sessions.get(&session_id).ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?;
                if let Some(t) = s.current_task.filter(|t| !self.tasks[t].1.is_terminal()) {
                    self.cancel(session_id, t).map_err(db)?;
                }
                // Dropping the handle kills the agent; its MCP server sees EOF and closes
                // the browser task space this session opened.
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.agent_handle = None;
                    s.active_fallback_queue.clear();
                    s.active_prompt_text = None;
                    s.active_route = None;
                    s.clear_plan_state();
                }
                self.pending_workflow_plans.retain(|_, plan| plan.session_id != session_id);
                let _ = self.cleanup_employee_run_on_session(session_id, "세션이 종료되었습니다.");
                self.emit(session_id, None, EventBody::SessionClosed).map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
            }
            Command::SetModel { session_id, model } => {
                self.require_session_access(scope, session_id)?;
                validate_model(model.as_deref())?;
                if !self.sessions.contains_key(&session_id) {
                    return Err(err(ErrorCode::NotFound, "no such session"));
                }
                if self.live_task(session_id).is_some() {
                    return Err(err(ErrorCode::InvalidState, "cannot change model while a task is running"));
                }
                // Validate against failed catalog entries when the profile is registered (`ADR-009`).
                let profile_id = self.sessions[&session_id].profile_id.clone();
                if let (Some(profile), Some(target)) = (self.providers.get(&profile_id), model.as_deref())
                    && !is_auto_model(target)
                    && let Some(entry) = profile.models.iter().find(|m| m.model_id == target)
                    && let ModelVerificationState::Failed { reason } = &entry.verification
                {
                    return Err(err(ErrorCode::BadRequest, format!("model `{target}` unavailable: {reason}")));
                }
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.model = model.clone();
                    s.requested_model = model.clone();
                    s.active_fallback_queue.clear();
                    s.active_prompt_text = None;
                    s.active_route = None;
                    // Drop the idle handle while preserving `resume_token` so the next turn
                    // respawns with the updated `--model` flag (`ADR-028`).
                    s.agent_handle = None;
                }
                self.emit(session_id, None, EventBody::ModelChanged { model }).map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
            }
            Command::SwitchProvider { session_id, profile_id, model } => {
                self.require_session_access(scope, session_id)?;
                validate_model(model.as_deref())?;
                let closed =
                    self.sessions.get(&session_id).ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?.closed;
                if closed {
                    return Err(err(ErrorCode::InvalidState, "session is closed"));
                }
                if self.live_task(session_id).is_some() {
                    return Err(err(ErrorCode::InvalidState, "cannot switch provider while a task is running"));
                }
                let wants_auto = model.as_deref().is_some_and(is_auto_model);
                let (agent, resolved_model) = if profile_id == "mock" {
                    (AgentKind::Mock, model.clone())
                } else {
                    apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
                    let profile = self.providers.get(&profile_id).ok_or_else(|| {
                        err(ErrorCode::BadRequest, format!("unknown provider profile `{profile_id}`"))
                    })?;
                    let req = ProviderSelectionRequest {
                        role_id: "chat".into(),
                        allows_side_effects: false,
                        requires_tools: false,
                        requires_vision: false,
                        requires_structured_output: false,
                        requires_strict_hard_cap: false,
                        data_egress_policy: DataEgressPolicy::AnyCloud,
                        approved_providers: None,
                        preferred_profile_id: Some(profile_id.clone()),
                        requested_model: if wants_auto { None } else { model.clone() },
                        estimated_tokens: 0,
                        estimated_usd: 0.0,
                        author_quota: None,
                    };
                    let chosen_model = profile.check_eligibility(&req).map_err(|reason| {
                        err(ErrorCode::BadRequest, format!("provider `{profile_id}` blocked by policy: {reason:?}"))
                    })?;
                    let final_model = if wants_auto { Some(AUTO_MODEL_ID.to_string()) } else { Some(chosen_model) };
                    (agent_kind_for_profile(profile.runtime, profile.provider), final_model)
                };
                let handoff_count = self.build_handoff_messages(session_id).len() as u32;
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.agent_handle = None;
                    s.resume_token = None;
                    s.skill_tools = None;
                    s.pending_handoff = handoff_count > 0;
                    s.active_fallback_queue.clear();
                    s.active_prompt_text = None;
                    s.active_route = None;
                }
                self.emit(
                    session_id,
                    None,
                    EventBody::ProviderChanged {
                        profile_id,
                        agent,
                        model: resolved_model,
                        handoff_messages: handoff_count,
                    },
                )
                .map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
            }
            Command::DeleteArtifact { session_id, path } => {
                self.require_session_access(scope, session_id)?;
                let s = self.sessions.get(&session_id).ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?;
                let full = if path.is_absolute() { path.clone() } else { s.workspace.join(&path) };
                // Resolve symlinks and `..` first; then it must be a plain file inside the
                // workspace and outside the host data dir (same rule as the artifact viewer).
                let real =
                    full.canonicalize().map_err(|e| err(ErrorCode::NotFound, format!("{}: {e}", full.display())))?;
                if !real.starts_with(&s.workspace) || is_forbidden_host_data_path(&real, &self.cfg.data_dir) {
                    return Err(err(ErrorCode::BadRequest, "only files inside the session's workspace can be deleted"));
                }
                if !real.is_file() {
                    return Err(err(ErrorCode::BadRequest, "not a file"));
                }
                std::fs::remove_file(&real).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
                self.emit(session_id, None, EventBody::ArtifactDeleted { requested: path, path: real }).map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
            }
            Command::EmergencyStop => {
                if !matches!(scope, OwnershipScope::Owner) {
                    return Err(err(ErrorCode::Unauthorized, "only the Mac owner can trigger global emergency stop"));
                }
                let live: Vec<(TaskId, SessionId)> =
                    self.tasks.iter().filter(|(_, (_, s))| !s.is_terminal()).map(|(t, (s, _))| (*t, *s)).collect();
                for (task_id, session_id) in live {
                    self.cancel(session_id, task_id).map_err(db)?;
                }
                for s in self.sessions.values_mut() {
                    s.agent_handle = None;
                    s.active_fallback_queue.clear();
                    s.active_prompt_text = None;
                    s.active_route = None;
                    s.clear_plan_state();
                }
                self.pending_workflow_plans.clear();
                let emp_sessions: Vec<SessionId> = self.employee_runs.keys().copied().collect();
                for emp_sid in emp_sessions {
                    let _ = self.cleanup_employee_run_on_session(emp_sid, "긴급 정지로 작업이 중단되었습니다.");
                }
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::UpdateRoutingPreferences { preferences } => {
                if !matches!(scope, OwnershipScope::Owner) {
                    return Err(err(ErrorCode::Unauthorized, "only the Mac owner can update routing preferences"));
                }
                let sanitized = sanitize_routing_preferences(preferences);
                if self.cfg.data_dir.is_dir() {
                    save_routing_preferences(&self.cfg.data_dir, &sanitized)
                        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
                }
                self.routing_preferences = sanitized;
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
            Command::RespondWorkflowPlan { session_id, plan_id, approve } => {
                self.require_session_access(scope, session_id)?;
                let Some(existing) = self.pending_workflow_plans.get(&plan_id) else {
                    return Err(err(ErrorCode::NotFound, "no pending workflow plan with that id"));
                };
                if existing.session_id != session_id {
                    return Err(err(ErrorCode::NotFound, "workflow plan does not belong to this session"));
                }
                if now_ms().saturating_sub(existing.created_at_ms) > PENDING_PLAN_TTL_MS {
                    self.pending_workflow_plans.remove(&plan_id);
                    if let Some(s) = self.sessions.get_mut(&session_id)
                        && s.active_plan_id.as_deref() == Some(plan_id.as_str())
                    {
                        s.clear_plan_state();
                    }
                    return Err(err(ErrorCode::InvalidState, "workflow plan expired; please re-submit the request"));
                }
                if approve && matches!(existing.execution, PendingPlanExecution::SingleSession { .. }) {
                    self.validate_session_ready_for_task(session_id)?;
                }
                let plan = self.pending_workflow_plans.remove(&plan_id).expect("checked");
                tracing::info!(
                    plan_id = %plan.plan_id,
                    steps = plan.steps.len(),
                    approved = approve,
                    "resolved pending auto workflow plan"
                );
                self.emit(
                    session_id,
                    None,
                    EventBody::WorkflowPlanResolved { plan_id: plan.plan_id.clone(), approved: approve },
                )
                .map_err(db)?;
                match (approve, plan.execution) {
                    (true, PendingPlanExecution::SingleSession { title, execution_tier, role_id, role_label }) => {
                        self.start_single_session_plan_execution(
                            session_id,
                            &title,
                            execution_tier,
                            role_id,
                            role_label,
                            None,
                        )
                        .await
                    }
                    (true, PendingPlanExecution::OfficeWorkflow { mut spec, representative_skill }) => {
                        spec.parent_session_id = Some(session_id);
                        let plan_owner = self.owner_of(session_id);
                        if representative_skill.is_some()
                            && matches!(scope, OwnershipScope::Owner)
                            && matches!(plan_owner, OwnershipScope::Owner)
                        {
                            spec.batch_approved = true;
                        }
                        pao_core::validate_workflow(&spec).map_err(|m| err(ErrorCode::BadRequest, m))?;
                        self.start_workflow_for(spec, plan_owner)
                    }
                    (false, execution) => {
                        if matches!(execution, PendingPlanExecution::SingleSession { .. })
                            && let Some(s) = self.sessions.get_mut(&session_id)
                        {
                            s.clear_plan_state();
                        }
                        self.emit(
                            session_id,
                            None,
                            EventBody::AgentMessage {
                                text: format!("작업 계획표({}) 실행을 취소했습니다.", plan.title),
                            },
                        )
                        .map_err(db)?;
                        Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
                    }
                }
            }
            cmd @ (Command::SaveOfficeRoom { .. }
            | Command::DeleteOfficeRoom { .. }
            | Command::CreateOfficeTask { .. }
            | Command::UpdateOfficeTaskStatus { .. }
            | Command::AddOfficeSubtask { .. }
            | Command::ToggleOfficeSubtask { .. }
            | Command::DeleteOfficeSubtask { .. }
            | Command::SaveOfficeSchedule { .. }
            | Command::DeleteOfficeSchedule { .. }
            | Command::RunOfficeScheduleNow { .. }
            | Command::ProposeEmployeeImprovement { .. }
            | Command::ApplyEmployeeImprovement { .. }
            | Command::RollbackEmployeeRevision { .. }
            | Command::DismissEmployeeImprovement { .. }
            | Command::RecordImpossibleEntry { .. }
            | Command::RerunImpossibleEntry { .. }
            | Command::RetireExperimentalEmployee { .. }) => self.handle_office_command(cmd, scope),
        }
    }

    pub(super) fn create_session_for(
        &mut self,
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
        scope: OwnershipScope,
    ) -> Res {
        self.create_session_with_meta(agent, model, workspace, scope, None, false, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn create_session_with_meta(
        &mut self,
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
        scope: OwnershipScope,
        parent_session_id: Option<SessionId>,
        hidden_from_sidebar: bool,
        office_room_id: Option<String>,
        role_id: Option<String>,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        validate_model(model.as_deref())?;
        let workspace = workspace
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| err(ErrorCode::BadRequest, "workspace must be an existing directory"))?;
        if is_forbidden_host_data_path(&workspace, &self.cfg.data_dir) {
            return Err(err(ErrorCode::BadRequest, "workspace cannot be inside the host data dir"));
        }
        let id = Uuid::now_v7();
        self.record_owner(id, scope);
        self.emit(
            id,
            None,
            EventBody::SessionCreated {
                agent,
                model,
                workspace,
                parent_session_id,
                hidden_from_sidebar,
                office_room_id,
            },
        )
        .map_err(db)?;
        if let Some(s) = self.sessions.get_mut(&id) {
            s.role_id = role_id;
        }
        Ok(Outcome::Ok { session_id: Some(id), task_id: None })
    }

    fn validate_session_ready_for_task(&mut self, session_id: SessionId) -> Result<(), Outcome> {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let (closed, current_task) = self
            .sessions
            .get(&session_id)
            .map(|s| (s.closed, s.current_task))
            .ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?;
        if closed {
            return Err(err(ErrorCode::InvalidState, "session is closed"));
        }
        if let Some(cur) = current_task {
            match &self.tasks[&cur].1 {
                TaskState::Interrupted => self.set_state(cur, TaskState::Cancelled).map_err(db)?,
                st if !st.is_terminal() => return Err(err(ErrorCode::InvalidState, "a task is still running")),
                _ => {}
            }
        }
        Ok(())
    }

    async fn handle_send_message(&mut self, session_id: SessionId, text: String, scope: &OwnershipScope) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        self.validate_session_ready_for_task(session_id)?;
        let task_id = Uuid::now_v7();

        let (
            profile_id,
            agent,
            current_model,
            requested_model,
            workspace,
            in_plan_mode,
            active_plan_id,
            plan_title,
            plan_execution_tier,
            plan_execution_role,
        ) = {
            let s = &self.sessions[&session_id];
            (
                s.profile_id.clone(),
                s.agent,
                s.model.clone(),
                s.requested_model.clone(),
                s.workspace.clone(),
                s.in_plan_mode,
                s.active_plan_id.clone(),
                s.plan_title.clone(),
                s.plan_execution_tier,
                s.plan_execution_role.clone(),
            )
        };

        let staged = attachments::stage_attachments_in_prompt(&text, &workspace, &self.cfg.data_dir);
        let text = staged.prompt;

        if self.employee_runs.contains_key(&session_id) {
            return self.resume_employee_run_with_user_reply(session_id, task_id, text, staged.staged_paths);
        }

        if let Some(plan_body) = parse_explicit_plan_command(&text) {
            if plan_body.is_empty() && !in_plan_mode {
                self.emit(session_id, Some(task_id), EventBody::TaskCreated { text }).map_err(db)?;
                self.set_state(task_id, TaskState::Running).map_err(db)?;
                self.emit(
                    session_id,
                    Some(task_id),
                    EventBody::AgentMessage {
                        text: "무엇을 계획할까요? `/plan <요청 내용>` 형태로 입력해 주세요.".into(),
                    },
                )
                .map_err(db)?;
                self.set_state(task_id, TaskState::Completed).map_err(db)?;
                return Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) });
            }
            if let Some(old_plan_id) = active_plan_id
                && self.pending_workflow_plans.remove(&old_plan_id).is_some()
            {
                self.emit(session_id, None, EventBody::WorkflowPlanResolved { plan_id: old_plan_id, approved: false })
                    .map_err(db)?;
            }
            if let Some(s) = self.sessions.get_mut(&session_id) {
                s.clear_plan_state();
            }
            self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;
            apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
            let target_request = if plan_body.is_empty() { text.as_str() } else { plan_body };
            return self
                .start_single_session_plan_turn(
                    session_id,
                    task_id,
                    &profile_id,
                    agent,
                    target_request,
                    current_model.as_deref(),
                    requested_model.as_deref(),
                )
                .await;
        }

        if in_plan_mode {
            if is_plan_cancel_message(&text) {
                self.emit(session_id, Some(task_id), EventBody::TaskCreated { text }).map_err(db)?;
                self.set_state(task_id, TaskState::Running).map_err(db)?;
                if let Some(pid) = active_plan_id
                    && self.pending_workflow_plans.remove(&pid).is_some()
                {
                    self.emit(session_id, None, EventBody::WorkflowPlanResolved { plan_id: pid, approved: false })
                        .map_err(db)?;
                }
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.clear_plan_state();
                }
                let title_label = plan_title.unwrap_or_else(|| "실행 계획".into());
                self.emit(
                    session_id,
                    Some(task_id),
                    EventBody::AgentMessage {
                        text: format!("작업 계획표({title_label}) 실행을 취소했습니다.")
                    },
                )
                .map_err(db)?;
                self.set_state(task_id, TaskState::Completed).map_err(db)?;
                return Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) });
            }
            if is_plan_approval_message(&text) {
                self.emit(session_id, Some(task_id), EventBody::TaskCreated { text }).map_err(db)?;
                if let Some(pid) = active_plan_id
                    && self.pending_workflow_plans.remove(&pid).is_some()
                {
                    self.emit(session_id, None, EventBody::WorkflowPlanResolved { plan_id: pid, approved: true })
                        .map_err(db)?;
                }
                let title_label = plan_title.unwrap_or_else(|| "실행 계획".into());
                let exec_tier = plan_execution_tier.unwrap_or(ModelTier::Balanced);
                let (exec_role_id, exec_role_label) =
                    plan_execution_role.unwrap_or_else(|| ("general".into(), "일반 실행".into()));
                return self
                    .start_single_session_plan_execution(
                        session_id,
                        &title_label,
                        exec_tier,
                        exec_role_id,
                        exec_role_label,
                        Some(task_id),
                    )
                    .await;
            }
            if let Some(pid) = active_plan_id.as_deref()
                && let Some(pending) = self.pending_workflow_plans.get_mut(pid)
            {
                pending.created_at_ms = now_ms();
            }
            self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;
            apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
            return self
                .start_single_session_plan_followup_turn(
                    session_id,
                    task_id,
                    &profile_id,
                    agent,
                    &text,
                    current_model.as_deref(),
                    requested_model.as_deref(),
                )
                .await;
        }

        let office_dispatch = if !prompt_explicitly_allows_skill_bypass(&text) && self.can_manage_office_scope(scope) {
            self.detect_office_dispatch_with_explicit(&text)
                .filter(|(_, _, explicit)| *explicit || (self.cfg.mcp.is_some() && agent != AgentKind::Mock))
                .map(|(room_id, rep_skill, _)| (room_id, rep_skill))
        } else {
            None
        };
        if let Some((room_id, rep_skill)) = office_dispatch {
            self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;
            apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);
            return self.handle_complex_auto_plan(
                session_id,
                task_id,
                &profile_id,
                agent,
                workspace,
                &text,
                scope,
                Some((room_id, rep_skill)),
            );
        }

        let is_auto = requested_model.as_deref().is_some_and(is_auto_model);
        if !is_auto {
            if let Some(s) = self.sessions.get_mut(&session_id) {
                s.active_fallback_queue.clear();
                s.active_prompt_text = None;
            }
            let resolved_model = current_model.unwrap_or_else(|| {
                self.providers.get(&profile_id).map(|p| p.default_model.clone()).unwrap_or_else(|| "default".into())
            });
            let attribution = RouteAttributionWire {
                role_id: "manual".into(),
                role_label: "수동 지정".into(),
                tier: "manual".into(),
                profile_id,
                model: resolved_model,
                mode: "manual".into(),
                activity: Some("응답 작성 중".into()),
                downgraded_from: None,
                cross_fallback_from: None,
            };
            return self.start_task_with_id(session_id, text, task_id, Some(attribution));
        }

        // Auto mode (`ORCH-07`, `ORCH-08`, `ORCH-09`, `ORCH-10`).
        self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;

        let classified = match pao_core::classify_task_locally(&text) {
            LocalTaskClassification::Resolved { role_id, role_label, tier, complexity, activity, .. } => {
                Some((role_id, role_label, tier, complexity, activity))
            }
            LocalTaskClassification::Ambiguous { fallback_role_id, fallback_role_label, fallback_tier, .. } => {
                if let Some(cat) = self.classify_via_fast_model(&profile_id, agent, &text).await {
                    match pao_core::route_from_fast_category(cat) {
                        Some(LocalTaskClassification::Resolved {
                            role_id,
                            role_label,
                            tier,
                            complexity,
                            activity,
                            ..
                        }) => Some((role_id, role_label, tier, complexity, activity)),
                        _ => None,
                    }
                } else if is_extremely_ambiguous(&text) {
                    None
                } else {
                    Some((
                        fallback_role_id,
                        fallback_role_label,
                        fallback_tier,
                        TaskComplexity::Standard,
                        "일반 작업 처리 중".into(),
                    ))
                }
            }
        };

        let Some((role_id, role_label, tier, complexity, activity)) = classified else {
            // `ORCH-05`: ask the user to clarify when intent is still ambiguous.
            self.set_state(task_id, TaskState::Running).map_err(db)?;
            self.emit(session_id, Some(task_id), EventBody::AgentMessage { text: clarification_message(&text) })
                .map_err(db)?;
            self.set_state(task_id, TaskState::Completed).map_err(db)?;
            return Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) });
        };

        apply_provider_approvals(&self.cfg.data_dir, &mut self.providers);

        if complexity == TaskComplexity::Complex {
            if self.routing_preferences.complex_plan_confirm {
                return self
                    .start_single_session_plan_turn(
                        session_id,
                        task_id,
                        &profile_id,
                        agent,
                        &text,
                        current_model.as_deref(),
                        requested_model.as_deref(),
                    )
                    .await;
            }
            let (exec_tier, exec_role_id, exec_role_label) = infer_execution_role_for_plan(&text);
            let title = make_plan_title(&text);
            return self
                .start_single_session_auto_turn(
                    session_id,
                    task_id,
                    &profile_id,
                    agent,
                    exec_tier,
                    exec_role_id,
                    exec_role_label,
                    format!("복합 요청 바로 실행 중 ({title})"),
                    text,
                )
                .await;
        }

        // Single-turn Auto routing (`Simple` / `Standard`, `ORCH-07`, `ORCH-09`).
        self.start_single_session_auto_turn(
            session_id,
            task_id,
            &profile_id,
            agent,
            tier,
            role_id,
            role_label,
            activity,
            text,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_single_session_auto_turn(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        profile_id: &str,
        agent: AgentKind,
        tier: ModelTier,
        role_id: String,
        role_label: String,
        activity: String,
        wire_prompt: String,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let mut queue: Vec<FallbackCandidate> = self
            .tier_fallback_candidates_for_profile(profile_id, agent, tier)
            .into_iter()
            .map(|(cand_tier, cand_model)| FallbackCandidate {
                profile_id: profile_id.to_string(),
                agent,
                tier: cand_tier,
                model: cand_model,
                role_id: role_id.clone(),
                role_label: role_label.clone(),
                activity: activity.clone(),
            })
            .collect();

        if self.routing_preferences.cross_platform_fallback
            && !self.routing_preferences.cross_platform_priority.is_empty()
        {
            let priority = self.routing_preferences.cross_platform_priority.clone();
            let connected = self.connected_profile_ids_for_fallback(&priority).await;
            let req = self.cross_fallback_selection_request(profile_id, &role_id, tier, None);
            let cross_models: Vec<FallbackCandidate> = self
                .providers
                .cross_platform_candidates(profile_id, &priority, &connected, &req)
                .into_iter()
                .flat_map(|cp| {
                    let cp_agent = agent_kind_for_profile(cp.runtime, cp.provider);
                    let cp_id = cp.id.clone();
                    let role_id_c = role_id.clone();
                    let role_label_c = role_label.clone();
                    let activity_c = activity.clone();
                    cp.tier_fallback_models(tier).into_iter().map(move |(cand_tier, cand_model)| FallbackCandidate {
                        profile_id: cp_id.clone(),
                        agent: cp_agent,
                        tier: cand_tier,
                        model: cand_model,
                        role_id: role_id_c.clone(),
                        role_label: role_label_c.clone(),
                        activity: activity_c.clone(),
                    })
                })
                .collect();
            queue.extend(cross_models);
        }

        if queue.is_empty() {
            let reason = format!("플랫폼 `{profile_id}`에서 사용 가능한 모델이 없습니다.");
            self.set_state(task_id, TaskState::Failed { reason: reason.clone() }).map_err(db)?;
            return Err(err(ErrorCode::AgentFailed, reason));
        }

        let primary = queue.remove(0);
        let switched_cross = primary.profile_id != profile_id;
        if switched_cross {
            let handoff_count = self.build_handoff_messages(session_id).len() as u32;
            if let Some(s) = self.sessions.get_mut(&session_id) {
                s.agent_handle = None;
            }
            self.emit(
                session_id,
                Some(task_id),
                EventBody::ProviderChanged {
                    profile_id: primary.profile_id.clone(),
                    agent: primary.agent,
                    model: Some(primary.model.clone()),
                    handoff_messages: handoff_count,
                },
            )
            .map_err(db)?;
            if let Some(s) = self.sessions.get_mut(&session_id) {
                s.requested_model = Some(AUTO_MODEL_ID.to_string());
                s.pending_handoff = handoff_count > 0;
            }
        } else if let Some(s) = self.sessions.get_mut(&session_id)
            && s.model.as_deref() != Some(primary.model.as_str())
        {
            s.model = Some(primary.model.clone());
            s.agent_handle = None;
        }
        if let Some(s) = self.sessions.get_mut(&session_id) {
            s.active_fallback_queue = queue;
            s.active_prompt_text = Some(wire_prompt.clone());
        }

        let attribution = RouteAttributionWire {
            role_id: primary.role_id,
            role_label: primary.role_label,
            tier: primary.tier.as_str().to_string(),
            profile_id: primary.profile_id,
            model: primary.model,
            mode: "auto".into(),
            activity: Some(if switched_cross {
                "타 플랫폼으로 맥락 이어받기 전환 중".into()
            } else {
                primary.activity
            }),
            downgraded_from: None,
            cross_fallback_from: switched_cross.then(|| profile_id.to_string()),
        };
        self.dispatch_existing_task_turn(session_id, task_id, wire_prompt, Some(attribution), true)
    }

    fn dispatch_existing_task_turn(
        &mut self,
        session_id: SessionId,
        task_id: TaskId,
        wire_prompt: String,
        route: Option<RouteAttributionWire>,
        clear_auto_on_err: bool,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        if let Some(attribution) = route {
            self.emit(session_id, Some(task_id), EventBody::RouteAssigned { attribution }).map_err(db)?;
        }
        self.refresh_skills();
        if let Err(e) = self.ensure_agent(session_id) {
            if clear_auto_on_err && let Some(s) = self.sessions.get_mut(&session_id) {
                s.active_fallback_queue.clear();
                s.active_prompt_text = None;
            }
            self.set_state(task_id, TaskState::Failed { reason: e.clone() }).map_err(db)?;
            return Err(err(ErrorCode::AgentFailed, e));
        }
        self.set_state(task_id, TaskState::Running).map_err(db)?;
        self.to_agent(session_id, AgentControl::Send(wire_prompt));
        Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) })
    }

    fn refresh_skills(&mut self) {
        if let Ok(r) = pao_skills::Registry::load(&self.cfg.data_dir) {
            self.skills = r;
        }
    }

    fn start_task_with_id(
        &mut self,
        session_id: SessionId,
        text: String,
        task_id: TaskId,
        route: Option<RouteAttributionWire>,
    ) -> Res {
        let probe = text.clone();
        self.start_task_with_id_and_probe(session_id, text, task_id, route, &probe)
    }

    fn start_task_with_id_and_probe(
        &mut self,
        session_id: SessionId,
        text: String,
        task_id: TaskId,
        route: Option<RouteAttributionWire>,
        _trusted_skill_probe: &str,
    ) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        self.validate_session_ready_for_task(session_id)?;
        self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;
        if let Some(attribution) = route {
            self.emit(session_id, Some(task_id), EventBody::RouteAssigned { attribution }).map_err(db)?;
        }
        self.refresh_skills();
        if let Err(e) = self.ensure_agent(session_id) {
            self.set_state(task_id, TaskState::Failed { reason: e.clone() }).map_err(db)?;
            return Err(err(ErrorCode::AgentFailed, e));
        }
        self.set_state(task_id, TaskState::Running).map_err(db)?;
        self.to_agent(session_id, AgentControl::Send(text));
        Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) })
    }

    /// Cancel = kill the agent process (deterministic; `interrupt` was not verified).
    fn cancel(&mut self, session_id: SessionId, task_id: TaskId) -> pao_store::Result<()> {
        if let Some(s) = self.sessions.get_mut(&session_id) {
            s.agent_handle = None;
            s.generation += 1;
            s.resume_token = None;
            s.pending_handoff = true;
            s.skill_tools = None;
            s.active_fallback_queue.clear();
            s.active_prompt_text = None;
            s.active_route = None;
            if s.active_plan_id.is_none() {
                s.clear_plan_state();
            }
        }
        self.abandon_pending(task_id)?;
        let _ = self.pause_employee_run_on_session(session_id, "사용자가 작업을 일시 중지했습니다.");
        self.set_state(task_id, TaskState::Cancelled)
    }

    fn abandon_pending(&mut self, task_id: TaskId) -> pao_store::Result<()> {
        let ids: Vec<ApprovalId> =
            self.pending.iter().filter(|(_, p)| p.req.task_id == task_id).map(|(id, _)| *id).collect();
        for id in ids {
            let p = self.pending.remove(&id).expect("listed");
            self.emit(
                p.session_id,
                Some(task_id),
                EventBody::ApprovalResolved { approval_id: id, resolution: Resolution::Abandoned },
            )?;
        }
        Ok(())
    }

    fn resolve(&mut self, approval_id: ApprovalId, allow: bool, resolution: Resolution) -> pao_store::Result<()> {
        let Some(p) = self.pending.remove(&approval_id) else { return Ok(()) };
        let (task_id, session_id) = (p.req.task_id, p.session_id);
        self.to_agent(
            session_id,
            AgentControl::Respond {
                native_id: p.native_id,
                allow,
                input: p.original_input.clone(),
                reason: if allow { String::new() } else { "The user did not approve this action.".into() },
            },
        );
        self.emit(session_id, Some(task_id), EventBody::ApprovalResolved { approval_id, resolution })?;
        // An approved workflow proposal runs on the host, not in the agent.
        if allow
            && p.req.tool == "mcp__pao__workflow_run"
            && let Ok(spec) = self.workflow_from_input(session_id, &p.original_input)
            && let Err(e) = self.start_workflow_for(spec, self.owner_of(session_id))
        {
            tracing::warn!("approved workflow did not start: {e:?}");
        }
        // Claude may have several tool requests open at once.
        let next = self.pending.values().find(|q| q.req.task_id == task_id).map(|q| q.req.approval_id);
        self.set_state(
            task_id,
            match next {
                Some(approval_id) => TaskState::WaitingForApproval { approval_id },
                None => TaskState::Running,
            },
        )
    }

    fn expire_approvals(&mut self) -> pao_store::Result<()> {
        let now = now_ms();
        let expired: Vec<ApprovalId> =
            self.pending.values().filter(|p| p.req.expires_at < now).map(|p| p.req.approval_id).collect();
        for id in expired {
            self.resolve(id, false, Resolution::Expired)?;
        }
        Ok(())
    }
}
