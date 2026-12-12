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

use crate::{ClientEvent, Connection, Session, State};
use pao_protocol::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Port abstracting command/query transport to the Host.
pub trait CommandTransport {
    fn send_command(&self, cmd: Command) -> CommandId;
    fn send_query(&self, query: Query) -> Uuid;
    fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        None
    }
}

impl CommandTransport for Connection {
    fn send_command(&self, cmd: Command) -> CommandId {
        self.send(cmd)
    }

    fn send_query(&self, query: Query) -> Uuid {
        self.query(query)
    }

    fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        Some(Connection::runtime_handle(self))
    }
}

mod dispatch;
mod events;
mod models;
mod snapshot;
#[cfg(test)]
mod tests;

pub use models::*;
#[derive(Debug, Clone)]
struct PendingCreateSend {
    agent: AgentKind,
    profile_id: Option<String>,
    model: Option<String>,
    text: String,
}

fn default_profile_for_agent(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude-cli",
        AgentKind::Agy => "agy-cli",
        AgentKind::Codex => "codex-cli",
        AgentKind::Mock => "mock",
    }
}

struct CachedUploadGrant {
    target: crate::media_upload::UploadTarget,
    expires_at: std::time::Instant,
    invalidated: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

struct PendingMediaUpload {
    local_path: PathBuf,
    delete_local_after: bool,
    reply: tokio::sync::oneshot::Sender<Result<crate::media_upload::UploadedMedia, String>>,
}

/// Explicit Facade owning `State` + `CommandTransport` + navigation selection.
pub struct AppFacade<T: CommandTransport = Connection> {
    transport: Option<T>,
    state: State,
    selected_session: Option<SessionId>,
    pending_select_session: Option<SessionId>,
    pending_create: Option<CommandId>,
    pending_create_mode: Option<SessionMode>,
    pending_create_profile: Option<(AgentKind, String, Option<String>)>,
    pending_create_send: Option<PendingCreateSend>,
    pending_send_sessions: HashMap<SessionId, (CommandId, bool)>,
    section: AppSection,
    user_preferences: UserPreferencesVm,
    prompt_favorites: Vec<PromptFavoriteVm>,
    session_modes: HashMap<SessionId, SessionMode>,
    session_titles: HashMap<SessionId, String>,
    visible_item_limits: HashMap<SessionId, usize>,
    session_query: String,
    session_mode_filter: Option<SessionMode>,
    session_busy_only: bool,
    uncertain_publishes: Vec<UncertainPublishVm>,
    media_view: MediaViewVm,
    office_tab: OfficeTab,
    selected_office_room_id: Option<String>,
    office_task_filter: OfficeTaskFilter,
    collapsed_workflow_cards: HashSet<WorkflowId>,
    dismissed_workflow_cards: HashSet<WorkflowId>,
    welcome_latest_seq: u64,
    initial_sync_completed: bool,
    session_notifications: HashMap<SessionId, SessionNotificationBadge>,
    alert_banners: Vec<InAppAlertVm>,
    pending_os_notifications: Vec<OsNotificationVm>,
    pending_compress_query: Option<(Uuid, SessionId)>,
    employee_draft: Option<EmployeeDraftVm>,
    local_workspaces: Option<LocalWorkspacesVm>,
    cached_upload_grant: Option<CachedUploadGrant>,
    pending_upload_grant_query: Option<Uuid>,
    pending_media_uploads: Vec<PendingMediaUpload>,
}

impl<T: CommandTransport> AppFacade<T> {
    pub fn new(transport: Option<T>) -> Self {
        Self {
            transport,
            state: State::default(),
            selected_session: None,
            pending_select_session: None,
            pending_create: None,
            pending_create_mode: None,
            pending_create_profile: None,
            pending_create_send: None,
            pending_send_sessions: HashMap::new(),
            section: AppSection::Chat,
            user_preferences: UserPreferencesVm::default(),
            prompt_favorites: default_prompt_favorites(),
            session_modes: HashMap::new(),
            session_titles: HashMap::new(),
            visible_item_limits: HashMap::new(),
            session_query: String::new(),
            session_mode_filter: None,
            session_busy_only: false,
            uncertain_publishes: Vec::new(),
            media_view: MediaViewVm::default(),
            office_tab: OfficeTab::default(),
            selected_office_room_id: None,
            office_task_filter: OfficeTaskFilter::default(),
            collapsed_workflow_cards: HashSet::new(),
            dismissed_workflow_cards: HashSet::new(),
            welcome_latest_seq: 0,
            initial_sync_completed: false,
            session_notifications: HashMap::new(),
            alert_banners: Vec::new(),
            pending_os_notifications: Vec::new(),
            pending_compress_query: None,
            employee_draft: None,
            local_workspaces: None,
            cached_upload_grant: None,
            pending_upload_grant_query: None,
            pending_media_uploads: Vec::new(),
        }
    }

    /// Attaches or replaces the transport (e.g. after mobile onboarding).
    pub fn attach_transport(&mut self, transport: T) {
        self.transport = Some(transport);
    }

    /// Hydrates cached local state on launch so sessions/messages render immediately
    /// while the connection catches up incrementally from `cached.last_seq`.
    pub fn hydrate_from_cache(&mut self, cached: crate::cache::CachedClientState) {
        if cached.last_seq == 0 || self.state.last_seq >= cached.last_seq {
            return;
        }
        self.state.is_owner = cached.is_owner;
        self.state.office_access = cached.office_access;
        self.state.local_cli_control = cached.local_cli_control;
        self.state.sessions = cached.sessions;
        self.state.workflows = cached.workflows;
        self.state.office = cached.office;
        self.state.last_seq = cached.last_seq;
        self.welcome_latest_seq = cached.last_seq;
        self.initial_sync_completed = true;
        if self.selected_session.is_none() {
            self.selected_session = self
                .state
                .sessions
                .iter()
                .rev()
                .find(|s| !s.hidden_from_sidebar)
                .map(|s| s.id);
        }
    }

    /// Persists the local cache snapshot on durable state transitions (never on streaming deltas),
    /// or clears it if the host DB rolled back.
    pub fn save_cache_if_needed(&self, cache_key: &str, event: &ClientEvent) {
        let should_save = match event {
            ClientEvent::Disconnected(_) => self.state.last_seq > 0,
            ClientEvent::Host(HostMsg::Welcome { latest_seq, .. }) => {
                if *latest_seq == 0 && self.state.last_seq == 0 {
                    crate::cache::clear_default();
                    false
                } else {
                    self.state.last_seq > 0
                }
            }
            ClientEvent::Host(HostMsg::QueryResult { result: QueryResult::OfficeState { .. }, .. }) => {
                self.state.last_seq > 0
            }
            ClientEvent::Host(HostMsg::Event(ev)) => {
                let reached_tip = self.welcome_latest_seq > 0 && ev.seq == self.welcome_latest_seq;
                let durable_body = matches!(
                    ev.body,
                    EventBody::SessionCreated { .. }
                        | EventBody::SessionClosed
                        | EventBody::TaskCreated { .. }
                        | EventBody::AgentMessage { .. }
                        | EventBody::TaskStateChanged { .. }
                        | EventBody::ApprovalRequested(_)
                        | EventBody::ApprovalResolved { .. }
                        | EventBody::WorkflowStarted { .. }
                        | EventBody::WorkflowFinished { .. }
                        | EventBody::OfficeStateUpdated { .. }
                );
                reached_tip || (durable_body && !self.is_replaying())
            }
            _ => false,
        };
        if should_save {
            crate::cache::save_default(cache_key, &self.state);
        }
    }

    /// Returns `true` while a cold host backlog replay has not yet reached `welcome_latest_seq`.
    /// Warm-cached launches and background/foreground reconnects return `false` so chats render
    /// immediately without flashing a spinner or replaying sidebar items.
    pub fn is_replaying(&self) -> bool {
        !self.initial_sync_completed && self.welcome_latest_seq > 0 && self.state.last_seq < self.welcome_latest_seq
    }


    /// Connected and gate-ready provider profiles eligible for runtime selection (`UX-06`).
    pub fn connected_providers(&self) -> Vec<&ProviderStatusWire> {
        self.state.admin.providers.as_deref().unwrap_or(&[]).iter().filter(|p| p.connected && p.gate_ready).collect()
    }

    /// Current host-synced runtime auto-routing preferences (`ORCH-09`, `ORCH-10`).
    pub fn routing_preferences(&self) -> &RoutingPreferencesWire {
        &self.state.routing_preferences
    }

    /// True while a provider list or on-demand quota refresh query is in flight (`UX-06`).
    pub fn providers_loading(&self) -> bool {
        self.state.providers_loading
    }

    /// True while a `CreateSession` command is awaiting host confirmation.
    pub fn is_creating_session(&self) -> bool {
        self.pending_create.is_some()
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

    /// Current uncertain publishes requiring manual remote verification (`S5`).
    pub fn uncertain_publishes(&self) -> &[UncertainPublishVm] {
        &self.uncertain_publishes
    }

    /// Replaces the list of uncertain publishes (e.g. from host events or tests).
    pub fn set_uncertain_publishes(&mut self, publishes: Vec<UncertainPublishVm>) {
        self.uncertain_publishes = publishes;
    }

    /// Adds a single uncertain publish entry if its `id` is not already present.
    pub fn push_uncertain_publish(&mut self, publish: UncertainPublishVm) {
        if !self.uncertain_publishes.iter().any(|u| u.id == publish.id) {
            self.uncertain_publishes.push(publish);
        }
    }

    /// Removes a resolved uncertain publish entry by `id`.
    pub fn resolve_uncertain_publish(&mut self, id: &str) {
        self.uncertain_publishes.retain(|u| u.id != id);
    }

    /// Current live browser spectator read-model (`S6`).
    pub fn media_view(&self) -> &MediaViewVm {
        &self.media_view
    }

    /// True when the connected client holds host owner privileges (`Welcome.is_owner`).
    pub fn is_owner(&self) -> bool {
        self.state.is_owner
    }

    /// Current per-device AI Office access level (`ORCH-15`).
    pub fn office_access(&self) -> OfficeAccessLevel {
        self.state.office_access
    }

    /// True when Mac local CLI folder control is enabled for this client (`ORCH-19`).
    pub fn local_cli_control(&self) -> bool {
        self.state.is_owner || self.state.local_cli_control
    }

    /// True when this client may view AI Office state (`is_owner || office_access.can_read()`).
    pub fn can_read_office(&self) -> bool {
        self.state.is_owner || self.state.office_access.can_read()
    }

    /// True when this client may mutate AI Office rooms, tasks, or schedules (`is_owner || office_access.can_manage()`).
    pub fn can_manage_office(&self) -> bool {
        self.state.is_owner || self.state.office_access.can_manage()
    }

    /// Current live AI Office snapshot (`UX-07`).
    pub fn office(&self) -> &OfficeSnapshotWire {
        &self.state.office
    }

    /// Currently active AI Office sub-tab (`UX-07`).
    pub fn office_tab(&self) -> OfficeTab {
        self.office_tab
    }

    /// Currently selected AI Office room ID for drill-down/filtering, if any.
    pub fn selected_office_room_id(&self) -> Option<&str> {
        self.selected_office_room_id.as_deref()
    }

    /// Active AI Office task filter (`UX-07`).
    pub fn office_task_filter(&self) -> OfficeTaskFilter {
        self.office_task_filter
    }

    /// Number of AI Office tasks currently awaiting user review.
    pub fn office_pending_review_count(&self) -> u32 {
        let task_count =
            self.state.office.tasks.iter().filter(|t| t.status == OfficeTaskStatus::AwaitingReview).count() as u32;
        self.state.office.total_pending_review.max(task_count)
    }

    /// True when the unified workflow progress card for `workflow_id` is currently collapsed.
    pub fn is_workflow_card_collapsed(&self, workflow_id: WorkflowId) -> bool {
        self.collapsed_workflow_cards.contains(&workflow_id)
    }

    fn require_owner(&self) -> Result<(), FacadeError> {
        if !self.state.is_owner {
            return Err(FacadeError::OwnerOnlyForbidden);
        }
        Ok(())
    }

    fn require_office_manage(&self) -> Result<(), FacadeError> {
        if !self.can_manage_office() {
            return Err(FacadeError::OwnerOnlyForbidden);
        }
        Ok(())
    }

    fn send_cmd(&self, cmd: Command) -> Result<CommandId, FacadeError> {
        self.transport.as_ref().map(|t| t.send_command(cmd)).ok_or(FacadeError::Disconnected)
    }

    /// Starts/stops host capture with the browser view (`UX-10@1`: capture only while open).
    fn watch_browser(&mut self, on: bool) {
        self.media_view = MediaViewVm {
            state: if on { MediaViewState::Connecting } else { MediaViewState::Idle },
            frame_seq: self.media_view.frame_seq,
            ..Default::default()
        };
        // Offline it is simply dropped; `Connected` asks again.
        let _ = self.send_query(Query::WatchBrowser { on });
    }

    fn send_query(&self, query: Query) -> Result<Uuid, FacadeError> {
        self.transport.as_ref().map(|t| t.send_query(query)).ok_or(FacadeError::Disconnected)
    }

    fn spawn_media_upload_on_rt(
        rt: &tokio::runtime::Handle,
        target: crate::media_upload::UploadTarget,
        invalidated: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        job: PendingMediaUpload,
    ) {
        rt.spawn(async move {
            let res = crate::media_upload::stream_file_to_clipflow(&target, &job.local_path).await;
            if let Err(ref msg) = res
                && let Some(flag) = invalidated
                && (msg.contains(" 401") || msg.contains(" 403")) {
                flag.store(true, std::sync::atomic::Ordering::Release);
            }
            if job.delete_local_after {
                let _ = tokio::fs::remove_file(&job.local_path).await;
            }
            let _ = job.reply.send(res);
        });
    }

    fn fail_pending_media_uploads(&mut self, reason: String) {
        let rt = self.transport.as_ref().and_then(|t| t.runtime_handle());
        for job in std::mem::take(&mut self.pending_media_uploads) {
            if job.delete_local_after {
                if let Some(ref handle) = rt {
                    let p = job.local_path.clone();
                    handle.spawn(async move {
                        let _ = tokio::fs::remove_file(p).await;
                    });
                } else {
                    let _ = std::fs::remove_file(&job.local_path);
                }
            }
            let _ = job.reply.send(Err(reason.clone()));
        }
    }

    /// Streams a local file to Clipflow on the client's Tokio runtime, obtaining an ephemeral
    /// `MediaImport` upload grant over Noise IK on demand so tokens never touch `AppSnapshot` or binaries.
    pub fn start_media_upload(
        &mut self,
        local_path: PathBuf,
        delete_local_after: bool,
    ) -> tokio::sync::oneshot::Receiver<Result<crate::media_upload::UploadedMedia, String>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let Some(rt) = self.transport.as_ref().and_then(|t| t.runtime_handle()) else {
            if delete_local_after {
                let _ = std::fs::remove_file(&local_path);
            }
            let _ = tx.send(Err("호스트에 연결되지 않았습니다".into()));
            return rx;
        };

        let now = std::time::Instant::now();
        if let Some(ref cached) = self.cached_upload_grant
            && !cached.invalidated.load(std::sync::atomic::Ordering::Acquire)
            && cached.expires_at > now + std::time::Duration::from_secs(60)
        {
            Self::spawn_media_upload_on_rt(
                &rt,
                cached.target.clone(),
                Some(cached.invalidated.clone()),
                PendingMediaUpload { local_path, delete_local_after, reply: tx },
            );
            return rx;
        }

        if let Some(env_target) = crate::media_upload::UploadTarget::from_runtime_env() {
            Self::spawn_media_upload_on_rt(
                &rt,
                env_target,
                None,
                PendingMediaUpload { local_path, delete_local_after, reply: tx },
            );
            return rx;
        }

        self.pending_media_uploads.push(PendingMediaUpload { local_path, delete_local_after, reply: tx });
        if self.pending_upload_grant_query.is_none() {
            match self.send_query(Query::MediaUploadGrant) {
                Ok(qid) => self.pending_upload_grant_query = Some(qid),
                Err(_) => self.fail_pending_media_uploads("호스트에 연결되지 않았습니다".into()),
            }
        }
        rx
    }
}
