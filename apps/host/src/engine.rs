//! The single actor that owns all state. Every change is an event: appended to
//! SQLite, applied to the in-memory projection, then broadcast. Boot = replay.

use crate::memory_bridge::HostMemory;
use pao_agents::{
    AgentControl, AgentEvent, AgentHandle, ChatMessage, DataEgressPolicy, DirectApiConfig, ModelVerificationState,
    ProviderKind, ProviderRegistry, ProviderSelectionRequest, RuntimeKind, StartSpec,
};
use pao_core::{ApprovalError, Decision, PolicyCtx};
use pao_protocol::*;
use pao_store::{Store, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot};

mod workflow;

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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum OwnershipScope {
    Owner,
    Device { device_id: String, author_id: String },
}

impl OwnershipScope {
    pub(crate) fn device(device_id: impl Into<String>) -> Self {
        let id = device_id.into();
        Self::Device { author_id: id.clone(), device_id: id }
    }
}

type SessionOwners = Arc<RwLock<HashMap<SessionId, OwnershipScope>>>;

pub(crate) fn is_safe_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && !id.contains(['/', '\\', '\0'])
        && Path::new(id).components().count() == 1
}

pub(crate) fn device_id_from_workspace(path: &Path, data_dir: &Path) -> Option<String> {
    let canon_data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    for base in [data_dir, canon_data.as_path()] {
        let root = base.join("device-workspaces");
        let Ok(rel) = path.strip_prefix(&root) else { continue };
        let Some(Component::Normal(first)) = rel.components().next() else { continue };
        if let Some(s) = first.to_str().filter(|s| is_safe_device_id(s)) {
            return Some(s.to_string());
        }
    }
    None
}

pub(crate) fn is_forbidden_host_data_path(real: &Path, data_dir: &Path) -> bool {
    let canon_data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    let in_data = real.starts_with(data_dir) || real.starts_with(&canon_data);
    in_data && device_id_from_workspace(real, data_dir).is_none()
}

pub(crate) fn resolve_device_workspace(
    data_dir: &Path,
    device_id: &str,
    requested: &Path,
    strict_external: bool,
) -> Result<PathBuf, Outcome> {
    if !is_safe_device_id(device_id) {
        return Err(err(ErrorCode::Unauthorized, "invalid device identity"));
    }
    if requested.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err(ErrorCode::Unauthorized, "device workspace cannot traverse parent directories"));
    }
    let container = data_dir.join("device-workspaces");
    let raw_root = container.join(device_id);
    std::fs::create_dir_all(&raw_root).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&container, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&raw_root, std::fs::Permissions::from_mode(0o700));
    }
    let canon_root = raw_root.canonicalize().map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
    if requested.as_os_str().is_empty() || requested == Path::new(".") {
        return Ok(canon_root);
    }
    let rel = if requested.is_relative() {
        requested.to_path_buf()
    } else if let Ok(r) = requested.strip_prefix(&raw_root) {
        r.to_path_buf()
    } else if let Ok(r) = requested.strip_prefix(&canon_root) {
        r.to_path_buf()
    } else if !strict_external && requested.is_dir() {
        return Ok(canon_root);
    } else {
        return Err(err(
            ErrorCode::Unauthorized,
            "device sessions can only use workspaces under their assigned device-workspaces directory",
        ));
    };
    if rel.as_os_str().is_empty() {
        return Ok(canon_root);
    }
    let target = canon_root.join(&rel);
    if !pao_core::resolves_inside_dir(&target, &canon_root) {
        return Err(err(ErrorCode::Unauthorized, "device workspace escapes its assigned directory"));
    }
    std::fs::create_dir_all(&target).map_err(|e| err(ErrorCode::BadRequest, e.to_string()))?;
    let canon_target = target.canonicalize().map_err(|e| err(ErrorCode::BadRequest, e.to_string()))?;
    if !canon_target.is_dir() || !canon_target.starts_with(&canon_root) {
        return Err(err(ErrorCode::Unauthorized, "device workspace must resolve inside its assigned directory"));
    }
    Ok(canon_target)
}

fn is_owner_only_approval_tool(tool: &str) -> bool {
    matches!(tool, "Bash" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "mcp__pao__browser_login")
}

fn can_access_map(owners: &SessionOwners, scope: &OwnershipScope, session_id: SessionId) -> bool {
    match scope {
        OwnershipScope::Owner => true,
        OwnershipScope::Device { device_id, .. } => {
            let map = owners.read().unwrap_or_else(|e| e.into_inner());
            match map.get(&session_id) {
                Some(OwnershipScope::Device { device_id: id, .. }) => id == device_id,
                _ => false,
            }
        }
    }
}

enum Msg {
    Command { cmd_id: CommandId, cmd: Command, scope: OwnershipScope, reply: oneshot::Sender<Outcome> },
    Subscribe { after: u64, reply: oneshot::Sender<Subscription> },
    Agent { session_id: SessionId, generation: u64, ev: AgentEvent },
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
        can_access_map(&self.owners, scope, session_id)
    }

    /// Backlog and live stream are taken in one engine step: no gap, no overlap.
    pub async fn subscribe(&self, after: u64) -> Option<Subscription> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::Subscribe { after, reply });
        rx.await.ok()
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

struct Session {
    profile_id: String,
    agent: AgentKind,
    model: Option<String>,
    workspace: PathBuf,
    resume_token: Option<String>,
    agent_handle: Option<AgentHandle>,
    generation: u64,
    current_task: Option<TaskId>,
    /// "Approve for session" grants. Cleared when the agent process exits.
    allowed: HashSet<String>,
    /// Tools allowed by the skill active in the current turn.
    skill_tools: Option<Vec<String>>,
    /// True after a cross-provider switch so the next spawn receives prior conversation context (`ADR-028`).
    pending_handoff: bool,
    closed: bool,
}

struct Pending {
    req: ApprovalRequest,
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
    providers: ProviderRegistry,
    workflows: HashMap<WorkflowId, workflow::Run>,
    /// Last agent message per task (context handed to dependent workflow steps).
    last_message: HashMap<TaskId, String>,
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
            providers: load_provider_registry(&cfg_dir),
            workflows: HashMap::new(),
            last_message: HashMap::new(),
            task_cost: HashMap::new(),
            live,
            tx: tx.clone(),
        };
        for ev in e.store.events_after(0)? {
            e.apply(&ev);
        }
        e.recover()?;

        let ticker = tx.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_millis(200));
            while ticker.send(Msg::Tick).is_ok() {
                t.tick().await;
            }
        });
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if matches!(msg, Msg::Shutdown) {
                    break;
                }
                if let Err(e) = e.handle(msg) {
                    tracing::error!("engine: {e}");
                }
            }
        });
        Ok(EngineHandle { tx, owners, memory })
    }

    fn load_owners(data_dir: &Path) -> HashMap<SessionId, OwnershipScope> {
        let raw: HashMap<String, OwnershipScope> =
            pao_vault::read_json_or_default(&data_dir.join("session_owners.json")).unwrap_or_default();
        raw.into_iter().filter_map(|(k, v)| Uuid::parse_str(&k).ok().map(|id| (id, v))).collect()
    }

    pub(super) fn record_owner(&self, id: SessionId, scope: OwnershipScope) {
        let snapshot: HashMap<String, OwnershipScope> = {
            let mut map = self.owners.write().unwrap_or_else(|e| e.into_inner());
            map.insert(id, scope);
            map.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
        };
        if self.cfg.data_dir.is_dir() {
            let _ = pao_vault::write_json_atomic(&self.cfg.data_dir.join("session_owners.json"), &snapshot);
        }
    }

    pub(super) fn ensure_inferred_owner(&self, id: SessionId, workspace: &Path) {
        let mut map = self.owners.write().unwrap_or_else(|e| e.into_inner());
        map.entry(id).or_insert_with(|| {
            device_id_from_workspace(workspace, &self.cfg.data_dir)
                .map(OwnershipScope::device)
                .unwrap_or(OwnershipScope::Owner)
        });
    }

    pub(super) fn owner_of(&self, id: SessionId) -> OwnershipScope {
        self.owners.read().unwrap_or_else(|e| e.into_inner()).get(&id).cloned().unwrap_or(OwnershipScope::Owner)
    }

    fn has_access(&self, scope: &OwnershipScope, session_id: SessionId) -> bool {
        can_access_map(&self.owners, scope, session_id)
    }

    fn require_session_access(&self, scope: &OwnershipScope, session_id: SessionId) -> Result<(), Outcome> {
        if self.has_access(scope, session_id) {
            Ok(())
        } else {
            Err(err(ErrorCode::Unauthorized, "session belongs to another principal"))
        }
    }

    pub(super) fn workspace_matches_device(&self, workspace: &Path, device_id: &str) -> bool {
        if device_id_from_workspace(workspace, &self.cfg.data_dir).as_deref() == Some(device_id) {
            return true;
        }
        self.cfg
            .data_dir
            .parent()
            .and_then(|p| device_id_from_workspace(workspace, p))
            .is_some_and(|id| id == device_id)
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
            EventBody::SessionCreated { agent, model, workspace } => {
                self.ensure_inferred_owner(ev.session_id, workspace);
                self.sessions.insert(
                    ev.session_id,
                    Session {
                        profile_id: default_profile_for_agent(*agent).to_string(),
                        agent: *agent,
                        model: model.clone(),
                        workspace: workspace.clone(),
                        resume_token: None,
                        agent_handle: None,
                        generation: 0,
                        current_task: None,
                        allowed: HashSet::new(),
                        skill_tools: None,
                        pending_handoff: false,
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
            EventBody::AgentExited { .. } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.allowed.clear();
                }
            }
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
                }
            }
            EventBody::ProviderChanged { profile_id, agent, model, handoff_messages } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.profile_id = profile_id.clone();
                    s.agent = *agent;
                    s.model = model.clone();
                    s.resume_token = None;
                    s.allowed.clear();
                    s.skill_tools = None;
                    s.pending_handoff = *handoff_messages > 0;
                }
            }
            EventBody::AgentMessage { text } => {
                if let Some(t) = ev.task_id {
                    self.last_message.insert(t, text.clone());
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
        }
        Ok(())
    }

    fn handle(&mut self, msg: Msg) -> pao_store::Result<()> {
        match msg {
            Msg::Command { cmd_id, cmd, scope, reply } => {
                let outcome = match self.store.command_outcome(cmd_id)? {
                    Some(prev) => self.authorize_cached_outcome(&scope, prev),
                    None => {
                        let o = self.command_scoped(cmd, &scope).unwrap_or_else(|e| e);
                        self.store.save_command(cmd_id, &o)?;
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
            Msg::Agent { session_id, generation, ev } => {
                if self.sessions.get(&session_id).is_some_and(|s| s.generation == generation) {
                    self.agent_event(session_id, ev)?;
                }
            }
            Msg::Tick => {
                self.expire_approvals()?;
                self.workflow_timeouts()?;
            }
            Msg::Shutdown => {}
        }
        Ok(())
    }

    fn authorize_cached_outcome(&self, scope: &OwnershipScope, prev: Outcome) -> Outcome {
        if matches!(scope, OwnershipScope::Owner) {
            return prev;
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

    fn command_scoped(&mut self, cmd: Command, scope: &OwnershipScope) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        match cmd {
            Command::CreateSession { agent, model, workspace } => {
                let workspace = match scope {
                    OwnershipScope::Owner => workspace,
                    OwnershipScope::Device { device_id, .. } => {
                        resolve_device_workspace(&self.cfg.data_dir, device_id, &workspace, true)?
                    }
                };
                self.create_session_for(agent, model, workspace, scope.clone())
            }
            Command::SendMessage { session_id, text } => {
                self.require_session_access(scope, session_id)?;
                self.start_task(session_id, text)
            }
            Command::RunWorkflow { mut workflow } => {
                if let OwnershipScope::Device { device_id, .. } = scope {
                    workflow.workspace =
                        resolve_device_workspace(&self.cfg.data_dir, device_id, &workflow.workspace, true)?;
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
                if !matches!(scope, OwnershipScope::Owner)
                    && !matches!(response, ApprovalResponse::Reject { .. })
                    && is_owner_only_approval_tool(&p.req.tool)
                {
                    let msg = format!("only the Mac owner can approve {}", p.req.tool);
                    return Err(err(ErrorCode::Unauthorized, msg));
                }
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
                if matches!(response, ApprovalResponse::ApproveForSession) && pao_core::is_always_ask(&p.req.tool) {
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
                }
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
                    && let Some(entry) = profile.models.iter().find(|m| m.model_id == target)
                    && let ModelVerificationState::Failed { reason } = &entry.verification
                {
                    return Err(err(ErrorCode::BadRequest, format!("model `{target}` unavailable: {reason}")));
                }
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.model = model.clone();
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
                        requested_model: model.clone(),
                        estimated_tokens: 0,
                        estimated_usd: 0.0,
                        author_quota: None,
                    };
                    let chosen_model = profile.check_eligibility(&req).map_err(|reason| {
                        err(ErrorCode::BadRequest, format!("provider `{profile_id}` blocked by policy: {reason:?}"))
                    })?;
                    (agent_kind_for_profile(profile.runtime, profile.provider), Some(chosen_model))
                };
                let handoff_count = self.build_handoff_messages(session_id).len() as u32;
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.agent_handle = None;
                    s.resume_token = None;
                    s.allowed.clear();
                    s.skill_tools = None;
                    s.pending_handoff = handoff_count > 0;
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
                }
                Ok(Outcome::Ok { session_id: None, task_id: None })
            }
        }
    }

    pub(super) fn create_session_for(
        &mut self,
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
        scope: OwnershipScope,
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
        self.emit(id, None, EventBody::SessionCreated { agent, model, workspace }).map_err(db)?;
        Ok(Outcome::Ok { session_id: Some(id), task_id: None })
    }

    fn start_task(&mut self, session_id: SessionId, text: String) -> Res {
        self.start_task_with_id(session_id, text, Uuid::now_v7())
    }

    fn start_task_with_id(&mut self, session_id: SessionId, text: String, task_id: TaskId) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        let s = self.sessions.get(&session_id).ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?;
        if s.closed {
            return Err(err(ErrorCode::InvalidState, "session is closed"));
        }
        if let Some(cur) = s.current_task {
            match &self.tasks[&cur].1 {
                TaskState::Interrupted => self.set_state(cur, TaskState::Cancelled).map_err(db)?,
                st if !st.is_terminal() => return Err(err(ErrorCode::InvalidState, "a task is still running")),
                _ => {}
            }
        }
        self.emit(session_id, Some(task_id), EventBody::TaskCreated { text: text.clone() }).map_err(db)?;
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
            s.skill_tools = None;
        }
        self.abandon_pending(task_id)?;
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
        if resolution == Resolution::ApprovedForSession
            && let Some(s) = self.sessions.get_mut(&session_id)
        {
            s.allowed.insert(p.req.tool.clone());
        }
        self.to_agent(
            session_id,
            AgentControl::Respond {
                native_id: p.native_id,
                allow,
                input: p.req.input.clone(),
                reason: if allow { String::new() } else { "The user did not approve this action.".into() },
            },
        );
        self.emit(session_id, Some(task_id), EventBody::ApprovalResolved { approval_id, resolution })?;
        // An approved workflow proposal runs on the host, not in the agent.
        if allow
            && p.req.tool == "mcp__pao__workflow_run"
            && let Ok(spec) = self.workflow_from_input(session_id, &p.req.input)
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

    fn ensure_agent(&mut self, session_id: SessionId) -> Result<(), String> {
        let tx = self.tx.clone();
        let claude_bin = self.cfg.claude_bin.clone();
        let agy_bin = self.cfg.agy_bin.clone();
        let codex_bin = self.cfg.codex_bin.clone();
        // Pick up skills installed since boot; keep the old registry if the new one fails.
        match pao_skills::Registry::load(&self.cfg.data_dir) {
            Ok(r) => self.skills = r,
            Err(e) => tracing::warn!("skills: {e}"),
        }
        let skill_index = format!(
            "The host provides skills. Before a task that matches one, call mcp__pao__skill_load with its id \
             and follow it; while a skill is active the host only permits its allowed tools.\n{}",
            self.skills.index()
        );
        let mcp = self.cfg.mcp.clone().map(|(bin, ego)| pao_agents::McpServer {
            command: bin,
            args: vec!["mcp".into(), "--session".into(), session_id.to_string()],
            env: vec![
                ("PAO_HOME".into(), self.cfg.data_dir.display().to_string()),
                ("PAO_EGO_BIN".into(), ego.display().to_string()),
            ],
        });
        if self.sessions[&session_id].agent_handle.is_some() {
            return Ok(());
        }
        let workspace = self.sessions[&session_id].workspace.clone();
        let profile_id = self.sessions[&session_id].profile_id.clone();
        let needs_handoff = self.sessions[&session_id].pending_handoff;
        let api = self.resolve_direct_api_config(&profile_id);
        let handoff_messages =
            if needs_handoff || api.is_some() { self.build_handoff_messages(session_id) } else { vec![] };
        let deny_read = self.session_deny_read(&workspace);
        let mut system_parts = Vec::new();
        if self.cfg.mcp.is_some() {
            system_parts.push(skill_index);
        }
        if needs_handoff && api.is_none() && !handoff_messages.is_empty() {
            system_parts.push(format_handoff_prompt(&handoff_messages));
        }
        let append_system_prompt = (!system_parts.is_empty()).then(|| system_parts.join("\n\n"));
        let s = self.sessions.get_mut(&session_id).expect("checked by caller");
        s.pending_handoff = false;
        s.generation += 1;
        let generation = s.generation;
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let spec = StartSpec {
            kind: s.agent,
            model: s.model.clone(),
            workspace: s.workspace.clone(),
            resume_token: s.resume_token.clone(),
            claude_bin,
            agy_bin,
            codex_bin,
            deny_read,
            append_system_prompt,
            mcp,
            api,
            handoff_messages,
        };
        s.agent_handle = Some(pao_agents::start(spec, ev_tx).map_err(|e| format!("failed to start agent: {e}"))?);
        tokio::spawn(async move {
            while let Some(ev) = ev_rx.recv().await {
                if tx.send(Msg::Agent { session_id, generation, ev }).is_err() {
                    break;
                }
            }
        });
        Ok(())
    }

    fn session_deny_read(&self, workspace: &Path) -> Vec<PathBuf> {
        if device_id_from_workspace(workspace, &self.cfg.data_dir).is_none() {
            return vec![self.cfg.data_dir.clone()];
        }
        let mut deny = vec![PathBuf::from("~/Documents"), PathBuf::from("~/Desktop"), PathBuf::from("~/Downloads")];
        for name in [
            "token",
            "events.db",
            "events.db-wal",
            "events.db-shm",
            "memory.db",
            "memory.db-wal",
            "memory.db-shm",
            "vault.enc",
            "accounts.json",
            "devices.json",
            "pairing.json",
            "skills.lock.json",
            "session_owners.json",
            "device_accounts.json",
            PROVIDER_APPROVALS_FILE,
        ] {
            deny.push(self.cfg.data_dir.join(name));
        }
        if let Ok(entries) = std::fs::read_dir(&self.cfg.data_dir) {
            for entry in entries.flatten() {
                if entry.file_name() != "device-workspaces" {
                    deny.push(entry.path());
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(self.cfg.data_dir.join("device-workspaces")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.canonicalize().ok().as_deref() != Some(workspace) && path != workspace {
                    deny.push(path);
                }
            }
        }
        deny
    }

    fn to_agent(&self, session_id: SessionId, ctrl: AgentControl) {
        if let Some(h) = self.sessions.get(&session_id).and_then(|s| s.agent_handle.as_ref()) {
            let _ = h.control.send(ctrl);
        }
    }

    /// The session's task, if it is still live.
    fn live_task(&self, session_id: SessionId) -> Option<TaskId> {
        let t = self.sessions.get(&session_id)?.current_task?;
        (!self.tasks[&t].1.is_terminal()).then_some(t)
    }

    fn agent_event(&mut self, session_id: SessionId, ev: AgentEvent) -> pao_store::Result<()> {
        let task = self.live_task(session_id);
        match ev {
            AgentEvent::Attached { resume_token } => {
                if resume_token.is_some() && resume_token != self.sessions[&session_id].resume_token {
                    self.emit(session_id, None, EventBody::AgentAttached { resume_token })?;
                }
            }
            AgentEvent::TextDelta(text) => {
                if let Some(task_id) = task {
                    let _ = self.live.send(HostMsg::Delta { session_id, task_id, text });
                }
            }
            AgentEvent::Message(text) => self.emit(session_id, task, EventBody::AgentMessage { text })?,
            AgentEvent::ToolStarted { call_id, name, input } => {
                self.emit(session_id, task, EventBody::ToolStarted { call_id, name, input })?
            }
            AgentEvent::ToolFinished { call_id, ok, output } => {
                self.emit(session_id, task, EventBody::ToolFinished { call_id, ok, output })?
            }
            AgentEvent::ApprovalRequested { native_id, tool, input } => {
                self.on_approval_request(session_id, task, native_id, tool, input)?
            }
            AgentEvent::Usage { input_tokens, output_tokens, cost_usd } => {
                if let (Some(t), Some(c)) = (task, cost_usd) {
                    self.workflow_cost(t, c)?;
                    let spent = *self.task_cost.entry(t).and_modify(|x| *x += c).or_insert(c);
                    if let Some(budget) = self.cfg.task_budget_usd.filter(|b| spent > *b) {
                        if let Some(s) = self.sessions.get_mut(&session_id) {
                            s.agent_handle = None; // stop spending now; the session resumes on the next message
                        }
                        self.abandon_pending(t)?;
                        self.set_state(
                            t,
                            TaskState::Failed { reason: format!("비용 상한 ${budget} 초과 (${spent:.4})") },
                        )?;
                    }
                }
                self.emit(session_id, task, EventBody::Usage { input_tokens, output_tokens, cost_usd })?
            }
            AgentEvent::TurnEnded { ok, error } => {
                let (profile_id, model_id) = self
                    .sessions
                    .get_mut(&session_id)
                    .map(|s| {
                        s.skill_tools = None;
                        (s.profile_id.clone(), s.model.clone())
                    })
                    .unwrap_or_default();
                if profile_id != "mock"
                    && let Some(m) = model_id
                {
                    let outcome = if ok { Ok(()) } else { Err(error.clone().unwrap_or_default()) };
                    let _ = self.providers.record_model_turn_result(&profile_id, &m, outcome);
                }
                if let Some(t) = task {
                    self.abandon_pending(t)?;
                    let state =
                        if ok { TaskState::Completed } else { TaskState::Failed { reason: error.unwrap_or_default() } };
                    self.set_state(t, state)?;
                }
            }
            AgentEvent::Exited { code } => {
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.agent_handle = None;
                    s.skill_tools = None;
                }
                if let Some(t) = task {
                    self.abandon_pending(t)?;
                    self.set_state(t, TaskState::Interrupted)?;
                }
                self.emit(session_id, None, EventBody::AgentExited { code })?;
            }
        }
        Ok(())
    }

    fn on_approval_request(
        &mut self,
        session_id: SessionId,
        task: Option<TaskId>,
        native_id: String,
        tool: String,
        input: Value,
    ) -> pao_store::Result<()> {
        let deny = |reason: String| AgentControl::Respond {
            native_id: native_id.clone(),
            allow: false,
            input: input.clone(),
            reason,
        };
        let Some(task_id) = task else {
            self.to_agent(session_id, deny("No active task.".into()));
            return Ok(());
        };
        if tool == "mcp__pao__workflow_run"
            && let Err(e) = self.workflow_from_input(session_id, &input)
        {
            self.to_agent(session_id, deny(format!("Invalid workflow: {e}")));
            return self.emit(session_id, Some(task_id), EventBody::PolicyDecision { tool, allowed: false, reason: e });
        }
        let decision = {
            let s = &self.sessions[&session_id];
            pao_core::evaluate(
                &tool,
                &input,
                &PolicyCtx {
                    host_data_dir: &self.cfg.data_dir,
                    workspace: &s.workspace,
                    session_allowed: &s.allowed,
                    skill_tools: s.skill_tools.as_deref(),
                },
            )
        };
        let (allowed, reason) = match decision {
            Decision::Allow(r) => (true, r),
            Decision::Deny(r) => (false, r),
            Decision::Ask(risk) => {
                let approval_id = Uuid::now_v7();
                let req = ApprovalRequest {
                    approval_id,
                    task_id,
                    action_hash: pao_core::action_hash(approval_id, task_id, &tool, &input),
                    tool,
                    input,
                    risk,
                    expires_at: now_ms() + self.cfg.approval_ttl_ms,
                };
                self.pending.insert(approval_id, Pending { req: req.clone(), session_id, native_id });
                self.emit(session_id, Some(task_id), EventBody::ApprovalRequested(req))?;
                if self.tasks[&task_id].1 == TaskState::Running {
                    self.set_state(task_id, TaskState::WaitingForApproval { approval_id })?;
                }
                return Ok(());
            }
        };
        let skill = (allowed && tool == "mcp__pao__skill_load")
            .then(|| input["id"].as_str().map(str::to_string))
            .flatten()
            .and_then(|id| {
                let version = self.skills.skills.get(&id)?.manifest.version.clone();
                Some((id.clone(), version, self.skills.allowed_tools(&id).ok()?))
            });
        self.to_agent(
            session_id,
            AgentControl::Respond {
                native_id,
                allow: allowed,
                input,
                reason: format!("Blocked by host policy: {reason}"),
            },
        );
        self.emit(session_id, Some(task_id), EventBody::PolicyDecision { tool, allowed, reason })?;
        if let Some((skill_id, version, allowed_tools)) = skill {
            if let Some(s) = self.sessions.get_mut(&session_id) {
                s.skill_tools = Some(allowed_tools.clone());
            }
            self.emit(session_id, Some(task_id), EventBody::SkillActivated { skill_id, version, allowed_tools })?;
        }
        Ok(())
    }

    /// Collects recent user/assistant turns from `events.db` for cross-provider handoff (`ADR-028`).
    fn build_handoff_messages(&self, session_id: SessionId) -> Vec<ChatMessage> {
        const MAX_MESSAGES: usize = 16;
        const MAX_CHARS: usize = 12_000;
        let Ok(events) = self.store.events_after(0) else {
            return Vec::new();
        };
        let mut raw = Vec::new();
        for ev in events {
            if ev.session_id != session_id {
                continue;
            }
            match ev.body {
                EventBody::TaskCreated { text } => raw.push(ChatMessage { role: "user".into(), content: text }),
                EventBody::AgentMessage { text } => raw.push(ChatMessage { role: "assistant".into(), content: text }),
                _ => {}
            }
        }
        let mut out = Vec::new();
        let mut total_chars = 0usize;
        for msg in raw.into_iter().rev().take(MAX_MESSAGES) {
            let len = msg.content.chars().count();
            if total_chars + len > MAX_CHARS && !out.is_empty() {
                break;
            }
            total_chars += len;
            out.push(msg);
        }
        out.reverse();
        out
    }

    fn resolve_direct_api_config(&self, profile_id: &str) -> Option<DirectApiConfig> {
        let profile = self.providers.get(profile_id)?;
        if !profile.runtime.is_api() {
            return None;
        }
        let endpoint = profile.binary_or_endpoint.clone()?;
        let api_key = profile
            .credential_ref
            .as_deref()
            .and_then(|cred_ref| {
                let account = cred_ref.strip_prefix("keychain:").unwrap_or(cred_ref);
                pao_vault::get_secret(&self.cfg.data_dir, account).ok().filter(|v| !v.trim().is_empty())
            })
            .or_else(|| {
                let env_key = match profile.provider {
                    ProviderKind::Anthropic => "ANTHROPIC_API_KEY",
                    ProviderKind::OpenAI => "OPENAI_API_KEY",
                    ProviderKind::Google => "GOOGLE_API_KEY",
                    ProviderKind::Local => return None,
                };
                std::env::var(env_key).ok().filter(|v| !v.trim().is_empty())
            });
        Some(DirectApiConfig { provider: profile.provider, endpoint, api_key })
    }
}

fn default_profile_for_agent(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude-cli",
        AgentKind::Agy => "agy-cli",
        AgentKind::Codex => "codex-cli",
        AgentKind::Mock => "mock",
    }
}

fn agent_kind_for_profile(runtime: RuntimeKind, provider: ProviderKind) -> AgentKind {
    match runtime {
        RuntimeKind::ClaudeCli => AgentKind::Claude,
        RuntimeKind::AgyCli | RuntimeKind::GeminiCli => AgentKind::Agy,
        RuntimeKind::CodexCli | RuntimeKind::OpenCodeCli => AgentKind::Codex,
        RuntimeKind::DirectApi | RuntimeKind::LocalApi => match provider {
            ProviderKind::Anthropic => AgentKind::Claude,
            ProviderKind::Google => AgentKind::Agy,
            ProviderKind::OpenAI | ProviderKind::Local => AgentKind::Codex,
        },
    }
}

fn format_handoff_prompt(messages: &[ChatMessage]) -> String {
    let mut buf = String::from("[Context Handoff — prior turns in this session]\n");
    for m in messages {
        let speaker = if m.role == "assistant" { "Assistant" } else { "User" };
        buf.push_str(&format!("{speaker}: {}\n", m.content));
    }
    buf
}

pub const PROVIDER_APPROVALS_FILE: &str = "provider_approvals.json";

#[derive(Default, serde::Deserialize)]
struct ProviderApprovalsFile {
    #[serde(default)]
    approved_profiles: Vec<String>,
}

/// Applies explicit Owner approvals from `<data_dir>/provider_approvals.json` onto `reg`.
pub fn apply_provider_approvals(data_dir: &Path, reg: &mut ProviderRegistry) {
    let path = data_dir.join(PROVIDER_APPROVALS_FILE);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    match serde_json::from_str::<ProviderApprovalsFile>(&raw) {
        Ok(file) => {
            for profile_id in file.approved_profiles {
                if let Err(err) = reg.approve_profile(profile_id.trim()) {
                    tracing::warn!(%profile_id, %err, "ignoring invalid entry in {}", path.display());
                }
            }
        }
        Err(err) => {
            tracing::warn!(%err, "failed to parse {}; falling back to fail-closed defaults", path.display());
        }
    }
}

/// Loads `ProviderRegistry::with_defaults()` and applies explicit Owner approvals from
/// `<data_dir>/provider_approvals.json` (fail-closed when the file does not exist).
pub fn load_provider_registry(data_dir: &Path) -> ProviderRegistry {
    let mut reg = ProviderRegistry::with_defaults();
    apply_provider_approvals(data_dir, &mut reg);
    reg
}

fn validate_model(model: Option<&str>) -> Result<(), Outcome> {
    if model.is_some_and(|m| !pao_core::is_valid_model_name(m)) {
        return Err(err(ErrorCode::BadRequest, "invalid model name"));
    }
    Ok(())
}

#[cfg(test)]
mod provider_approval_tests {
    use super::*;

    #[test]
    fn load_provider_registry_respects_owner_approvals_file_and_defaults_fail_closed() {
        let dir = std::env::temp_dir().join(format!("pao-provider-approvals-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let req = ProviderSelectionRequest {
            role_id: "chat".into(),
            allows_side_effects: false,
            requires_tools: false,
            requires_vision: false,
            requires_structured_output: false,
            requires_strict_hard_cap: false,
            data_egress_policy: DataEgressPolicy::AnyCloud,
            approved_providers: None,
            preferred_profile_id: None,
            requested_model: None,
            estimated_tokens: 0,
            estimated_usd: 0.0,
            author_quota: None,
        };

        let default_reg = load_provider_registry(&dir);
        for id in ["agy-cli", "codex-cli", "gemini-cli", "opencode-cli"] {
            assert!(default_reg.check_profile(id, &req).is_err(), "{id} must default to fail-closed");
        }

        std::fs::write(
            dir.join(PROVIDER_APPROVALS_FILE),
            r#"{"approved_profiles":["agy-cli","codex-cli","gemini-cli","opencode-cli"]}"#,
        )
        .expect("write approvals file");

        let approved_reg = load_provider_registry(&dir);
        for id in ["agy-cli", "codex-cli", "gemini-cli", "opencode-cli"] {
            assert!(approved_reg.check_profile(id, &req).is_ok(), "{id} must be approved via owner file");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
