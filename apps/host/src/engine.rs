//! The single actor that owns all state. Every change is an event: appended to
//! SQLite, applied to the in-memory projection, then broadcast. Boot = replay.

use pao_agents::{AgentControl, AgentEvent, AgentHandle, StartSpec};
use pao_core::{ApprovalError, Decision, PolicyCtx};
use pao_protocol::*;
use pao_store::{Store, now_ms};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot};

mod workflow;

#[derive(Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub claude_bin: PathBuf,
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
            approval_ttl_ms: 10 * 60 * 1000,
            mcp: None,
            task_budget_usd: None,
        }
    }
}

enum Msg {
    Command { cmd_id: CommandId, cmd: Command, reply: oneshot::Sender<Outcome> },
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
}

impl EngineHandle {
    pub async fn command(&self, cmd_id: CommandId, cmd: Command) -> Outcome {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::Command { cmd_id, cmd, reply });
        rx.await.unwrap_or_else(|_| err(ErrorCode::Internal, "engine stopped"))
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
    sessions: HashMap<SessionId, Session>,
    tasks: HashMap<TaskId, (SessionId, TaskState)>,
    pending: HashMap<ApprovalId, Pending>,
    skills: pao_skills::Registry,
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
    /// Replays the log, marks work that was in flight as interrupted, starts the actor.
    pub fn spawn(cfg: Config, store: Store) -> pao_store::Result<EngineHandle> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (live, _) = broadcast::channel(4096);
        let cfg_dir = cfg.data_dir.clone();
        let mut e = Engine {
            cfg,
            store,
            sessions: HashMap::new(),
            tasks: HashMap::new(),
            pending: HashMap::new(),
            skills: pao_skills::Registry::load(&cfg_dir).map_err(pao_store::Error::InvalidParameterName)?,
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
        Ok(EngineHandle { tx })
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
                self.sessions.insert(
                    ev.session_id,
                    Session {
                        agent: *agent,
                        model: model.clone(),
                        workspace: workspace.clone(),
                        resume_token: None,
                        agent_handle: None,
                        generation: 0,
                        current_task: None,
                        allowed: HashSet::new(),
                        skill_tools: None,
                        closed: false,
                    },
                );
            }
            EventBody::AgentAttached { resume_token: Some(t) } => {
                if let Some(s) = self.sessions.get_mut(&ev.session_id) {
                    s.resume_token = Some(t.clone());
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
            EventBody::AgentMessage { text } => {
                if let Some(t) = ev.task_id {
                    self.last_message.insert(t, text.clone());
                }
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
            Msg::Command { cmd_id, cmd, reply } => {
                let outcome = match self.store.command_outcome(cmd_id)? {
                    Some(prev) => prev,
                    None => {
                        let o = self.command(cmd).unwrap_or_else(|e| e);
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

    fn command(&mut self, cmd: Command) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        match cmd {
            Command::CreateSession { agent, model, workspace } => self.create_session(agent, model, workspace),
            Command::SendMessage { session_id, text } => self.start_task(session_id, text),
            Command::RunWorkflow { workflow } => self.start_workflow(workflow),
            Command::CancelWorkflow { workflow_id } => {
                if !self.workflows.get(&workflow_id).is_some_and(|w| !w.finished) {
                    return Err(err(ErrorCode::NotFound, "no running workflow with that id"));
                }
                self.cancel_workflow(workflow_id, "cancelled by user").map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(workflow_id), task_id: None })
            }
            Command::RespondApproval { approval_id, action_hash, response } => {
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
                let (session_id, state) =
                    self.tasks.get(&task_id).cloned().ok_or_else(|| err(ErrorCode::NotFound, "no such task"))?;
                if state.is_terminal() {
                    return Err(err(ErrorCode::InvalidState, "task already finished"));
                }
                self.cancel(session_id, task_id).map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) })
            }
            Command::CloseSession { session_id } => {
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
                validate_model(model.as_deref())?;
                let s =
                    self.sessions.get_mut(&session_id).ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?;
                s.model = model.clone();
                self.emit(session_id, None, EventBody::ModelChanged { model }).map_err(db)?;
                Ok(Outcome::Ok { session_id: Some(session_id), task_id: None })
            }
            Command::DeleteArtifact { session_id, path } => {
                let s = self.sessions.get(&session_id).ok_or_else(|| err(ErrorCode::NotFound, "no such session"))?;
                let full = if path.is_absolute() { path.clone() } else { s.workspace.join(&path) };
                // Resolve symlinks and `..` first; then it must be a plain file inside the
                // workspace and outside the host data dir (same rule as the artifact viewer).
                let real =
                    full.canonicalize().map_err(|e| err(ErrorCode::NotFound, format!("{}: {e}", full.display())))?;
                if !real.starts_with(&s.workspace) || real.starts_with(&self.cfg.data_dir) {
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

    fn create_session(&mut self, agent: AgentKind, model: Option<String>, workspace: PathBuf) -> Res {
        let db = |e: pao_store::Error| err(ErrorCode::Internal, e.to_string());
        validate_model(model.as_deref())?;
        let workspace = workspace
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| err(ErrorCode::BadRequest, "workspace must be an existing directory"))?;
        if workspace.starts_with(&self.cfg.data_dir) {
            return Err(err(ErrorCode::BadRequest, "workspace cannot be inside the host data dir"));
        }
        let id = Uuid::now_v7();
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
            && let Err(e) = self.start_workflow(spec)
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
        let s = self.sessions.get_mut(&session_id).expect("checked by caller");
        if s.agent_handle.is_some() {
            return Ok(());
        }
        s.generation += 1;
        let generation = s.generation;
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let spec = StartSpec {
            kind: s.agent,
            model: s.model.clone(),
            workspace: s.workspace.clone(),
            resume_token: s.resume_token.clone(),
            claude_bin,
            deny_read: vec![self.cfg.data_dir.clone()],
            append_system_prompt: self.cfg.mcp.is_some().then_some(skill_index),
            mcp,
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
                if let Some(s) = self.sessions.get_mut(&session_id) {
                    s.skill_tools = None;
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
}

fn validate_model(model: Option<&str>) -> Result<(), Outcome> {
    if model.is_some_and(|m| !pao_core::is_valid_model_name(m)) {
        return Err(err(ErrorCode::BadRequest, "invalid model name"));
    }
    Ok(())
}
