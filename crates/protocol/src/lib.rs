//! Client ↔ Host wire types. See docs/PROTOCOL.md.
//! Rule: within a major version, only add fields (with `#[serde(default)]`) or variants.

pub use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
pub use uuid::Uuid;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MIN_PROTOCOL_VERSION: u16 = 1;

pub type SessionId = Uuid;
pub type TaskId = Uuid;
pub type ApprovalId = Uuid;
pub type CommandId = Uuid;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello {
        protocol: u16,
        min_protocol: u16,
        token: String,
        resume_from: Option<u64>,
    },
    Command {
        cmd_id: CommandId,
        cmd: Command,
    },
    /// Read/admin requests that don't change the event log.
    Query {
        query_id: Uuid,
        query: Query,
    },
    Ping,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Query {
    Devices,
    /// Start/stop live frames of the agent's browser tab for this connection (`UX-10@1`).
    /// No `QueryResult`: the answer is `HostMsg::BrowserFrame` / `BrowserIdle`.
    WatchBrowser {
        on: bool,
    },
    /// "Got the last frame, send the next" (no reply). One frame in flight at most, so a
    /// slow link lowers the frame rate instead of queueing frames in the relay.
    BrowserFrameAck,
    /// Owner only: a one-time pairing invite (JSON for the QR).
    CreateInvite,
    /// Owner only.
    RevokeDevice {
        id: String,
    },
    Skills,
    Accounts,
    Stats,
    /// A file produced in a session (must be inside that session's workspace).
    ReadArtifact {
        session_id: SessionId,
        path: PathBuf,
    },
    /// Owner only. Password `None` keeps the stored one. Secrets go to the encrypted vault.
    SaveAccount {
        account: AccountInfo,
        username: String,
        password: Option<String>,
    },
    /// Owner only.
    DeleteAccount {
        id: String,
    },
    /// Owner only. Stores or clears a Direct API key in the encrypted vault (`anthropic-direct`,
    /// `google-direct`, `raon-direct`, `openai-direct`). Empty `api_key` deletes the stored key.
    SaveProviderApiKey {
        profile_id: String,
        api_key: String,
    },
    /// Owner only. Install a skill from a local directory.
    InstallSkill {
        path: PathBuf,
    },
    /// Owner only. Enable or disable a skill.
    SetSkillEnabled {
        id: String,
        enabled: bool,
    },
    /// Lists caller's isolated personal favorites and owner-shared templates.
    PromptFavorites,
    /// Saves a personal favorite for the caller's author scope.
    SavePromptFavorite {
        id: String,
        label: String,
        body: String,
        mode: String,
        pinned: bool,
    },
    /// Deletes a prompt favorite owned by the caller.
    DeletePromptFavorite {
        id: String,
    },
    /// Lists registered provider profiles and fail-closed gate readiness.
    Providers,
    /// Probes live CLI/API quota snapshots on demand (`UX-06`, no background polling).
    RefreshProviderQuotas,
    /// Reads persisted runtime auto-routing preferences (`ORCH-09`, `ORCH-10`).
    RoutingPreferences,
    /// Lists pending uncertain publish intents requiring manual verification.
    UncertainPublishes,
    /// Reads the current AI Office snapshot (rooms, tasks, activity feed, schedules).
    OfficeState,
    /// Owner only. Updates a paired device's AI Office access level (`ORCH-15`).
    SetDeviceOfficeAccess {
        id: String,
        access: OfficeAccessLevel,
    },
    /// Compresses a session's conversation into sequential employee subtask steps (`UX-11`).
    CompressSessionForEmployee {
        session_id: SessionId,
    },
    /// Owner only. Toggles remote Mac local CLI control permission for a paired device (`ORCH-19`).
    SetDeviceLocalCliControl {
        id: String,
        enabled: bool,
    },
    /// Owner only. Toggles access to registered host accounts (`AI관리 > 계정`) for a paired device.
    SetDeviceAccountAccess {
        id: String,
        enabled: bool,
    },
    /// Lists Owner-approved recent Mac projects and default base directories (`UX-13`).
    ListLocalWorkspaces,
    /// Requests a short-lived, Upload-only (`media:import`) grant for streaming media to Clipflow.
    MediaUploadGrant,
    /// Reads evaluation metrics, recent runs, and improvement proposals for an AI Employee.
    OfficeEmployeeEval {
        schedule_id: String,
    },
    /// Lists recorded capability frontier (`IMPOSSIBLE.md`) entries.
    ListImpossibleEntries,
    /// Lists registered external HTTP MCP integrations (metadata + cached tools, never secrets).
    McpIntegrations,
    /// Owner only. Creates or updates an external HTTP MCP integration.
    /// `secret: None` keeps any stored secret; `Some("")` clears it.
    SaveMcpIntegration {
        integration: McpIntegrationInfo,
        #[serde(default)]
        secret: Option<String>,
    },
    /// Owner only. Deletes an external HTTP MCP integration and its Vault secret.
    DeleteMcpIntegration {
        id: String,
    },
    /// Owner only. Probes an external HTTP MCP integration (`initialize` + `tools/list`) and updates cached status.
    TestMcpIntegration {
        id: String,
    },
    /// Reads the Mac host execution policy (user-adjustable permissions & writable dirs).
    HostPolicy,
    /// Owner only. Saves the Mac host execution policy.
    SaveHostPolicy {
        policy: HostPolicy,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalWorkspaceEntry {
    pub label: String,
    pub path: String,
    /// `"recent"` or `"preset"`.
    pub kind: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueryResult {
    Devices {
        devices: Vec<DeviceInfo>,
    },
    Invite {
        json: String,
    },
    Done,
    Skills {
        skills: Vec<SkillInfo>,
    },
    Accounts {
        accounts: Vec<AccountInfo>,
    },
    Stats {
        stats: StatsInfo,
    },
    Artifact {
        artifact: ArtifactContent,
    },
    PromptFavorites {
        favorites: Vec<PromptFavoriteWire>,
    },
    Providers {
        providers: Vec<ProviderStatusWire>,
    },
    RoutingPreferences {
        preferences: RoutingPreferencesWire,
    },
    UncertainPublishes {
        publishes: Vec<UncertainPublishWire>,
    },
    OfficeState {
        snapshot: OfficeSnapshotWire,
    },
    EmployeeDraft {
        suggested_name: String,
        summary_prompt: String,
        subtasks: Vec<EmployeeSubtaskWire>,
        used_ai: bool,
    },
    LocalWorkspaces {
        recent: Vec<LocalWorkspaceEntry>,
        presets: Vec<LocalWorkspaceEntry>,
        home_dir: String,
    },
    MediaUploadGrant {
        upload_url: String,
        bearer_token: String,
        expires_in_secs: u64,
    },
    OfficeEmployeeEval {
        summary: EmployeeEvalSummaryWire,
        recent_runs: Vec<EmployeeRunRecordWire>,
        proposals: Vec<EmployeeImprovementProposalWire>,
    },
    ImpossibleEntries {
        entries: Vec<ImpossibleEntryWire>,
    },
    McpIntegrations {
        integrations: Vec<McpIntegrationInfo>,
    },
    McpTestResult {
        integration: McpIntegrationInfo,
    },
    HostPolicy {
        policy: HostPolicy,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptFavoriteWire {
    pub id: String,
    pub label: String,
    pub body: String,
    pub mode: String,
    pub pinned: bool,
    pub shared: bool,
}

/// Reserved per-platform model selector value enabling runtime Auto routing (`ORCH-07`).
pub const AUTO_MODEL_ID: &str = "auto";

/// Returns `true` when `model` requests platform-scoped automatic role/model routing.
pub fn is_auto_model(model: &str) -> bool {
    model.trim().eq_ignore_ascii_case(AUTO_MODEL_ID)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModelWire {
    pub model_id: String,
    pub label: String,
    /// `"candidate"` | `"verified"` | `"failed"` (`ADR-009`).
    pub verification: String,
    #[serde(default)]
    pub failure_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderQuotaBucketWire {
    pub label: String,
    pub window: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProviderQuotaStatusWire {
    pub supported: bool,
    pub summary: String,
    #[serde(default)]
    pub buckets: Vec<ProviderQuotaBucketWire>,
    #[serde(default)]
    pub pao_input_tokens: u64,
    #[serde(default)]
    pub pao_output_tokens: u64,
    /// Cumulative PAO-recorded cost in micro-USD (1 USD = 1_000_000).
    #[serde(default)]
    pub pao_cost_micros: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl ProviderQuotaStatusWire {
    pub fn pao_cost_usd(&self) -> f64 {
        self.pao_cost_micros as f64 / 1_000_000.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStatusWire {
    pub id: String,
    pub provider: String,
    pub runtime: String,
    pub billing: String,
    pub egress: String,
    pub gate_ready: bool,
    pub gate_reason: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub default_model: String,
    #[serde(default)]
    pub models: Vec<ProviderModelWire>,
    #[serde(default)]
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<ProviderQuotaStatusWire>,
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Default cumulative character threshold before automatic ~70% session compaction triggers.
pub const DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS: u32 = 24_000;

fn default_auto_compact_threshold_chars() -> u32 {
    DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS
}

/// Owner-configured runtime auto-routing & session compaction preferences (`ORCH-09`, `ORCH-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingPreferencesWire {
    /// When `true` (default), complex multi-step tasks propose a plan card for approval first.
    #[serde(default = "default_true")]
    pub complex_plan_confirm: bool,
    /// Opt-in cross-platform auto fallback when a platform exhausts all tiers. Default `false`.
    #[serde(default)]
    pub cross_platform_fallback: bool,
    /// Explicit priority list of approved profile IDs allowed for cross-platform fallback.
    #[serde(default)]
    pub cross_platform_priority: Vec<String>,
    /// Automatically compact long sessions into a structured core state + recent turns (~70% reduction).
    #[serde(default = "default_true")]
    pub auto_compact_enabled: bool,
    /// Cumulative character threshold that triggers automatic session compaction.
    #[serde(default = "default_auto_compact_threshold_chars")]
    pub auto_compact_threshold_chars: u32,
}

impl Default for RoutingPreferencesWire {
    fn default() -> Self {
        Self {
            complex_plan_confirm: true,
            cross_platform_fallback: false,
            cross_platform_priority: Vec::new(),
            auto_compact_enabled: true,
            auto_compact_threshold_chars: DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS,
        }
    }
}

/// Attribution metadata showing which role/model is handling or handled a turn (`ORCH-07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteAttributionWire {
    pub role_id: String,
    pub role_label: String,
    pub tier: String,
    pub profile_id: String,
    pub model: String,
    /// `"auto"` | `"manual"`
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downgraded_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_fallback_from: Option<String>,
}

/// Proposed step in a complex Auto workflow plan (`ORCH-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedStepWire {
    pub id: String,
    pub role_id: String,
    pub role_label: String,
    pub tier: String,
    pub profile_id: String,
    pub model: String,
    pub parallel_group: usize,
    pub summary: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UncertainPublishWire {
    pub id: String,
    pub channel: String,
    pub account_alias: String,
    pub revision_hash: String,
}

/// Live operational status of an AI Office room (`UX-07`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OfficeRoomStatus {
    #[default]
    Idle,
    Working,
    AwaitingReview,
    Blocked,
}

/// Lifecycle status of an AI Office task card (`UX-07`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OfficeTaskStatus {
    #[default]
    InProgress,
    AwaitingReview,
    OnHold,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfficeRoomWire {
    pub id: String,
    pub name: String,
    pub description: String,
    pub avatar_key: String,
    pub skill_ids: Vec<String>,
    pub is_default: bool,
    pub status: OfficeRoomStatus,
    pub status_bubble: String,
    pub pending_review_count: u32,
    pub active_task_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfficeSubtaskWire {
    pub id: String,
    pub task_id: String,
    pub title: String,
    pub assignee: String,
    pub done: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfficeTaskWire {
    pub id: String,
    pub room_id: String,
    pub title: String,
    pub status: OfficeTaskStatus,
    pub workflow_id: Option<WorkflowId>,
    pub session_id: Option<SessionId>,
    pub artifact_ids: Vec<String>,
    pub summary: String,
    pub subtasks: Vec<OfficeSubtaskWire>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfficeFeedItemWire {
    pub id: String,
    pub room_id: String,
    pub room_name: String,
    pub actor: String,
    pub message: String,
    pub level: String,
    pub at: DateTime<Utc>,
}

/// Sequential subtask step owned by an AI Office employee (`UX-11`, `ORCH-18`),
/// with collaboration-ready fields (`assignee_employee_id`, `depends_on`, I/O contracts).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EmployeeSubtaskWire {
    pub id: String,
    pub title: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_employee_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_contract: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_contract: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_check: Option<String>,
}

/// Aggregated evaluation & Validated Production metrics for an AI Employee.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EmployeeEvalSummaryWire {
    pub total_runs: u32,
    pub completed_runs: u32,
    pub failed_runs: u32,
    pub success_rate_pct: u8,
    pub avg_cost_micros: u64,
    pub avg_latency_ms: i64,
    pub consecutive_failures: u32,
    /// Slop meter: share of runs or applied proposals rejected / rolled back (0..=100).
    #[serde(default)]
    pub revert_rate_pct: u8,
    /// Mean time from review/proposal evidence to human decision in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean_decision_latency_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub kill_date_overdue: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub needs_improvement: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmployeeRunRecordWire {
    pub id: String,
    pub schedule_id: String,
    pub status: String,
    pub steps_completed: u32,
    pub steps_total: u32,
    pub tool_calls: u32,
    pub tool_errors: u32,
    pub approvals_asked: u32,
    pub approvals_rejected: u32,
    pub policy_denials: u32,
    pub cost_micros: u64,
    pub latency_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_latency_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub reverted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_summary: Option<String>,
    pub finished_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmployeeImprovementProposalWire {
    pub id: String,
    pub schedule_id: String,
    pub diagnosis: String,
    pub proposed_prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed_subtasks: Vec<EmployeeSubtaskWire>,
    pub previous_prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_subtasks: Vec<EmployeeSubtaskWire>,
    /// `"pending"` | `"applied"` | `"rolled_back"` | `"dismissed"`.
    pub status: String,
    pub used_ai: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpossibleEntryWire {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub model_or_runtime: String,
    pub failed_check: String,
    /// `"vague_goal"` | `"missing_check"` | `"model_limit"` | `"env_constraint"`.
    pub root_cause: String,
    /// `"open"` | `"solved"`.
    pub status: String,
    pub attempts: u32,
    pub last_tried_at: DateTime<Utc>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfficeScheduleWire {
    pub id: String,
    pub room_id: String,
    pub name: String,
    pub prompt: String,
    pub representative_skill: Option<String>,
    pub cron_expr: String,
    pub enabled: bool,
    pub last_run_at: Option<DateTime<Utc>>,
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
    pub last_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub avatar_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtasks: Vec<EmployeeSubtaskWire>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_running: bool,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub completed_steps: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub total_steps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_step_title: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub experimental: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kill_date: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_success_rate_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval_summary: Option<EmployeeEvalSummaryWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct OfficeSnapshotWire {
    pub rooms: Vec<OfficeRoomWire>,
    pub tasks: Vec<OfficeTaskWire>,
    pub feed: Vec<OfficeFeedItemWire>,
    pub schedules: Vec<OfficeScheduleWire>,
    pub total_pending_review: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ArtifactContent {
    pub path: PathBuf,
    pub size: u64,
    /// UTF-8 text (possibly truncated), or None for images/binary.
    pub text: Option<String>,
    /// PNG/JPEG/GIF bytes, base64, when small enough to send.
    pub image_base64: Option<String>,
    pub truncated: bool,
}

/// Per-device AI Office access scope granted by the Owner (`ORCH-15`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OfficeAccessLevel {
    #[default]
    Off,
    ReadOnly,
    Manage,
}

impl OfficeAccessLevel {
    pub fn is_off(&self) -> bool {
        matches!(self, Self::Off)
    }

    pub fn can_read(&self) -> bool {
        matches!(self, Self::ReadOnly | Self::Manage)
    }

    pub fn can_manage(&self) -> bool {
        matches!(self, Self::Manage)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub paired_at: i64,
    #[serde(default, skip_serializing_if = "OfficeAccessLevel::is_off")]
    pub office_access: OfficeAccessLevel,
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_cli_control: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub account_access: bool,
}

/// User-configurable Mac Host execution policy (configured in `AI 관리 → 기기`).
/// Hard security boundaries (`~/.pao`, Keychain, `~/.ssh`, `~/.aws`, browser sessions) remain
/// protected regardless of these switches.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HostPolicy {
    /// Extra directories outside the session workspace where sandboxed agents/employees may write or clean
    /// (e.g. `~/Downloads`, `~/Desktop`, `~/Documents`, `~/Library/Caches`, `~/.Trash`).
    #[serde(default)]
    pub extra_writable_dirs: Vec<String>,
    /// Auto-allow `rm -rf` without per-action 1-time confirmation.
    #[serde(default)]
    pub allow_rm_rf: bool,
    /// Allow non-dev AI Office rooms (ops/marketing/cleaners) to run `git_run` and `pkg_install`.
    #[serde(default)]
    pub allow_non_dev_git_and_pkg: bool,
    /// Auto-allow destructive git commands (`git clean -fd`, `git reset --hard`, `git push --force`, `git remote`).
    #[serde(default)]
    pub allow_git_destructive: bool,
    /// Auto-allow package installs & scripts (`brew`, `npm/pnpm/yarn run`, `allow_scripts`).
    #[serde(default)]
    pub allow_pkg_install_and_scripts: bool,
    /// Auto-allow `sudo` commands without 1-time confirmation.
    #[serde(default)]
    pub allow_sudo: bool,
    /// Auto-allow external publish actions (`blog_publish`, web publish buttons) without 1-time confirmation.
    #[serde(default)]
    pub allow_external_publish: bool,
    /// Allow agents/employees to edit/write inside the `personal-agent-os` self-repository.
    #[serde(default)]
    pub allow_self_repo_write: bool,
    /// Global master switch for external HTTP MCP tool calls (`ADR-033`).
    #[serde(default = "default_true")]
    pub allow_external_mcp: bool,
}

impl Default for HostPolicy {
    fn default() -> Self {
        Self {
            extra_writable_dirs: Vec::new(),
            allow_rm_rf: false,
            allow_non_dev_git_and_pkg: false,
            allow_git_destructive: false,
            allow_pkg_install_and_scripts: false,
            allow_sudo: false,
            allow_external_publish: false,
            allow_self_repo_write: false,
            allow_external_mcp: true,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SkillInfo {
    pub id: String,
    pub version: String,
    pub builtin: bool,
    pub description: String,
    pub allowed_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub representative: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companion_skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_room: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AccountInfo {
    pub id: String,
    pub service: String,
    pub alias: String,
    pub purpose: String,
    pub allowed_origins: Vec<String>,
}

/// Write/mutation policy for an external HTTP MCP integration (`ADR-033`).
/// Defaults to `Allow` so user-configured integrations work smoothly across all runtimes.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpWritePolicy {
    #[default]
    Allow,
    Ask,
    ReadOnly,
}

/// Authentication header mode for an external HTTP MCP server (`ADR-033`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpAuthKind {
    #[default]
    Bearer,
    None,
    Header,
}

/// Cached tool summary discovered via `tools/list` on an external MCP server (`ADR-033`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct McpToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Value>,
}

/// External HTTP MCP integration metadata shared between Host and Clients (`ADR-033`).
/// Secrets are NEVER included; `has_secret` reports whether Vault holds a credential.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct McpIntegrationInfo {
    pub id: String,
    /// Preset key: `"github"`, `"figma"`, `"figma-local"`, `"clipflow"`, or `"custom"`.
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub display_name: String,
    pub url: String,
    #[serde(default)]
    pub auth_kind: McpAuthKind,
    /// Custom header name when `auth_kind == McpAuthKind::Header` (e.g. `"X-API-Key"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub write_policy: McpWritePolicy,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default)]
    pub cached_tools: Vec<McpToolInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct StatsInfo {
    pub tasks: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub interrupted: u64,
    pub tool_calls: u64,
    pub approvals_asked: u64,
    pub approvals_rejected: u64,
    pub policy_denials: u64,
    pub cost_usd: f64,
    pub mean_latency_ms: Option<i64>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum HostMsg {
    Welcome {
        protocol: u16,
        latest_seq: u64,
        #[serde(default = "default_true", skip_serializing_if = "is_true")]
        is_owner: bool,
        #[serde(default, skip_serializing_if = "OfficeAccessLevel::is_off")]
        office_access: OfficeAccessLevel,
        #[serde(default, skip_serializing_if = "is_false")]
        local_cli_control: bool,
    },
    Event(Event),
    /// Live text stream. Not persisted, no seq; the finished text arrives as `AgentMessage`.
    Delta {
        session_id: SessionId,
        task_id: TaskId,
        text: String,
    },
    /// Live JPEG frame of the agent's browser tab, only while this connection watches.
    /// Not persisted, no seq, never sent to a model (`UX-10@1`).
    BrowserFrame {
        session_id: SessionId,
        title: String,
        url: String,
        jpeg_base64: String,
    },
    /// Watching, but no agent browser tab is open.
    BrowserIdle,
    CommandResult {
        cmd_id: CommandId,
        outcome: Outcome,
    },
    QueryResult {
        query_id: Uuid,
        result: QueryResult,
    },
    Pong,
    Error {
        code: ErrorCode,
        message: String,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    CreateSession {
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
    },
    /// Starts a task. Respawns the agent with its resume token if the process is gone.
    SendMessage {
        session_id: SessionId,
        text: String,
    },
    RespondApproval {
        approval_id: ApprovalId,
        action_hash: String,
        response: ApprovalResponse,
    },
    /// Kills the agent process; the session resumes on the next message.
    Cancel {
        task_id: TaskId,
    },
    /// Stops the agent (closing the browser tabs it opened) and archives the session.
    CloseSession {
        session_id: SessionId,
    },
    /// Changes the model for an existing session. Takes effect on the next message.
    SetModel {
        session_id: SessionId,
        model: Option<String>,
    },
    /// Switches an existing session to a different provider profile/runtime (`ADR-028`).
    SwitchProvider {
        session_id: SessionId,
        profile_id: String,
        model: Option<String>,
    },
    /// Deletes a file the session produced. Only files inside its workspace.
    DeleteArtifact {
        session_id: SessionId,
        path: PathBuf,
    },
    EmergencyStop,
    RunWorkflow {
        workflow: WorkflowSpec,
    },
    CancelWorkflow {
        workflow_id: WorkflowId,
    },
    /// Updates runtime auto-routing preferences (`ORCH-09`, `ORCH-10`).
    UpdateRoutingPreferences {
        preferences: RoutingPreferencesWire,
    },
    /// Approves or cancels a proposed complex Auto workflow plan (`ORCH-10`).
    RespondWorkflowPlan {
        session_id: SessionId,
        plan_id: String,
        approve: bool,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar_key: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        subtasks: Vec<EmployeeSubtaskWire>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        favorite: Option<bool>,
    },
    DeleteOfficeSchedule {
        schedule_id: String,
    },
    RunOfficeScheduleNow {
        schedule_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<SessionId>,
    },
    /// Explicitly terminates an active or paused AI Office employee run on `session_id`
    /// so the user can return to normal chat without employee reply interception.
    CancelEmployeeRun {
        session_id: SessionId,
    },
    ProposeEmployeeImprovement {
        schedule_id: String,
    },
    ApplyEmployeeImprovement {
        proposal_id: String,
    },
    RollbackEmployeeRevision {
        proposal_id: String,
    },
    DismissEmployeeImprovement {
        proposal_id: String,
    },
    RecordImpossibleEntry {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule_id: Option<String>,
        title: String,
        prompt: String,
        model_or_runtime: String,
        failed_check: String,
        root_cause: String,
    },
    RerunImpossibleEntry {
        entry_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    RetireExperimentalEmployee {
        schedule_id: String,
        reason: String,
    },
}

pub type WorkflowId = Uuid;

/// A DAG of agent tasks. Untrusted input (may come from an AI): the host validates
/// it (pao_core::validate_workflow) and every step's tools still need approval.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct WorkflowSpec {
    pub name: String,
    pub workspace: PathBuf,
    pub steps: Vec<StepSpec>,
    #[serde(default = "default_parallel")]
    pub max_parallel: u8,
    /// Stop the workflow once summed agent cost exceeds this.
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_agent")]
    pub agent: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub batch_approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub office_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub office_task_id: Option<String>,
}

fn default_parallel() -> u8 {
    2
}

fn default_agent() -> AgentKind {
    AgentKind::Claude
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct StepSpec {
    pub id: String,
    pub prompt: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Run in its own git worktree (branch `pao/<workflow>/<step>`).
    #[serde(default)]
    pub isolate: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentKind>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StepState {
    Pending,
    Running {
        session_id: SessionId,
        task_id: TaskId,
        workspace: PathBuf,
    },
    Done,
    Failed {
        reason: String,
    },
    /// Not run: a dependency failed, the workflow was cancelled, or the budget ran out.
    Skipped {
        reason: String,
    },
}

impl StepState {
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Done | Self::Failed { .. } | Self::Skipped { .. })
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApprovalResponse {
    ApproveOnce,
    /// Allow this tool for the rest of the session.
    ApproveForSession,
    Reject {
        reason: Option<String>,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    #[default]
    Claude,
    Agy,
    Codex,
    /// Scripted fake agent for tests.
    Mock,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outcome {
    Ok { session_id: Option<SessionId>, task_id: Option<TaskId> },
    Err { code: ErrorCode, message: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    UnsupportedProtocol,
    BadRequest,
    NotFound,
    InvalidState,
    ApprovalMismatch,
    AgentFailed,
    Internal,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Event {
    /// Host-global, strictly increasing. Clients resume with the last seq they applied.
    pub seq: u64,
    pub id: Uuid,
    /// Unix millis.
    pub at: i64,
    pub session_id: SessionId,
    pub task_id: Option<TaskId>,
    pub body: EventBody,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventBody {
    SessionCreated {
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_session_id: Option<SessionId>,
        #[serde(default, skip_serializing_if = "is_false")]
        hidden_from_sidebar: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        office_room_id: Option<String>,
    },
    /// Agent process started; `resume_token` is the CLI's own session id.
    AgentAttached {
        resume_token: Option<String>,
    },
    AgentExited {
        code: Option<i32>,
    },
    TaskCreated {
        text: String,
    },
    TaskStateChanged {
        state: TaskState,
    },
    AgentMessage {
        text: String,
    },
    ToolStarted {
        call_id: String,
        name: String,
        input: Value,
    },
    ToolFinished {
        call_id: String,
        ok: bool,
        output: String,
    },
    ApprovalRequested(ApprovalRequest),
    ApprovalResolved {
        approval_id: ApprovalId,
        resolution: Resolution,
    },
    /// Decided by policy without asking the user (audit trail).
    PolicyDecision {
        tool: String,
        allowed: bool,
        reason: String,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        cost_usd: Option<f64>,
    },
    SessionClosed,
    /// Model changed for an existing session.
    ModelChanged {
        model: Option<String>,
    },
    /// Provider profile / runtime switched for an existing session (`ADR-028`).
    ProviderChanged {
        profile_id: String,
        agent: AgentKind,
        model: Option<String>,
        #[serde(default)]
        handoff_messages: u32,
    },
    /// `requested` is the path as the client knew it, `path` the resolved one.
    ArtifactDeleted {
        requested: PathBuf,
        path: PathBuf,
    },
    /// Workflow events use the workflow id as `session_id`.
    WorkflowStarted {
        spec: WorkflowSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_session_id: Option<SessionId>,
        #[serde(default, skip_serializing_if = "is_false")]
        batch_approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        office_room_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        office_task_id: Option<String>,
    },
    WorkflowStepChanged {
        step_id: String,
        state: StepState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifact_ids: Vec<String>,
    },
    WorkflowFinished {
        ok: bool,
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        awaiting_review: bool,
    },
    /// The agent loaded a skill; its `allowed_tools` now bound this turn.
    SkillActivated {
        skill_id: String,
        version: String,
        allowed_tools: Vec<String>,
    },
    /// Records the assigned role, tier, model, and current activity for a turn (`ORCH-07`).
    RouteAssigned {
        attribution: RouteAttributionWire,
    },
    /// Proposes a multi-step plan before running a complex Auto request (`ORCH-10`).
    WorkflowPlanProposed {
        plan_id: String,
        title: String,
        steps: Vec<PlannedStepWire>,
        requires_confirmation: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        batch_approval_notice: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        representative_skill: Option<String>,
    },
    /// Records Owner confirmation or cancellation of a proposed workflow plan (`ORCH-10`).
    WorkflowPlanResolved {
        plan_id: String,
        approved: bool,
    },
    /// Broadcasts an updated AI Office snapshot (`UX-07`).
    OfficeStateUpdated {
        snapshot: OfficeSnapshotWire,
    },
    /// Records an Owner change to a paired device's AI Office access level (`ORCH-15`).
    DeviceOfficeAccessChanged {
        device_id: String,
        access: OfficeAccessLevel,
    },
    /// Records an Owner change to a paired device's remote local CLI control permission (`ORCH-19`).
    DeviceLocalCliControlChanged {
        device_id: String,
        enabled: bool,
    },
    /// Records an Owner change to a paired device's registered account access permission.
    DeviceAccountAccessChanged {
        device_id: String,
        enabled: bool,
    },
    /// Alerts the user about background employee questions, approvals, completion, or failure (`UX-12`).
    SessionAlert {
        kind: SessionAlertKind,
        title: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        employee_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        room_id: Option<String>,
    },
    /// Records automatic rolling context compaction for a long session (structured core state + recent turns).
    SessionCompacted {
        compacted_messages: u32,
        retained_messages: u32,
        original_chars: u32,
        compacted_chars: u32,
        summary: String,
        #[serde(default)]
        used_ai: bool,
    },
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionAlertKind {
    NeedsInput,
    NeedsApproval,
    Completed,
    Failed,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Planning,
    Running,
    WaitingForApproval {
        approval_id: ApprovalId,
    },
    WaitingForInput,
    Paused,
    Retrying {
        attempt: u32,
    },
    Recovering,
    Completed,
    Failed {
        reason: String,
    },
    Cancelled,
    /// Host restarted or agent died mid-task. Never auto-resumed.
    Interrupted,
}

impl TaskState {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed { .. } | Self::Cancelled)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    pub approval_id: ApprovalId,
    pub task_id: TaskId,
    pub tool: String,
    pub input: Value,
    pub risk: Risk,
    /// Hex SHA-256 over the canonical JSON of (approval_id, task_id, tool, input).
    /// The response must echo it, so an approval can't be applied to a changed action.
    pub action_hash: String,
    /// Unix millis. Past this the host denies.
    pub expires_at: i64,
    /// Optional security/risk warning displayed alongside the approval prompt (`ORCH-20`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Resolution {
    Approved,
    ApprovedForSession,
    Rejected {
        reason: Option<String>,
    },
    Expired,
    /// Task was cancelled/interrupted while waiting.
    Abandoned,
}
