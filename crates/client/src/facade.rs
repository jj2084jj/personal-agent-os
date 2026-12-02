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

use crate::{ClientEvent, Connection, Item, Session, State, WorkflowView};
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

/// Cheap projection (no transcript clone) for chrome that renders every frame:
/// sidebar, header badges and the approval inbox.
#[derive(Debug, Clone, PartialEq)]
pub struct AppOverviewVm {
    pub connected: bool,
    pub status: String,
    pub sessions: Vec<SessionSummaryVm>,
    pub pending_approvals: Vec<ApprovalCardVm>,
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

/// Read-only, borrowed projection of the admin query cache plus the audit trail and
/// workflow list, so renderers never reach into `State` (POL-UI-01). Borrowing keeps
/// per-frame cost at zero (no clone of artifact bodies or the audit log).
pub struct AdminPanelVm<'a> {
    pub devices: &'a Option<Vec<DeviceInfo>>,
    pub skills: &'a Option<Vec<SkillInfo>>,
    pub accounts: &'a Option<Vec<AccountInfo>>,
    pub stats: &'a Option<StatsInfo>,
    pub invite: &'a Option<String>,
    pub artifact: &'a Option<ArtifactContent>,
    pub error: &'a Option<String>,
    /// Most recent events, newest last.
    pub audit: &'a std::collections::VecDeque<Event>,
    pub workflows: &'a [WorkflowView],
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
                Ok(DispatchAck::CommandSent(self.send_cmd(Command::DeleteArtifact { session_id, path })?))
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

    /// Light projection for always-visible chrome; see [`AppOverviewVm`].
    pub fn overview(&self) -> AppOverviewVm {
        AppOverviewVm {
            connected: self.state.connected,
            status: self.state.status.clone(),
            sessions: self.state.sessions.iter().map(SessionSummaryVm::from).collect(),
            pending_approvals: self
                .state
                .pending_approvals()
                .into_iter()
                .map(|(session_id, req)| ApprovalCardVm { session_id, request: req.clone() })
                .collect(),
        }
    }

    /// Produces an immutable ViewModel snapshot for the presentation layer.
    pub fn snapshot(&self) -> AppSnapshot {
        let AppOverviewVm { connected, status, sessions, pending_approvals } = self.overview();

        let active_session = self.selected_session.and_then(|id| self.state.session(id)).map(|s| ActiveSessionVm {
            summary: SessionSummaryVm::from(s),
            items: s.items.clone(),
            streaming: s.streaming.clone(),
            task: s.task.clone(),
            artifacts: s.artifacts.clone(),
        });

        AppSnapshot {
            connected,
            status,
            last_error: self.state.last_error.clone(),
            section: self.section,
            sessions,
            active_session,
            pending_approvals,
            workflows: self.state.workflows.clone(),
        }
    }

    /// Borrowed read-only admin/audit/workflow view (devices, skills, accounts, stats, artifact preview).
    pub fn admin_panel(&self) -> AdminPanelVm<'_> {
        let a = &self.state.admin;
        AdminPanelVm {
            devices: &a.devices,
            skills: &a.skills,
            accounts: &a.accounts,
            stats: &a.stats,
            invite: &a.invite,
            artifact: &a.artifact,
            error: &a.error,
            audit: &self.state.audit,
            workflows: &self.state.workflows,
        }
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
    fn admin_panel_projects_query_cache_without_exposing_state() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        {
            let p = app.admin_panel();
            assert!(p.devices.is_none() && p.skills.is_none() && p.stats.is_none());
            assert!(p.audit.is_empty() && p.workflows.is_empty());
        }
        app.set_admin_error(Some("boom".into()));
        assert_eq!(app.admin_panel().error.as_deref(), Some("boom"));
        app.clear_admin_artifact();
        assert!(app.admin_panel().error.is_none());

        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated { agent: AgentKind::Mock, model: None, workspace: "/w".into() },
        ));
        assert_eq!(app.admin_panel().audit.len(), 1, "events reach the audit trail");
    }

    #[test]
    fn snapshot_projects_pending_approvals_and_session_summaries() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated { agent: AgentKind::Mock, model: Some("m".into()), workspace: "/w".into() },
        ));
        let snap = app.snapshot();
        assert!(snap.connected && snap.pending_approvals.is_empty());
        assert_eq!(snap.sessions[0].model.as_deref(), Some("m"));
        assert_eq!(snap.sessions[0].pending_approvals, 0);
        assert!(!snap.sessions[0].busy);
        assert_eq!(snap.section, AppSection::Chat);
        app.dispatch(AppIntent::SelectSection(AppSection::Admin)).unwrap();
        assert_eq!(app.snapshot().section, AppSection::Admin);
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

    #[test]
    fn overview_snapshot_and_admin_panel_project_full_read_models_via_mock_transport() {
        let mut app: AppFacade<MockTransport> = AppFacade::new(None);
        assert!(!app.has_transport());
        app.attach_transport(MockTransport::default());
        assert!(app.has_transport());

        app.on_event(&ClientEvent::Connected);

        // Create a session and verify pending_create tracking before CommandResult arrives.
        let DispatchAck::CommandSent(create_id) = app
            .dispatch(AppIntent::CreateSession {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/proj".into(),
            })
            .unwrap()
        else {
            panic!("expected CommandSent");
        };
        assert!(app.is_pending_create(create_id));

        let (sid, tid, aid, wid) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/proj".into(),
            },
        ));
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: create_id,
            outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
        }));
        assert!(!app.is_pending_create(create_id));
        assert_eq!(app.selected_session(), Some(sid));
        assert_eq!(app.active_session().map(|s| s.id), Some(sid));

        // Stream delta, write artifact, and raise an approval request.
        app.on_event(&host_ev(2, sid, Some(tid), EventBody::TaskCreated { text: "배포 점검".into() }));
        app.on_event(&host_ev(3, sid, Some(tid), EventBody::TaskStateChanged { state: TaskState::Running }));
        app.on_event(&ClientEvent::Host(HostMsg::Delta {
            session_id: sid, task_id: tid, text: "점검 중…".into()
        }));
        app.on_event(&host_ev(
            4,
            sid,
            Some(tid),
            EventBody::ToolStarted {
                call_id: "c1".into(),
                name: "Write".into(),
                input: serde_json::json!({"file_path": "/proj/report.md"}),
            },
        ));
        let req = ApprovalRequest {
            approval_id: aid,
            task_id: tid,
            tool: "Bash".into(),
            input: serde_json::json!({"command": "git status"}),
            risk: Risk::Medium,
            action_hash: "hash-123".into(),
            expires_at: 0,
        };
        app.on_event(&host_ev(5, sid, Some(tid), EventBody::ApprovalRequested(req.clone())));
        app.on_event(&host_ev(
            6,
            sid,
            Some(tid),
            EventBody::Usage { input_tokens: 10, output_tokens: 20, cost_usd: Some(0.25) },
        ));

        // Start a workflow so both snapshot and admin_panel project it.
        let wf_spec = WorkflowSpec {
            name: "ci-check".into(),
            workspace: "/proj".into(),
            steps: vec![StepSpec {
                id: "lint".into(),
                prompt: "cargo clippy".into(),
                depends_on: vec![],
                isolate: false,
                timeout_secs: Some(60),
            }],
            max_parallel: 1,
            budget_usd: Some(1.0),
            model: None,
            agent: AgentKind::Mock,
        };
        app.on_event(&host_ev(7, wid, None, EventBody::WorkflowStarted { spec: wf_spec }));

        // Dispatch admin & artifact queries through MockTransport and populate the query cache.
        for intent in [
            AppIntent::RefreshAdmin(AdminResource::Devices),
            AppIntent::RefreshAdmin(AdminResource::Skills),
            AppIntent::RefreshAdmin(AdminResource::Accounts),
            AppIntent::RefreshAdmin(AdminResource::Stats),
            AppIntent::CreateInvite,
            AppIntent::ReadArtifact { session_id: sid, path: "/proj/report.md".into() },
        ] {
            assert!(matches!(app.dispatch(intent), Ok(DispatchAck::QuerySent(_))));
        }
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), 6);

        for res in [
            QueryResult::Devices {
                devices: vec![DeviceInfo { id: "d1".into(), name: "iPhone".into(), paired_at: 100 }],
            },
            QueryResult::Skills {
                skills: vec![SkillInfo {
                    id: "blog".into(),
                    version: "1.0.0".into(),
                    builtin: true,
                    description: "Blog writer".into(),
                    allowed_tools: vec!["Read".into()],
                }],
            },
            QueryResult::Accounts {
                accounts: vec![AccountInfo {
                    id: "naver".into(),
                    service: "Naver".into(),
                    alias: "main".into(),
                    purpose: "blog".into(),
                    allowed_origins: vec!["https://nid.naver.com".into()],
                }],
            },
            QueryResult::Stats { stats: StatsInfo { tasks: 3, completed: 2, cost_usd: 0.25, ..Default::default() } },
            QueryResult::Invite { json: "{\"room\":\"r\"}".into() },
            QueryResult::Artifact {
                artifact: ArtifactContent {
                    path: "/proj/report.md".into(),
                    size: 12,
                    text: Some("# Report".into()),
                    image_base64: None,
                    truncated: false,
                },
            },
        ] {
            app.on_event(&ClientEvent::Host(HostMsg::QueryResult { query_id: Uuid::nil(), result: res }));
        }

        // Check overview + snapshot projections.
        app.set_last_error(Some("local warning".into()));
        let overview = app.overview();
        assert!(overview.connected);
        assert_eq!(overview.sessions.len(), 1);
        assert_eq!(overview.pending_approvals, vec![ApprovalCardVm { session_id: sid, request: req }]);

        let snap = app.snapshot();
        assert_eq!(snap.last_error.as_deref(), Some("local warning"));
        assert_eq!(snap.workflows.len(), 1);
        assert_eq!(snap.workflows[0].name, "ci-check");
        let active = snap.active_session.expect("active session projected");
        assert!(active.summary.busy);
        assert_eq!(active.summary.pending_approvals, 1);
        assert_eq!(active.summary.artifact_count, 1);
        assert_eq!(active.summary.cost_usd, 0.25);
        assert_eq!(active.streaming, "점검 중…");
        assert_eq!(active.artifacts, vec![PathBuf::from("/proj/report.md")]);

        // Check borrowed AdminPanelVm projection and cache-clearing helpers.
        {
            let panel = app.admin_panel();
            assert_eq!(panel.devices.as_ref().map(Vec::len), Some(1));
            assert_eq!(panel.skills.as_ref().unwrap()[0].id, "blog");
            assert_eq!(panel.accounts.as_ref().unwrap()[0].id, "naver");
            assert_eq!(panel.stats.as_ref().unwrap().tasks, 3);
            assert_eq!(panel.invite.as_deref(), Some("{\"room\":\"r\"}"));
            assert_eq!(panel.artifact.as_ref().and_then(|a| a.text.as_deref()), Some("# Report"));
            assert_eq!(panel.workflows.len(), 1);
            assert_eq!(panel.audit.len(), 7);
        }
        app.clear_admin_invite();
        app.clear_admin_artifact();
        let panel = app.admin_panel();
        assert!(panel.invite.is_none());
        assert!(panel.artifact.is_none());
    }
}
