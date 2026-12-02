//! Explicit Application Facade & Headless ViewModel (ADR-025).
//!
//! Decouples all client capabilities (sessions, messaging, approvals, workflows,
//! model selection, artifacts, admin queries) from any concrete UI framework or
//! visual design. When the UI design is replaced or ported, only the renderer
//! changes: it renders `AppSnapshot` and dispatches `AppIntent`.
//!
//! Patterns applied:
//! - Explicit Facade (`AppFacade`): single boundary for every user-facing feature.
//! - Port / Adapter (`CommandTransport`): abstracts `Connection` for zero-IO tests.
//! - Headless ViewModel (`AppSnapshot` + `AppIntent`): unidirectional, UI-agnostic state.

use crate::{Admin, ClientEvent, Connection, Item, Session, State, WorkflowView};
use pao_protocol::*;
use std::fmt;
use std::path::PathBuf;

/// Port abstracting command/query transport to the Host.
pub trait CommandTransport {
    fn send_command(&self, cmd: Command) -> CommandId;
    fn send_query(&self, query: Query) -> Uuid;
}

impl CommandTransport for Connection {
    fn send_command(&self, cmd: Command) -> CommandId {
        self.send(cmd)
    }

    fn send_query(&self, query: Query) -> Uuid {
        self.query(query)
    }
}

/// Design-agnostic top-level navigation section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSection {
    Chat,
    Artifacts,
    Workflows,
    Admin,
}

/// Unidirectional user intents accepted by `AppFacade`.
#[derive(Debug, Clone, PartialEq)]
pub enum AppIntent {
    SelectSection(AppSection),
    SelectSession(SessionId),
    CreateSession { agent: AgentKind, model: Option<String>, workspace: PathBuf },
    CloseSession(SessionId),
    SendMessage { text: String },
    SetModel { model: Option<String> },
    RespondApproval { approval_id: ApprovalId, action_hash: String, response: ApprovalResponse },
    CancelActiveTask,
    EmergencyStop,
    RunWorkflow(WorkflowSpec),
    CancelWorkflow(WorkflowId),
    RefreshAdmin(AdminResource),
    ReadArtifact { session_id: SessionId, path: PathBuf },
    DeleteArtifact { session_id: SessionId, path: PathBuf },
    CreateInvite,
    RevokeDevice(String),
    SaveAccount { account: AccountInfo, username: String, password: Option<String> },
    DeleteAccount(String),
    InstallSkill(PathBuf),
    SetSkillEnabled { id: String, enabled: bool },
}

/// Admin data slices refreshed through the facade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminResource {
    Devices,
    Skills,
    Accounts,
    Stats,
}

/// Structured outcome of dispatching an `AppIntent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchAck {
    /// Local UI state changed; no network call needed.
    LocalStateChanged,
    /// Host command queued with idempotent `CommandId`.
    CommandSent(CommandId),
    /// Host read/admin query sent with `Uuid`.
    QuerySent(Uuid),
}

/// Explicit errors surfaced to any UI without leaking protocol internals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FacadeError {
    Disconnected,
    OfflineApprovalForbidden,
    NoActiveSession,
    EmptyMessage,
    NoRunningTask,
}

impl fmt::Display for FacadeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected => write!(f, "host connection is not available"),
            Self::OfflineApprovalForbidden => write!(f, "approvals cannot be queued while offline"),
            Self::NoActiveSession => write!(f, "no session is currently selected"),
            Self::EmptyMessage => write!(f, "message text cannot be empty"),
            Self::NoRunningTask => write!(f, "active session has no running task to cancel"),
        }
    }
}

impl std::error::Error for FacadeError {}

/// Lightweight summary of a session for sidebars/lists (design-agnostic).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummaryVm {
    pub id: SessionId,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub workspace: PathBuf,
    pub busy: bool,
    pub pending_approvals: usize,
    pub cost_usd: f64,
    pub artifact_count: usize,
}

impl From<&Session> for SessionSummaryVm {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id,
            agent: s.agent,
            model: s.model.clone(),
            workspace: s.workspace.clone(),
            busy: s.busy(),
            pending_approvals: s.pending_approvals().count(),
            cost_usd: s.cost_usd,
            artifact_count: s.artifacts.len(),
        }
    }
}

/// Active session detail projection consumed by chat views.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSessionVm {
    pub summary: SessionSummaryVm,
    pub items: Vec<Item>,
    pub streaming: String,
    pub task: Option<(TaskId, TaskState)>,
    pub artifacts: Vec<PathBuf>,
}

/// Approval inbox entry decoupled from session internals.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalCardVm {
    pub session_id: SessionId,
    pub request: ApprovalRequest,
}

/// Immutable, framework-agnostic ViewModel snapshot rendered by any UI.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSnapshot {
    pub connected: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub section: AppSection,
    pub sessions: Vec<SessionSummaryVm>,
    pub active_session: Option<ActiveSessionVm>,
    pub pending_approvals: Vec<ApprovalCardVm>,
    pub workflows: Vec<WorkflowView>,
}

/// Explicit Facade owning `State` + `CommandTransport` + navigation selection.
pub struct AppFacade<T: CommandTransport = Connection> {
    transport: Option<T>,
    state: State,
    selected_session: Option<SessionId>,
    pending_create: Option<CommandId>,
    section: AppSection,
}

impl<T: CommandTransport> AppFacade<T> {
    pub fn new(transport: Option<T>) -> Self {
        Self {
            transport,
            state: State::default(),
            selected_session: None,
            pending_create: None,
            section: AppSection::Chat,
        }
    }

    /// Attaches or replaces the transport (e.g. after mobile onboarding).
    pub fn attach_transport(&mut self, transport: T) {
        self.transport = Some(transport);
    }

    /// Applies an incoming host/connection event and keeps selection consistent.
    pub fn on_event(&mut self, event: &ClientEvent) {
        if let ClientEvent::Host(HostMsg::CommandResult { cmd_id, outcome: Outcome::Ok { session_id: Some(sid), .. } }) =
            event
            && self.pending_create == Some(*cmd_id)
        {
            self.selected_session = Some(*sid);
            self.pending_create = None;
        }

        self.state.apply(event);

        // Keep selection valid after replay or CloseSession.
        if let Some(sel) = self.selected_session
            && self.state.session(sel).is_none()
        {
            self.selected_session = self.state.sessions.last().map(|s| s.id);
        }
        if self.selected_session.is_none() {
            self.selected_session = self.state.sessions.last().map(|s| s.id);
        }
    }

    /// Single explicit command/query entry point for all UI actions.
    pub fn dispatch(&mut self, intent: AppIntent) -> Result<DispatchAck, FacadeError> {
        match intent {
            AppIntent::SelectSection(section) => {
                self.section = section;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SelectSession(id) => {
                if self.state.session(id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                self.selected_session = Some(id);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::CreateSession { agent, model, workspace } => {
                let id = self.send_cmd(Command::CreateSession { agent, model, workspace })?;
                self.pending_create = Some(id);
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CloseSession(session_id) => {
                let id = self.send_cmd(Command::CloseSession { session_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SendMessage { text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err(FacadeError::EmptyMessage);
                }
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::SendMessage { session_id, text: trimmed.to_string() })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SetModel { model } => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::SetModel { session_id, model })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RespondApproval { approval_id, action_hash, response } => {
                if !self.state.connected {
                    return Err(FacadeError::OfflineApprovalForbidden);
                }
                let id = self.send_cmd(Command::RespondApproval { approval_id, action_hash, response })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CancelActiveTask => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let task_id = self
                    .state
                    .session(session_id)
                    .filter(|s| s.busy())
                    .and_then(|s| s.task.as_ref().map(|(tid, _)| *tid))
                    .ok_or(FacadeError::NoRunningTask)?;
                let id = self.send_cmd(Command::Cancel { task_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::EmergencyStop => {
                let id = self.send_cmd(Command::EmergencyStop)?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RunWorkflow(workflow) => {
                let id = self.send_cmd(Command::RunWorkflow { workflow })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CancelWorkflow(workflow_id) => {
                let id = self.send_cmd(Command::CancelWorkflow { workflow_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RefreshAdmin(resource) => {
                let q = match resource {
                    AdminResource::Devices => Query::Devices,
                    AdminResource::Skills => Query::Skills,
                    AdminResource::Accounts => Query::Accounts,
                    AdminResource::Stats => Query::Stats,
                };
                Ok(DispatchAck::QuerySent(self.send_query(q)?))
            }
            AppIntent::ReadArtifact { session_id, path } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::ReadArtifact { session_id, path })?))
            }
            AppIntent::DeleteArtifact { session_id, path } => {
                let id = self.send_cmd(Command::DeleteArtifact { session_id, path })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CreateInvite => Ok(DispatchAck::QuerySent(self.send_query(Query::CreateInvite)?)),
            AppIntent::RevokeDevice(id) => Ok(DispatchAck::QuerySent(self.send_query(Query::RevokeDevice { id })?)),
            AppIntent::SaveAccount { account, username, password } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SaveAccount { account, username, password })?))
            }
            AppIntent::DeleteAccount(id) => Ok(DispatchAck::QuerySent(self.send_query(Query::DeleteAccount { id })?)),
            AppIntent::InstallSkill(path) => Ok(DispatchAck::QuerySent(self.send_query(Query::InstallSkill { path })?)),
            AppIntent::SetSkillEnabled { id, enabled } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SetSkillEnabled { id, enabled })?))
            }
        }
    }

    /// Produces an immutable ViewModel snapshot for the presentation layer.
    pub fn snapshot(&self) -> AppSnapshot {
        let sessions: Vec<SessionSummaryVm> = self.state.sessions.iter().map(SessionSummaryVm::from).collect();

        let active_session = self.selected_session.and_then(|id| self.state.session(id)).map(|s| ActiveSessionVm {
            summary: SessionSummaryVm::from(s),
            items: s.items.clone(),
            streaming: s.streaming.clone(),
            task: s.task.clone(),
            artifacts: s.artifacts.clone(),
        });

        let pending_approvals = self
            .state
            .pending_approvals()
            .into_iter()
            .map(|(session_id, req)| ApprovalCardVm { session_id, request: req.clone() })
            .collect();

        AppSnapshot {
            connected: self.state.connected,
            status: self.state.status.clone(),
            last_error: self.state.last_error.clone(),
            section: self.section,
            sessions,
            active_session,
            pending_approvals,
            workflows: self.state.workflows.clone(),
        }
    }

    /// Read-only access to admin query cache (devices, skills, accounts, stats, artifacts).
    pub fn admin(&self) -> &Admin {
        &self.state.admin
    }

    /// Read-only access to raw underlying state when incremental migration needs it.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// True once a transport has been attached (e.g. after desktop launch or mobile onboarding).
    pub fn has_transport(&self) -> bool {
        self.transport.is_some()
    }

    /// Currently selected session ID, if any.
    pub fn selected_session(&self) -> Option<SessionId> {
        self.selected_session
    }

    /// Currently selected session state, if any.
    pub fn active_session(&self) -> Option<&Session> {
        self.selected_session.and_then(|id| self.state.session(id))
    }

    /// True if `cmd_id` matches the in-flight `CreateSession` command.
    pub fn is_pending_create(&self, cmd_id: CommandId) -> bool {
        self.pending_create == Some(cmd_id)
    }

    /// Updates or clears the local banner error (e.g. validation before sending).
    pub fn set_last_error(&mut self, error: Option<String>) {
        self.state.last_error = error;
    }

    /// Updates or clears the admin view error message.
    pub fn set_admin_error(&mut self, error: Option<String>) {
        self.state.admin.error = error;
    }

    /// Clears the cached admin artifact preview and error before fetching a new one.
    pub fn clear_admin_artifact(&mut self) {
        self.state.admin.artifact = None;
        self.state.admin.error = None;
    }

    /// Clears the cached pairing invite before requesting a fresh one.
    pub fn clear_admin_invite(&mut self) {
        self.state.admin.invite = None;
    }

    fn send_cmd(&self, cmd: Command) -> Result<CommandId, FacadeError> {
        self.transport.as_ref().map(|t| t.send_command(cmd)).ok_or(FacadeError::Disconnected)
    }

    fn send_query(&self, query: Query) -> Result<Uuid, FacadeError> {
        self.transport.as_ref().map(|t| t.send_query(query)).ok_or(FacadeError::Disconnected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct MockTransport {
        commands: RefCell<Vec<(CommandId, Command)>>,
        queries: RefCell<Vec<(Uuid, Query)>>,
    }

    impl CommandTransport for MockTransport {
        fn send_command(&self, cmd: Command) -> CommandId {
            let id = Uuid::now_v7();
            self.commands.borrow_mut().push((id, cmd));
            id
        }

        fn send_query(&self, query: Query) -> Uuid {
            let id = Uuid::now_v7();
            self.queries.borrow_mut().push((id, query));
            id
        }
    }

    fn host_ev(seq: u64, session_id: SessionId, task_id: Option<TaskId>, body: EventBody) -> ClientEvent {
        ClientEvent::Host(HostMsg::Event(Event { seq, id: Uuid::now_v7(), at: 0, session_id, task_id, body }))
    }

    #[test]
    fn facade_enforces_preconditions_and_projects_headless_snapshot() {
        let mut disconnected: AppFacade<MockTransport> = AppFacade::new(None);
        assert_eq!(disconnected.dispatch(AppIntent::EmergencyStop), Err(FacadeError::Disconnected));

        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        // Sending a message before creating a session fails cleanly.
        assert_eq!(app.dispatch(AppIntent::SendMessage { text: "hello".into() }), Err(FacadeError::NoActiveSession));
        assert_eq!(app.dispatch(AppIntent::SendMessage { text: "   ".into() }), Err(FacadeError::EmptyMessage));

        // Create session and simulate Host CommandResult + SessionCreated event.
        let DispatchAck::CommandSent(create_cmd_id) = app
            .dispatch(AppIntent::CreateSession {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/work".into(),
            })
            .unwrap()
        else {
            panic!("expected CommandSent");
        };
        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/work".into(),
            },
        ));
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: create_cmd_id,
            outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
        }));

        // Dispatch message & model switch through the explicit facade.
        assert!(matches!(
            app.dispatch(AppIntent::SendMessage { text: "  블로그 초안 써줘  ".into() }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::SetModel { model: Some("opus".into()) }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(app.dispatch(AppIntent::RefreshAdmin(AdminResource::Skills)), Ok(DispatchAck::QuerySent(_))));

        let snap = app.snapshot();
        assert!(snap.connected);
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.active_session.as_ref().map(|s| s.summary.id), Some(sid));

        // Verify trimmed message & model change reached transport without UI coupling.
        let transport = app.transport.as_ref().unwrap();
        assert_eq!(transport.commands.borrow().len(), 3);
        assert_eq!(
            transport.commands.borrow()[1].1,
            Command::SendMessage { session_id: sid, text: "블로그 초안 써줘".into() }
        );
        assert_eq!(transport.queries.borrow().len(), 1);
        assert_eq!(transport.queries.borrow()[0].1, Query::Skills);
    }

    #[test]
    fn facade_tracks_running_task_cancel_and_session_close_fallback() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        let (s1, s2, t1) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        app.on_event(&host_ev(
            1,
            s1,
            None,
            EventBody::SessionCreated { agent: AgentKind::Mock, model: None, workspace: "/a".into() },
        ));
        app.on_event(&host_ev(
            2,
            s2,
            None,
            EventBody::SessionCreated { agent: AgentKind::Mock, model: None, workspace: "/b".into() },
        ));

        // Select s1; canceling with no running task fails cleanly.
        assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(app.dispatch(AppIntent::CancelActiveTask), Err(FacadeError::NoRunningTask));

        // Mark task running; cancel succeeds with the active task_id.
        app.on_event(&host_ev(3, s1, Some(t1), EventBody::TaskStateChanged { state: TaskState::Running }));
        assert!(matches!(app.dispatch(AppIntent::CancelActiveTask), Ok(DispatchAck::CommandSent(_))));

        // Closing s1 automatically shifts selection to s2.
        app.on_event(&host_ev(4, s1, None, EventBody::SessionClosed));
        assert_eq!(app.snapshot().active_session.map(|s| s.summary.id), Some(s2));
    }

    #[test]
    fn facade_forbids_offline_approval_queueing() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        let intent = AppIntent::RespondApproval {
            approval_id: Uuid::now_v7(),
            action_hash: "h".into(),
            response: ApprovalResponse::ApproveOnce,
        };
        // Disconnected state must fail closed and never enqueue an approval command.
        assert_eq!(app.dispatch(intent.clone()), Err(FacadeError::OfflineApprovalForbidden));
        assert!(app.transport.as_ref().unwrap().commands.borrow().is_empty());

        app.on_event(&ClientEvent::Connected);
        assert!(matches!(app.dispatch(intent), Ok(DispatchAck::CommandSent(_))));
    }
}
