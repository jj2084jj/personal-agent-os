//! Mobile FFI bridge (`pao-mobile-ffi`) exposing `pao-client::AppFacade` and `pao-vault::KeyStore`
//! across a panic-safe, JSON-based C ABI / UniFFI-ready boundary (`ADR-026`, `POL-UI-01`).

use pao_client::ClientEvent;
use pao_client::facade::{
    AppFacade, AppIntent, AppSection, AppSnapshot, AppearanceMode, ApprovalCardVm, CommandTransport, DispatchAck,
    FacadeError, MediaViewState, MediaViewVm, OfficeTab, OfficeTaskFilter, PromptFavoriteVm, SessionMode,
    SessionSummaryVm, UncertainPublishVm, UserPreferencesVm,
};
use pao_protocol::{
    AgentKind, ApprovalId, ApprovalResponse, Command, CommandId, HostMsg, OfficeAccessLevel, OfficeSnapshotWire,
    OfficeTaskStatus, Query, RoutingPreferencesWire, SessionId, Uuid, WorkflowId,
};
use pao_vault::KeyStore;
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};

// ============================================================================
// 1. Mobile KeyStore Callback Port (Android Keystore / Apple Keychain)
// ============================================================================

/// Platform callback port injected by Android Keystore (Kotlin) or Apple Keychain (Swift).
pub trait MobileKeyStoreCallback: Send + Sync {
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, String>;
    fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String>;
}

/// Bridges a [`MobileKeyStoreCallback`] into `pao_vault::KeyStore`.
pub struct CallbackKeyStore<C: MobileKeyStoreCallback> {
    callback: C,
}

impl<C: MobileKeyStoreCallback> CallbackKeyStore<C> {
    pub fn new(callback: C) -> Self {
        Self { callback }
    }
}

impl<C: MobileKeyStoreCallback> KeyStore for CallbackKeyStore<C> {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        self.callback.get_secret(service, account)
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        self.callback.set_secret(service, account, secret)
    }
}

// ============================================================================
// 2. JSON DTOs (UniFFI / C ABI boundary — decoupled from internal UI types)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FfiSection {
    Home,
    Chat,
    Office,
    Approvals,
    BrowserView,
    Artifacts,
    Workflows,
    Admin,
    Settings,
}

impl From<AppSection> for FfiSection {
    fn from(v: AppSection) -> Self {
        match v {
            AppSection::Home => Self::Home,
            AppSection::Chat => Self::Chat,
            AppSection::Office => Self::Office,
            AppSection::Approvals => Self::Approvals,
            AppSection::BrowserView => Self::BrowserView,
            AppSection::Artifacts => Self::Artifacts,
            AppSection::Workflows => Self::Workflows,
            AppSection::Admin => Self::Admin,
            AppSection::Settings => Self::Settings,
        }
    }
}

impl From<FfiSection> for AppSection {
    fn from(v: FfiSection) -> Self {
        match v {
            FfiSection::Home => Self::Home,
            FfiSection::Chat => Self::Chat,
            FfiSection::Office => Self::Office,
            FfiSection::Approvals => Self::Approvals,
            FfiSection::BrowserView => Self::BrowserView,
            FfiSection::Artifacts => Self::Artifacts,
            FfiSection::Workflows => Self::Workflows,
            FfiSection::Admin => Self::Admin,
            FfiSection::Settings => Self::Settings,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FfiOfficeTab {
    #[default]
    Office,
    WorkStatus,
    Schedules,
}

impl From<OfficeTab> for FfiOfficeTab {
    fn from(v: OfficeTab) -> Self {
        match v {
            OfficeTab::Office => Self::Office,
            OfficeTab::WorkStatus => Self::WorkStatus,
            OfficeTab::Schedules => Self::Schedules,
        }
    }
}

impl From<FfiOfficeTab> for OfficeTab {
    fn from(v: FfiOfficeTab) -> Self {
        match v {
            FfiOfficeTab::Office => Self::Office,
            FfiOfficeTab::WorkStatus => Self::WorkStatus,
            FfiOfficeTab::Schedules => Self::Schedules,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FfiOfficeTaskFilter {
    InProgress,
    AwaitingReview,
    OnHold,
    Done,
    #[default]
    All,
}

impl From<OfficeTaskFilter> for FfiOfficeTaskFilter {
    fn from(v: OfficeTaskFilter) -> Self {
        match v {
            OfficeTaskFilter::InProgress => Self::InProgress,
            OfficeTaskFilter::AwaitingReview => Self::AwaitingReview,
            OfficeTaskFilter::OnHold => Self::OnHold,
            OfficeTaskFilter::Done => Self::Done,
            OfficeTaskFilter::All => Self::All,
        }
    }
}

impl From<FfiOfficeTaskFilter> for OfficeTaskFilter {
    fn from(v: FfiOfficeTaskFilter) -> Self {
        match v {
            FfiOfficeTaskFilter::InProgress => Self::InProgress,
            FfiOfficeTaskFilter::AwaitingReview => Self::AwaitingReview,
            FfiOfficeTaskFilter::OnHold => Self::OnHold,
            FfiOfficeTaskFilter::Done => Self::Done,
            FfiOfficeTaskFilter::All => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FfiAppearanceMode {
    System,
    Light,
    Dark,
}

impl From<AppearanceMode> for FfiAppearanceMode {
    fn from(v: AppearanceMode) -> Self {
        match v {
            AppearanceMode::System => Self::System,
            AppearanceMode::Light => Self::Light,
            AppearanceMode::Dark => Self::Dark,
        }
    }
}

impl From<FfiAppearanceMode> for AppearanceMode {
    fn from(v: FfiAppearanceMode) -> Self {
        match v {
            FfiAppearanceMode::System => Self::System,
            FfiAppearanceMode::Light => Self::Light,
            FfiAppearanceMode::Dark => Self::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FfiSessionMode {
    #[default]
    Orchestration,
    GeneralChat,
    BrowserTask,
    BlogPost,
}

impl From<SessionMode> for FfiSessionMode {
    fn from(v: SessionMode) -> Self {
        match v {
            SessionMode::Orchestration => Self::Orchestration,
            SessionMode::GeneralChat => Self::GeneralChat,
            SessionMode::BrowserTask => Self::BrowserTask,
            SessionMode::BlogPost => Self::BlogPost,
        }
    }
}

impl From<FfiSessionMode> for SessionMode {
    fn from(v: FfiSessionMode) -> Self {
        match v {
            FfiSessionMode::Orchestration => Self::Orchestration,
            FfiSessionMode::GeneralChat => Self::GeneralChat,
            FfiSessionMode::BrowserTask => Self::BrowserTask,
            FfiSessionMode::BlogPost => Self::BlogPost,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FfiAgentKind {
    #[default]
    Claude,
    Agy,
    Codex,
    Mock,
}

impl From<AgentKind> for FfiAgentKind {
    fn from(v: AgentKind) -> Self {
        match v {
            AgentKind::Claude => Self::Claude,
            AgentKind::Agy => Self::Agy,
            AgentKind::Codex => Self::Codex,
            AgentKind::Mock => Self::Mock,
        }
    }
}

impl From<FfiAgentKind> for AgentKind {
    fn from(v: FfiAgentKind) -> Self {
        match v {
            FfiAgentKind::Claude => Self::Claude,
            FfiAgentKind::Agy => Self::Agy,
            FfiAgentKind::Codex => Self::Codex,
            FfiAgentKind::Mock => Self::Mock,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FfiMediaViewState {
    Idle,
    Negotiating,
    Streaming,
    PreviewFallback,
    PausedSensitive,
    HandedOff,
    Revoked,
    Failed,
}

impl From<MediaViewState> for FfiMediaViewState {
    fn from(v: MediaViewState) -> Self {
        match v {
            MediaViewState::Idle => Self::Idle,
            MediaViewState::Negotiating => Self::Negotiating,
            MediaViewState::Streaming => Self::Streaming,
            MediaViewState::PreviewFallback => Self::PreviewFallback,
            MediaViewState::PausedSensitive => Self::PausedSensitive,
            MediaViewState::HandedOff => Self::HandedOff,
            MediaViewState::Revoked => Self::Revoked,
            MediaViewState::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiPromptFavorite {
    pub id: String,
    pub label: String,
    pub body: String,
    pub mode: FfiSessionMode,
    pub pinned: bool,
}

impl From<&PromptFavoriteVm> for FfiPromptFavorite {
    fn from(v: &PromptFavoriteVm) -> Self {
        Self { id: v.id.clone(), label: v.label.clone(), body: v.body.clone(), mode: v.mode.into(), pinned: v.pinned }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiUserPreferences {
    pub appearance: FfiAppearanceMode,
    pub default_session_mode: FfiSessionMode,
    #[serde(default)]
    pub default_agent: FfiAgentKind,
    pub default_model: Option<String>,
    pub cellular_preview_fallback: bool,
    pub notifications_enabled: bool,
    #[serde(default = "default_true")]
    pub complex_plan_confirm: bool,
    #[serde(default)]
    pub cross_platform_fallback: bool,
    #[serde(default)]
    pub cross_platform_priority: Vec<String>,
}

impl From<&UserPreferencesVm> for FfiUserPreferences {
    fn from(v: &UserPreferencesVm) -> Self {
        Self {
            appearance: v.appearance.into(),
            default_session_mode: v.default_session_mode.into(),
            default_agent: v.default_agent.into(),
            default_model: v.default_model.clone(),
            cellular_preview_fallback: v.cellular_preview_fallback,
            notifications_enabled: v.notifications_enabled,
            complex_plan_confirm: v.complex_plan_confirm,
            cross_platform_fallback: v.cross_platform_fallback,
            cross_platform_priority: v.cross_platform_priority.clone(),
        }
    }
}

impl From<FfiUserPreferences> for UserPreferencesVm {
    fn from(v: FfiUserPreferences) -> Self {
        Self {
            appearance: v.appearance.into(),
            default_session_mode: v.default_session_mode.into(),
            default_agent: v.default_agent.into(),
            default_model: v.default_model,
            cellular_preview_fallback: v.cellular_preview_fallback,
            notifications_enabled: v.notifications_enabled,
            complex_plan_confirm: v.complex_plan_confirm,
            cross_platform_fallback: v.cross_platform_fallback,
            cross_platform_priority: v.cross_platform_priority,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfiSessionSummary {
    pub id: SessionId,
    pub title: Option<String>,
    pub mode: FfiSessionMode,
    #[serde(default)]
    pub agent: FfiAgentKind,
    pub workspace: String,
    pub model: Option<String>,
    pub busy: bool,
    pub pending_approvals: usize,
    pub cost_usd: f64,
    pub artifact_count: usize,
}

impl From<&SessionSummaryVm> for FfiSessionSummary {
    fn from(v: &SessionSummaryVm) -> Self {
        Self {
            id: v.id,
            title: v.title.clone(),
            mode: v.mode.into(),
            agent: v.agent.into(),
            workspace: v.workspace.to_string_lossy().into_owned(),
            model: v.model.clone(),
            busy: v.busy,
            pending_approvals: v.pending_approvals,
            cost_usd: v.cost_usd,
            artifact_count: v.artifact_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfiApprovalCard {
    pub session_id: SessionId,
    pub approval_id: ApprovalId,
    pub tool: String,
    pub action_hash: String,
    pub expires_at: i64,
}

impl From<&ApprovalCardVm> for FfiApprovalCard {
    fn from(v: &ApprovalCardVm) -> Self {
        Self {
            session_id: v.session_id,
            approval_id: v.request.approval_id,
            tool: v.request.tool.clone(),
            action_hash: v.request.action_hash.clone(),
            expires_at: v.request.expires_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiUncertainPublish {
    pub id: String,
    pub channel: String,
    pub account_alias: String,
    pub revision_hash: String,
    pub summary: String,
}

impl From<&UncertainPublishVm> for FfiUncertainPublish {
    fn from(v: &UncertainPublishVm) -> Self {
        Self {
            id: v.id.clone(),
            channel: v.channel.clone(),
            account_alias: v.account_alias.clone(),
            revision_hash: v.revision_hash.clone(),
            summary: v.summary.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiMediaView {
    pub state: FfiMediaViewState,
    pub tab_label: String,
    pub is_receive_only: bool,
    pub sensitive_reason: Option<String>,
    pub auth_help_requested: bool,
    pub bitrate_hint: String,
}

impl From<&MediaViewVm> for FfiMediaView {
    fn from(v: &MediaViewVm) -> Self {
        Self {
            state: v.state.into(),
            tab_label: v.tab_label.clone(),
            is_receive_only: v.is_receive_only,
            sensitive_reason: v.sensitive_reason.clone(),
            auth_help_requested: v.auth_help_requested,
            bitrate_hint: v.bitrate_hint.clone(),
        }
    }
}

/// Serializable snapshot projection covering S2 (sessions/favorites/filter),
/// S5 (approvals + uncertain publishes), and S6 (receive-only browser spectator).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FfiSnapshot {
    pub connected: bool,
    #[serde(default = "default_true")]
    pub is_owner: bool,
    #[serde(default)]
    pub office_access: OfficeAccessLevel,
    pub status: String,
    pub last_error: Option<String>,
    pub section: FfiSection,
    pub sessions: Vec<FfiSessionSummary>,
    pub active_session_id: Option<SessionId>,
    pub pending_approvals: Vec<FfiApprovalCard>,
    pub uncertain_publishes: Vec<FfiUncertainPublish>,
    pub media_view: FfiMediaView,
    #[serde(default)]
    pub office: OfficeSnapshotWire,
    #[serde(default)]
    pub office_tab: FfiOfficeTab,
    #[serde(default)]
    pub selected_office_room_id: Option<String>,
    #[serde(default)]
    pub office_task_filter: FfiOfficeTaskFilter,
    #[serde(default)]
    pub office_pending_review_count: u32,
    pub user_preferences: FfiUserPreferences,
    pub prompt_favorites: Vec<FfiPromptFavorite>,
    pub session_query: String,
    pub session_mode_filter: Option<FfiSessionMode>,
    pub session_busy_only: bool,
}

impl From<&AppSnapshot> for FfiSnapshot {
    fn from(s: &AppSnapshot) -> Self {
        Self {
            connected: s.connected,
            is_owner: s.is_owner,
            office_access: s.office_access,
            status: s.status.clone(),
            last_error: s.last_error.clone(),
            section: s.section.into(),
            sessions: s.sessions.iter().map(FfiSessionSummary::from).collect(),
            active_session_id: s.active_session.as_ref().map(|a| a.summary.id),
            pending_approvals: s.pending_approvals.iter().map(FfiApprovalCard::from).collect(),
            uncertain_publishes: s.uncertain_publishes.iter().map(FfiUncertainPublish::from).collect(),
            media_view: FfiMediaView::from(&s.media_view),
            office: s.office.clone(),
            office_tab: s.office_tab.into(),
            selected_office_room_id: s.selected_office_room_id.clone(),
            office_task_filter: s.office_task_filter.into(),
            office_pending_review_count: s.office_pending_review_count,
            user_preferences: FfiUserPreferences::from(&s.user_preferences),
            prompt_favorites: s.prompt_favorites.iter().map(FfiPromptFavorite::from).collect(),
            session_query: s.session_query.clone(),
            session_mode_filter: s.session_mode_filter.map(FfiSessionMode::from),
            session_busy_only: s.session_busy_only,
        }
    }
}

/// JSON-deserializable intent envelope dispatched across the FFI boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FfiIntent {
    SelectSection {
        section: FfiSection,
    },
    SelectSession {
        session_id: SessionId,
    },
    SendMessage {
        text: String,
    },
    RespondApproval {
        approval_id: ApprovalId,
        action_hash: String,
        response: ApprovalResponse,
    },
    CancelActiveTask,
    EmergencyStop,
    SetAppearance {
        mode: FfiAppearanceMode,
    },
    UpdateUserPreferences {
        preferences: FfiUserPreferences,
    },
    SetSessionFilter {
        query: String,
        mode_filter: Option<FfiSessionMode>,
        busy_only: bool,
    },
    SavePromptFavorite {
        id: Option<String>,
        label: String,
        body: String,
        mode: FfiSessionMode,
        pinned: bool,
    },
    TogglePromptFavoritePin {
        id: String,
    },
    DeletePromptFavorite {
        id: String,
    },
    SwitchToPreviewFallback,
    RequestOwnerHostAuthHelp {
        reason: String,
    },
    CompleteOwnerHostAuthHelp,
    RefreshProviderQuotas,
    RespondWorkflowPlan {
        plan_id: String,
        approve: bool,
    },
    UpdateRoutingPreferences {
        preferences: RoutingPreferencesWire,
    },
    RefreshOffice,
    SelectOfficeTab {
        tab: FfiOfficeTab,
    },
    SelectOfficeRoom {
        room_id: Option<String>,
    },
    SetOfficeTaskFilter {
        filter: FfiOfficeTaskFilter,
    },
    ToggleWorkflowCardCollapsed {
        workflow_id: WorkflowId,
    },
    SaveOfficeRoom {
        room_id: Option<String>,
        name: String,
        description: String,
        avatar_key: String,
        skill_ids: Vec<String>,
    },
    DeleteOfficeRoom {
        room_id: String,
    },
    CreateOfficeTask {
        room_id: String,
        title: String,
        summary: String,
    },
    UpdateOfficeTaskStatus {
        task_id: String,
        status: OfficeTaskStatus,
    },
    AddOfficeSubtask {
        task_id: String,
        title: String,
        assignee: String,
    },
    ToggleOfficeSubtask {
        task_id: String,
        subtask_id: String,
        done: bool,
    },
    DeleteOfficeSubtask {
        task_id: String,
        subtask_id: String,
    },
    SaveOfficeSchedule {
        schedule_id: Option<String>,
        room_id: String,
        name: String,
        prompt: String,
        representative_skill: Option<String>,
        cron_expr: String,
        enabled: bool,
    },
    DeleteOfficeSchedule {
        schedule_id: String,
    },
    RunOfficeScheduleNow {
        schedule_id: String,
    },
    SetDeviceOfficeAccess {
        id: String,
        access: OfficeAccessLevel,
    },
}

impl From<FfiIntent> for AppIntent {
    fn from(v: FfiIntent) -> Self {
        match v {
            FfiIntent::SelectSection { section } => Self::SelectSection(section.into()),
            FfiIntent::SelectSession { session_id } => Self::SelectSession(session_id),
            FfiIntent::SendMessage { text } => Self::SendMessage { text },
            FfiIntent::RespondApproval { approval_id, action_hash, response } => {
                Self::RespondApproval { approval_id, action_hash, response }
            }
            FfiIntent::CancelActiveTask => Self::CancelActiveTask,
            FfiIntent::EmergencyStop => Self::EmergencyStop,
            FfiIntent::SetAppearance { mode } => Self::SetAppearance(mode.into()),
            FfiIntent::UpdateUserPreferences { preferences } => Self::UpdateUserPreferences(preferences.into()),
            FfiIntent::SetSessionFilter { query, mode_filter, busy_only } => {
                Self::SetSessionFilter { query, mode_filter: mode_filter.map(Into::into), busy_only }
            }
            FfiIntent::SavePromptFavorite { id, label, body, mode, pinned } => {
                Self::SavePromptFavorite { id, label, body, mode: mode.into(), pinned }
            }
            FfiIntent::TogglePromptFavoritePin { id } => Self::TogglePromptFavoritePin { id },
            FfiIntent::DeletePromptFavorite { id } => Self::DeletePromptFavorite { id },
            FfiIntent::SwitchToPreviewFallback => Self::SwitchToPreviewFallback,
            FfiIntent::RequestOwnerHostAuthHelp { reason } => Self::RequestOwnerHostAuthHelp { reason },
            FfiIntent::CompleteOwnerHostAuthHelp => Self::CompleteOwnerHostAuthHelp,
            FfiIntent::RefreshProviderQuotas => Self::RefreshProviderQuotas,
            FfiIntent::RespondWorkflowPlan { plan_id, approve } => Self::RespondWorkflowPlan { plan_id, approve },
            FfiIntent::UpdateRoutingPreferences { preferences } => Self::UpdateRoutingPreferences { preferences },
            FfiIntent::RefreshOffice => Self::RefreshOffice,
            FfiIntent::SelectOfficeTab { tab } => Self::SelectOfficeTab(tab.into()),
            FfiIntent::SelectOfficeRoom { room_id } => Self::SelectOfficeRoom(room_id),
            FfiIntent::SetOfficeTaskFilter { filter } => Self::SetOfficeTaskFilter(filter.into()),
            FfiIntent::ToggleWorkflowCardCollapsed { workflow_id } => Self::ToggleWorkflowCardCollapsed(workflow_id),
            FfiIntent::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids } => {
                Self::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids }
            }
            FfiIntent::DeleteOfficeRoom { room_id } => Self::DeleteOfficeRoom { room_id },
            FfiIntent::CreateOfficeTask { room_id, title, summary } => {
                Self::CreateOfficeTask { room_id, title, summary }
            }
            FfiIntent::UpdateOfficeTaskStatus { task_id, status } => Self::UpdateOfficeTaskStatus { task_id, status },
            FfiIntent::AddOfficeSubtask { task_id, title, assignee } => {
                Self::AddOfficeSubtask { task_id, title, assignee }
            }
            FfiIntent::ToggleOfficeSubtask { task_id, subtask_id, done } => {
                Self::ToggleOfficeSubtask { task_id, subtask_id, done }
            }
            FfiIntent::DeleteOfficeSubtask { task_id, subtask_id } => Self::DeleteOfficeSubtask { task_id, subtask_id },
            FfiIntent::SaveOfficeSchedule {
                schedule_id,
                room_id,
                name,
                prompt,
                representative_skill,
                cron_expr,
                enabled,
            } => Self::SaveOfficeSchedule {
                schedule_id,
                room_id,
                name,
                prompt,
                representative_skill,
                cron_expr,
                enabled,
            },
            FfiIntent::DeleteOfficeSchedule { schedule_id } => Self::DeleteOfficeSchedule { schedule_id },
            FfiIntent::RunOfficeScheduleNow { schedule_id } => Self::RunOfficeScheduleNow { schedule_id },
            FfiIntent::SetDeviceOfficeAccess { id, access } => Self::SetDeviceOfficeAccess { id, access },
        }
    }
}

/// JSON-deserializable inbound event envelope applied to `AppFacade::on_event`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FfiEvent {
    Connected,
    Disconnected { reason: String },
    Host { msg: Box<HostMsg> },
}

impl From<FfiEvent> for ClientEvent {
    fn from(v: FfiEvent) -> Self {
        match v {
            FfiEvent::Connected => Self::Connected,
            FfiEvent::Disconnected { reason } => Self::Disconnected(reason),
            FfiEvent::Host { msg } => Self::Host(*msg),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiDispatchResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ack: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn facade_error_code(err: &FacadeError) -> &'static str {
    match err {
        FacadeError::Disconnected => "disconnected",
        FacadeError::OfflineApprovalForbidden => "offline_approval_forbidden",
        FacadeError::NoActiveSession => "no_active_session",
        FacadeError::SessionCreationPending => "session_creation_pending",
        FacadeError::EmptyMessage => "empty_message",
        FacadeError::NoRunningTask => "no_running_task",
        FacadeError::SecretInFavoriteForbidden => "secret_in_favorite_forbidden",
        FacadeError::FavoriteNotFound => "favorite_not_found",
        FacadeError::OwnerOnlyForbidden => "owner_only_forbidden",
        FacadeError::InvalidInput(_) => "invalid_input",
    }
}

fn ack_label(ack: DispatchAck) -> String {
    match ack {
        DispatchAck::LocalStateChanged => "local_state_changed".into(),
        DispatchAck::NoOp => "no_op".into(),
        DispatchAck::CommandSent(id) => format!("command_sent:{id}"),
        DispatchAck::QuerySent(id) => format!("query_sent:{id}"),
    }
}

fn serialize_err(code: &str, message: impl Into<String>) -> String {
    let res = FfiDispatchResult { ok: false, ack: None, error_code: Some(code.into()), message: Some(message.into()) };
    serde_json::to_string(&res).unwrap_or_else(|_| r#"{"ok":false,"error_code":"serialization_failed"}"#.into())
}

// ============================================================================
// 3. FfiClientHandle (Panic-Safe JSON Facade Handle)
// ============================================================================

/// Offline no-op transport used when mobile shells boot before pairing/connecting.
#[derive(Debug, Default)]
pub struct OfflineTransport;

impl CommandTransport for OfflineTransport {
    fn send_command(&self, _cmd: Command) -> CommandId {
        Uuid::now_v7()
    }

    fn send_query(&self, _query: Query) -> Uuid {
        Uuid::now_v7()
    }
}

/// Panic-safe FFI handle wrapping `pao_client::facade::AppFacade`.
pub struct FfiClientHandle<T: CommandTransport = OfflineTransport> {
    facade: AppFacade<T>,
}

impl<T: CommandTransport> FfiClientHandle<T> {
    pub fn new(transport: Option<T>) -> Self {
        Self { facade: AppFacade::new(transport) }
    }

    pub fn facade(&self) -> &AppFacade<T> {
        &self.facade
    }

    pub fn facade_mut(&mut self) -> &mut AppFacade<T> {
        &mut self.facade
    }

    /// Dispatches a JSON-encoded [`FfiIntent`] and returns a JSON-encoded [`FfiDispatchResult`].
    pub fn dispatch_intent(&mut self, intent_json: &str) -> String {
        catch_unwind(AssertUnwindSafe(|| {
            let parsed: FfiIntent = match serde_json::from_str(intent_json) {
                Ok(v) => v,
                Err(e) => return serialize_err("invalid_intent_json", e.to_string()),
            };
            match self.facade.dispatch(parsed.into()) {
                Ok(ack) => {
                    let res =
                        FfiDispatchResult { ok: true, ack: Some(ack_label(ack)), error_code: None, message: None };
                    serde_json::to_string(&res).unwrap_or_else(|e| serialize_err("serialization_failed", e.to_string()))
                }
                Err(err) => serialize_err(facade_error_code(&err), err.to_string()),
            }
        }))
        .unwrap_or_else(|_| serialize_err("panic_caught", "unexpected panic in dispatch_intent"))
    }

    /// Returns a JSON-encoded [`FfiSnapshot`] of the current `AppFacade` state.
    pub fn snapshot_json(&self) -> String {
        catch_unwind(AssertUnwindSafe(|| {
            let snap = self.facade.snapshot();
            let dto = FfiSnapshot::from(&snap);
            serde_json::to_string(&dto).unwrap_or_else(|e| serialize_err("serialization_failed", e.to_string()))
        }))
        .unwrap_or_else(|_| serialize_err("panic_caught", "unexpected panic in snapshot_json"))
    }

    /// Applies a JSON-encoded [`FfiEvent`] to `AppFacade::on_event`.
    pub fn on_event_json(&mut self, event_json: &str) -> String {
        catch_unwind(AssertUnwindSafe(|| {
            let parsed: FfiEvent = match serde_json::from_str(event_json) {
                Ok(v) => v,
                Err(e) => return serialize_err("invalid_event_json", e.to_string()),
            };
            let ev: ClientEvent = parsed.into();
            self.facade.on_event(&ev);
            r#"{"ok":true}"#.into()
        }))
        .unwrap_or_else(|_| serialize_err("panic_caught", "unexpected panic in on_event_json"))
    }
}

// ============================================================================
// 4. Panic-Safe C ABI Entrypoints (Swift / Kotlin / UniFFI-ready)
// ============================================================================

fn into_c_string(s: String) -> *mut c_char {
    CString::new(s)
        .unwrap_or_else(|_| CString::new(r#"{"ok":false,"error_code":"nul_byte"}"#).expect("static json"))
        .into_raw()
}

/// Allocates a new offline [`FfiClientHandle`]. Caller must free with [`pao_ffi_destroy`].
#[unsafe(no_mangle)]
pub extern "C" fn pao_ffi_create_offline() -> *mut FfiClientHandle<OfflineTransport> {
    catch_unwind(|| Box::into_raw(Box::new(FfiClientHandle::new(None)))).unwrap_or(std::ptr::null_mut())
}

/// Frees a handle allocated by [`pao_ffi_create_offline`].
///
/// # Safety
/// `handle` must be null or a pointer previously returned by `pao_ffi_create_offline` and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pao_ffi_destroy(handle: *mut FfiClientHandle<OfflineTransport>) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !handle.is_null() {
            // SAFETY: caller guarantees valid unique ownership of handle.
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    }));
}

/// Dispatches a UTF-8 JSON intent string. Caller must free the returned string with [`pao_ffi_free_string`].
///
/// # Safety
/// `handle` must be a valid pointer to `FfiClientHandle` and `intent_json` a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pao_ffi_dispatch_intent(
    handle: *mut FfiClientHandle<OfflineTransport>,
    intent_json: *const c_char,
) -> *mut c_char {
    let out = catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || intent_json.is_null() {
            return serialize_err("null_pointer", "handle or intent_json was null");
        }
        // SAFETY: checked non-null; caller guarantees valid pointer lifetimes for the duration of the call.
        let handle = unsafe { &mut *handle };
        let Ok(raw) = unsafe { CStr::from_ptr(intent_json) }.to_str() else {
            return serialize_err("invalid_utf8", "intent_json was not valid UTF-8");
        };
        handle.dispatch_intent(raw)
    }))
    .unwrap_or_else(|_| serialize_err("panic_caught", "unexpected panic in C ABI dispatch_intent"));
    into_c_string(out)
}

/// Returns the current snapshot as a UTF-8 JSON string. Caller must free with [`pao_ffi_free_string`].
///
/// # Safety
/// `handle` must be a valid pointer to `FfiClientHandle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pao_ffi_snapshot_json(handle: *const FfiClientHandle<OfflineTransport>) -> *mut c_char {
    let out = catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() {
            return serialize_err("null_pointer", "handle was null");
        }
        // SAFETY: checked non-null; caller guarantees valid pointer for the duration of the call.
        let handle = unsafe { &*handle };
        handle.snapshot_json()
    }))
    .unwrap_or_else(|_| serialize_err("panic_caught", "unexpected panic in C ABI snapshot_json"));
    into_c_string(out)
}

/// Applies an inbound UTF-8 JSON event string. Caller must free with [`pao_ffi_free_string`].
///
/// # Safety
/// `handle` must be a valid pointer to `FfiClientHandle` and `event_json` a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pao_ffi_on_event_json(
    handle: *mut FfiClientHandle<OfflineTransport>,
    event_json: *const c_char,
) -> *mut c_char {
    let out = catch_unwind(AssertUnwindSafe(|| {
        if handle.is_null() || event_json.is_null() {
            return serialize_err("null_pointer", "handle or event_json was null");
        }
        // SAFETY: checked non-null; caller guarantees valid pointer lifetimes for the duration of the call.
        let handle = unsafe { &mut *handle };
        let Ok(raw) = unsafe { CStr::from_ptr(event_json) }.to_str() else {
            return serialize_err("invalid_utf8", "event_json was not valid UTF-8");
        };
        handle.on_event_json(raw)
    }))
    .unwrap_or_else(|_| serialize_err("panic_caught", "unexpected panic in C ABI on_event_json"));
    into_c_string(out)
}

/// Frees a string returned by any `pao_ffi_*` function.
///
/// # Safety
/// `ptr` must be null or a pointer returned by a `pao_ffi_*` function and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pao_ffi_free_string(ptr: *mut c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !ptr.is_null() {
            // SAFETY: caller guarantees pointer came from CString::into_raw.
            unsafe {
                drop(CString::from_raw(ptr));
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use pao_client::facade::UncertainPublishVm;
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct InMemoryCallback {
        store: Mutex<HashMap<(String, String), String>>,
    }

    impl InMemoryCallback {
        fn new() -> Self {
            Self { store: Mutex::new(HashMap::new()) }
        }
    }

    impl MobileKeyStoreCallback for InMemoryCallback {
        fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, String> {
            Ok(self.store.lock().unwrap().get(&(service.into(), account.into())).cloned())
        }

        fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
            self.store.lock().unwrap().insert((service.into(), account.into()), secret.into());
            Ok(())
        }
    }

    #[test]
    fn mobile_keystore_callback_bridges_vault_keystore() {
        let ks = CallbackKeyStore::new(InMemoryCallback::new());
        assert_eq!(ks.get("pao.mobile", "device-1").unwrap(), None);
        ks.set("pao.mobile", "device-1", "ephemeral-secret").unwrap();
        assert_eq!(ks.get("pao.mobile", "device-1").unwrap(), Some("ephemeral-secret".into()));
    }

    #[test]
    fn offline_approval_is_blocked_via_ffi() {
        let mut handle: FfiClientHandle<OfflineTransport> = FfiClientHandle::new(None);
        let intent = FfiIntent::RespondApproval {
            approval_id: Uuid::now_v7(),
            action_hash: "deadbeef".into(),
            response: ApprovalResponse::ApproveOnce,
        };
        let raw = handle.dispatch_intent(&serde_json::to_string(&intent).unwrap());
        let res: FfiDispatchResult = serde_json::from_str(&raw).unwrap();
        assert!(!res.ok);
        assert_eq!(res.error_code.as_deref(), Some("offline_approval_forbidden"));
    }

    #[test]
    fn prompt_favorite_secret_guard_blocks_credentials() {
        let mut handle: FfiClientHandle<OfflineTransport> = FfiClientHandle::new(None);
        let intent = FfiIntent::SavePromptFavorite {
            id: None,
            label: "Leaked key".into(),
            body: "Use Authorization: Bearer sk-ant-api03-secretvalue123456".into(),
            mode: FfiSessionMode::GeneralChat,
            pinned: false,
        };
        let raw = handle.dispatch_intent(&serde_json::to_string(&intent).unwrap());
        let res: FfiDispatchResult = serde_json::from_str(&raw).unwrap();
        assert!(!res.ok);
        assert_eq!(res.error_code.as_deref(), Some("secret_in_favorite_forbidden"));
    }

    #[test]
    fn s2_s5_s6_snapshot_json_roundtrip() {
        let mut handle: FfiClientHandle<OfflineTransport> = FfiClientHandle::new(None);

        // S2: update session filter & save a safe prompt favorite.
        let filter_res = handle.dispatch_intent(
            &serde_json::to_string(&FfiIntent::SetSessionFilter {
                query: "blog".into(),
                mode_filter: Some(FfiSessionMode::BlogPost),
                busy_only: true,
            })
            .unwrap(),
        );
        assert!(serde_json::from_str::<FfiDispatchResult>(&filter_res).unwrap().ok);

        let fav_res = handle.dispatch_intent(
            &serde_json::to_string(&FfiIntent::SavePromptFavorite {
                id: Some("fav-mobile-1".into()),
                label: "Daily summary".into(),
                body: "Summarize today's draft revisions".into(),
                mode: FfiSessionMode::BlogPost,
                pinned: true,
            })
            .unwrap(),
        );
        assert!(serde_json::from_str::<FfiDispatchResult>(&fav_res).unwrap().ok);

        // S5: inject an uncertain publish record into facade state.
        handle.facade_mut().set_uncertain_publishes(vec![UncertainPublishVm {
            id: "pub-uncertain-1".into(),
            channel: "naver_blog".into(),
            account_alias: "author-a".into(),
            revision_hash: "sha256:abc123".into(),
            summary: "Network timeout after submit; verify before retrying".into(),
        }]);

        // S6: transition media view to PreviewFallback and request host auth help.
        let fb_res = handle.dispatch_intent(&serde_json::to_string(&FfiIntent::SwitchToPreviewFallback).unwrap());
        assert!(serde_json::from_str::<FfiDispatchResult>(&fb_res).unwrap().ok);
        let auth_res = handle.dispatch_intent(
            &serde_json::to_string(&FfiIntent::RequestOwnerHostAuthHelp { reason: "2FA login required".into() })
                .unwrap(),
        );
        assert!(serde_json::from_str::<FfiDispatchResult>(&auth_res).unwrap().ok);

        // Snapshot JSON roundtrip verification.
        let json_str = handle.snapshot_json();
        let parsed: FfiSnapshot = serde_json::from_str(&json_str).unwrap();
        let reserialized = serde_json::to_string(&parsed).unwrap();
        let reparsed: FfiSnapshot = serde_json::from_str(&reserialized).unwrap();
        assert_eq!(parsed, reparsed);

        // Verify S2, S5, S6 projections survived roundtrip intact.
        assert_eq!(parsed.session_query, "blog");
        assert_eq!(parsed.session_mode_filter, Some(FfiSessionMode::BlogPost));
        assert!(parsed.session_busy_only);
        assert!(parsed.prompt_favorites.iter().any(|f| f.id == "fav-mobile-1" && f.pinned));
        assert_eq!(parsed.uncertain_publishes.len(), 1);
        assert_eq!(parsed.uncertain_publishes[0].id, "pub-uncertain-1");
        assert!(parsed.media_view.is_receive_only);
        assert!(parsed.media_view.auth_help_requested);
        assert_eq!(parsed.media_view.state, FfiMediaViewState::PausedSensitive);
    }

    #[test]
    fn c_abi_handle_lifecycle_and_null_safety() {
        // Null pointer safety.
        unsafe {
            let err_ptr = pao_ffi_snapshot_json(std::ptr::null());
            let err_str = CStr::from_ptr(err_ptr).to_str().unwrap().to_owned();
            pao_ffi_free_string(err_ptr);
            assert!(err_str.contains("null_pointer"));
        }

        // Full lifecycle.
        let handle = pao_ffi_create_offline();
        assert!(!handle.is_null());
        unsafe {
            let snap_ptr = pao_ffi_snapshot_json(handle);
            let snap_str = CStr::from_ptr(snap_ptr).to_str().unwrap().to_owned();
            pao_ffi_free_string(snap_ptr);
            let snap: FfiSnapshot = serde_json::from_str(&snap_str).unwrap();
            assert!(!snap.connected);

            let ev = CString::new(r#"{"type":"connected"}"#).unwrap();
            let ev_res_ptr = pao_ffi_on_event_json(handle, ev.as_ptr());
            let ev_res = CStr::from_ptr(ev_res_ptr).to_str().unwrap().to_owned();
            pao_ffi_free_string(ev_res_ptr);
            assert!(ev_res.contains(r#""ok":true"#));

            pao_ffi_destroy(handle);
        }
    }

    #[test]
    fn ffi_routing_preferences_backward_compatible_and_dispatchable() {
        let legacy_json = r#"{
            "appearance": "system",
            "default_session_mode": "orchestration",
            "default_model": null,
            "cellular_preview_fallback": true,
            "notifications_enabled": true
        }"#;
        let prefs: FfiUserPreferences = serde_json::from_str(legacy_json).unwrap();
        assert!(prefs.complex_plan_confirm);
        assert!(!prefs.cross_platform_fallback);
        assert!(prefs.cross_platform_priority.is_empty());

        let mut handle: FfiClientHandle<OfflineTransport> = FfiClientHandle::new(None);
        let intent = FfiIntent::UpdateRoutingPreferences {
            preferences: RoutingPreferencesWire {
                complex_plan_confirm: false,
                cross_platform_fallback: true,
                cross_platform_priority: vec!["claude-cli".into()],
            },
        };
        let raw = handle.dispatch_intent(&serde_json::to_string(&intent).unwrap());
        let res: FfiDispatchResult = serde_json::from_str(&raw).unwrap();
        assert!(res.ok);

        let snap: FfiSnapshot = serde_json::from_str(&handle.snapshot_json()).unwrap();
        assert!(!snap.user_preferences.complex_plan_confirm);
        assert!(snap.user_preferences.cross_platform_fallback);
        assert_eq!(snap.user_preferences.cross_platform_priority, vec!["claude-cli".to_string()]);
    }

    #[test]
    fn ffi_office_parity_and_guest_owner_guard() {
        let mut handle: FfiClientHandle<OfflineTransport> = FfiClientHandle::new(Some(OfflineTransport));
        let _ = handle.on_event_json(&serde_json::to_string(&FfiEvent::Connected).unwrap());

        let sec_res: FfiDispatchResult = serde_json::from_str(&handle.dispatch_intent(
            &serde_json::to_string(&FfiIntent::SelectSection { section: FfiSection::Office }).unwrap(),
        ))
        .unwrap();
        assert!(sec_res.ok);

        let tab_res: FfiDispatchResult = serde_json::from_str(&handle.dispatch_intent(
            &serde_json::to_string(&FfiIntent::SelectOfficeTab { tab: FfiOfficeTab::WorkStatus }).unwrap(),
        ))
        .unwrap();
        assert!(tab_res.ok);

        let filter_res: FfiDispatchResult = serde_json::from_str(
            &handle.dispatch_intent(
                &serde_json::to_string(&FfiIntent::SetOfficeTaskFilter { filter: FfiOfficeTaskFilter::AwaitingReview })
                    .unwrap(),
            ),
        )
        .unwrap();
        assert!(filter_res.ok);

        let office_ev = FfiEvent::Host {
            msg: Box::new(HostMsg::Event(pao_protocol::Event {
                seq: 1,
                id: Uuid::now_v7(),
                at: 0,
                session_id: Uuid::nil(),
                task_id: None,
                body: pao_protocol::EventBody::OfficeStateUpdated {
                    snapshot: OfficeSnapshotWire { total_pending_review: 2, ..Default::default() },
                },
            })),
        };
        let ev_res = handle.on_event_json(&serde_json::to_string(&office_ev).unwrap());
        assert!(ev_res.contains(r#""ok":true"#));

        let snap: FfiSnapshot = serde_json::from_str(&handle.snapshot_json()).unwrap();
        assert!(snap.is_owner);
        assert_eq!(snap.section, FfiSection::Office);
        assert_eq!(snap.office_tab, FfiOfficeTab::WorkStatus);
        assert_eq!(snap.office_task_filter, FfiOfficeTaskFilter::AwaitingReview);
        assert_eq!(snap.office_pending_review_count, 2);

        // Guest welcome flips is_owner to false and blocks Office mutations across FFI.
        let guest_welcome = FfiEvent::Host {
            msg: Box::new(HostMsg::Welcome {
                protocol: 1,
                latest_seq: 1,
                is_owner: false,
                office_access: OfficeAccessLevel::Off,
            }),
        };
        let _ = handle.on_event_json(&serde_json::to_string(&guest_welcome).unwrap());
        let guest_snap: FfiSnapshot = serde_json::from_str(&handle.snapshot_json()).unwrap();
        assert!(!guest_snap.is_owner);
        assert_eq!(guest_snap.office_access, OfficeAccessLevel::Off);
        assert_eq!(guest_snap.office, OfficeSnapshotWire::default());

        let blocked: FfiDispatchResult = serde_json::from_str(
            &handle.dispatch_intent(
                &serde_json::to_string(&FfiIntent::SaveOfficeRoom {
                    room_id: None,
                    name: "Blocked".into(),
                    description: "desc".into(),
                    avatar_key: "desk".into(),
                    skill_ids: vec![],
                })
                .unwrap(),
            ),
        )
        .unwrap();
        assert!(!blocked.ok);
        assert_eq!(blocked.error_code.as_deref(), Some("owner_only_forbidden"));

        // Non-owner cannot call SetDeviceOfficeAccess.
        let blocked_set: FfiDispatchResult = serde_json::from_str(
            &handle.dispatch_intent(
                &serde_json::to_string(&FfiIntent::SetDeviceOfficeAccess {
                    id: "dev-1".into(),
                    access: OfficeAccessLevel::Manage,
                })
                .unwrap(),
            ),
        )
        .unwrap();
        assert!(!blocked_set.ok);
        assert_eq!(blocked_set.error_code.as_deref(), Some("owner_only_forbidden"));

        // Live DeviceOfficeAccessChanged -> Manage unlocks SaveOfficeRoom across FFI.
        let upgrade_ev = FfiEvent::Host {
            msg: Box::new(HostMsg::Event(pao_protocol::Event {
                seq: 0,
                id: Uuid::now_v7(),
                at: 0,
                session_id: Uuid::nil(),
                task_id: None,
                body: pao_protocol::EventBody::DeviceOfficeAccessChanged {
                    device_id: "dev-self".into(),
                    access: OfficeAccessLevel::Manage,
                },
            })),
        };
        assert!(handle.on_event_json(&serde_json::to_string(&upgrade_ev).unwrap()).contains(r#""ok":true"#));
        let upgraded_snap: FfiSnapshot = serde_json::from_str(&handle.snapshot_json()).unwrap();
        assert_eq!(upgraded_snap.office_access, OfficeAccessLevel::Manage);

        let allowed: FfiDispatchResult = serde_json::from_str(
            &handle.dispatch_intent(
                &serde_json::to_string(&FfiIntent::SaveOfficeRoom {
                    room_id: None,
                    name: "Allowed".into(),
                    description: "desc".into(),
                    avatar_key: "desk".into(),
                    skill_ids: vec![],
                })
                .unwrap(),
            ),
        )
        .unwrap();
        assert!(allowed.ok);

        // Owner Welcome enables SetDeviceOfficeAccess and validates empty id -> invalid_input.
        let owner_welcome = FfiEvent::Host {
            msg: Box::new(HostMsg::Welcome {
                protocol: 1,
                latest_seq: 2,
                is_owner: true,
                office_access: OfficeAccessLevel::Manage,
            }),
        };
        let _ = handle.on_event_json(&serde_json::to_string(&owner_welcome).unwrap());
        let bad_id: FfiDispatchResult = serde_json::from_str(
            &handle.dispatch_intent(
                &serde_json::to_string(&FfiIntent::SetDeviceOfficeAccess {
                    id: "   ".into(),
                    access: OfficeAccessLevel::ReadOnly,
                })
                .unwrap(),
            ),
        )
        .unwrap();
        assert!(!bad_id.ok);
        assert_eq!(bad_id.error_code.as_deref(), Some("invalid_input"));

        let ok_set: FfiDispatchResult = serde_json::from_str(
            &handle.dispatch_intent(
                &serde_json::to_string(&FfiIntent::SetDeviceOfficeAccess {
                    id: "dev-1".into(),
                    access: OfficeAccessLevel::ReadOnly,
                })
                .unwrap(),
            ),
        )
        .unwrap();
        assert!(ok_set.ok);
        assert!(ok_set.ack.as_deref().is_some_and(|a| a.starts_with("query_sent:")));
    }

    #[test]
    fn ffi_snapshot_projects_auto_session_title_and_defaults_missing_office_access() {
        let mut handle: FfiClientHandle<OfflineTransport> = FfiClientHandle::new(Some(OfflineTransport));
        let sid = Uuid::now_v7();
        let tid = Uuid::now_v7();

        let created = FfiEvent::Host {
            msg: Box::new(HostMsg::Event(pao_protocol::Event {
                seq: 1,
                id: Uuid::now_v7(),
                at: 100,
                session_id: sid,
                task_id: None,
                body: pao_protocol::EventBody::SessionCreated {
                    agent: AgentKind::Claude,
                    model: Some("sonnet".into()),
                    workspace: "/work".into(),
                    parent_session_id: None,
                    hidden_from_sidebar: false,
                    office_room_id: None,
                },
            })),
        };
        assert!(handle.on_event_json(&serde_json::to_string(&created).unwrap()).contains(r#""ok":true"#));

        let prompt = FfiEvent::Host {
            msg: Box::new(HostMsg::Event(pao_protocol::Event {
                seq: 2,
                id: Uuid::now_v7(),
                at: 200,
                session_id: sid,
                task_id: Some(tid),
                body: pao_protocol::EventBody::TaskCreated { text: "### 주간 회의\n핵심 안건 정리".into() },
            })),
        };
        assert!(handle.on_event_json(&serde_json::to_string(&prompt).unwrap()).contains(r#""ok":true"#));

        let raw_snap = handle.snapshot_json();
        let snap: FfiSnapshot = serde_json::from_str(&raw_snap).unwrap();
        assert_eq!(snap.office_access, OfficeAccessLevel::Off);
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.sessions[0].title.as_deref(), Some("주간 회의 핵심 안건 정리"));

        // Legacy FfiSnapshot JSON omitting `office_access` deserializes cleanly with default Off.
        let mut val: serde_json::Value = serde_json::from_str(&raw_snap).unwrap();
        val.as_object_mut().unwrap().remove("office_access");
        let legacy: FfiSnapshot = serde_json::from_value(val).unwrap();
        assert_eq!(legacy.office_access, OfficeAccessLevel::Off);
    }
}
