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

use crate::{ClientEvent, Connection, Item, Session, State, TurnMetrics, WorkflowView};
use pao_protocol::*;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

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

/// Design-agnostic top-level navigation section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSection {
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

/// Active sub-tab inside the AI Office section (`UX-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeTab {
    #[default]
    Office,
    WorkStatus,
    Schedules,
}

impl OfficeTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Office => "사무실",
            Self::WorkStatus => "업무 현황",
            Self::Schedules => "정기 업무",
        }
    }
}

/// Task status filter for AI Office work status lists (`UX-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeTaskFilter {
    InProgress,
    AwaitingReview,
    OnHold,
    Done,
    #[default]
    All,
}

impl OfficeTaskFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "전체",
            Self::InProgress => "진행 중",
            Self::AwaitingReview => "검토 필요",
            Self::OnHold => "보류",
            Self::Done => "완료",
        }
    }

    pub fn matches(self, status: OfficeTaskStatus) -> bool {
        match self {
            Self::All => true,
            Self::InProgress => status == OfficeTaskStatus::InProgress,
            Self::AwaitingReview => status == OfficeTaskStatus::AwaitingReview,
            Self::OnHold => status == OfficeTaskStatus::OnHold,
            Self::Done => status == OfficeTaskStatus::Done,
        }
    }
}

/// User-selected visual appearance preference (`Personal Settings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "시스템",
            Self::Light => "라이트",
            Self::Dark => "다크",
        }
    }
}

/// Default number of latest chat transcript items rendered per page (`UX-05`, `D-011`).
pub const DEFAULT_CHAT_PAGE_SIZE: usize = 30;

/// Task/conversation mode for a session (`S2`/`S3` & `Personal Settings`, `ORCH-05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SessionMode {
    #[default]
    Orchestration,
    GeneralChat,
    BrowserTask,
    BlogPost,
}

impl SessionMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Orchestration => "오케스트레이션",
            Self::BrowserTask => "웹(ego-browser)",
            Self::GeneralChat => "일반 대화",
            Self::BlogPost => "블로그",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Orchestration => "오케스트",
            Self::BrowserTask => "웹작업",
            Self::GeneralChat => "일반",
            Self::BlogPost => "블로그",
        }
    }

    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Orchestration => "orchestration",
            Self::GeneralChat => "general_chat",
            Self::BrowserTask => "browser_task",
            Self::BlogPost => "blog_post",
        }
    }

    pub fn from_wire_str(raw: &str) -> Self {
        match raw {
            "orchestration" => Self::Orchestration,
            "general_chat" => Self::GeneralChat,
            "browser_task" => Self::BrowserTask,
            "blog_post" => Self::BlogPost,
            _ => Self::Orchestration,
        }
    }
}

/// Outcome of classifying a prompt under `SessionMode::Orchestration` (`ORCH-05`, `D-006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentClassification {
    Matched(SessionMode),
    Ambiguous { question: String },
}

/// Classifies an orchestration prompt into a concrete `SessionMode`, or returns an explicit
/// clarifying question when the input is vague, too short, or spans conflicting modes (`ORCH-05`).
pub fn classify_orchestration_intent(input: &str) -> IntentClassification {
    let trimmed = input.trim();
    let lower = trimmed.to_lowercase();

    let ask_back = || {
        IntentClassification::Ambiguous {
        question: "어떤 작업 모드로 진행할까요? (웹 작업 / 블로그 작성 / 일반 대화·코드) 원하는 작업 내용을 한 줄로 알려주세요."
            .to_string(),
    }
    };

    if trimmed.is_empty() {
        return ask_back();
    }

    const GENERIC_INPUTS: &[&str] = &[
        "해줘",
        "처리해",
        "처리해줘",
        "이거 처리해",
        "이거 해줘",
        "부탁해",
        "부탁해줘",
        "도와줘",
        "진행해",
        "시작해",
        "알아서 해줘",
        "do it",
        "help",
        "please",
    ];
    if GENERIC_INPUTS.iter().any(|g| lower == *g) {
        return ask_back();
    }

    const BROWSER_CUES: &[&str] = &[
        "http://",
        "https://",
        "ego-browser",
        "/browser",
        "브라우저",
        "웹",
        "사이트",
        "페이지",
        "크롤링",
        "스크래핑",
        "최저가",
        "쇼핑몰",
        "관전",
        "spectate",
        "browser",
        "website",
        "webpage",
        "scrape",
        "crawl",
        "url",
    ];
    const BLOG_CUES: &[&str] = &[
        "/naver-blog",
        "블로그",
        "포스팅",
        "포스트",
        "티스토리",
        "글 작성",
        "글 써",
        "초안",
        "원고",
        "아티클",
        "기사",
        "blog",
        "article",
        "draft",
        "publish",
    ];
    const GENERAL_CUES: &[&str] = &[
        "코드",
        "버그",
        "리팩터",
        "리팩토링",
        "테스트",
        "함수",
        "컴파일",
        "설명해",
        "알려줘",
        "질문",
        "요약해",
        "번역",
        "비교해",
        "정리해",
        "rust",
        "cargo",
        "git",
        "sql",
        "api",
        "code",
        "bug",
        "refactor",
        "test",
        "explain",
        "summarize",
        "translate",
        "chat",
    ];

    let has_browser = BROWSER_CUES.iter().any(|cue| lower.contains(cue));
    let has_blog = BLOG_CUES.iter().any(|cue| lower.contains(cue));
    let has_general = GENERAL_CUES.iter().any(|cue| lower.contains(cue));

    match (has_browser, has_blog, has_general) {
        (true, false, _) => IntentClassification::Matched(SessionMode::BrowserTask),
        (false, true, _) => IntentClassification::Matched(SessionMode::BlogPost),
        (false, false, true) => IntentClassification::Matched(SessionMode::GeneralChat),
        _ => ask_back(),
    }
}

/// Automatically assigns a concrete `SessionMode` from the user's opening prompt without
/// blocking free-form conversation: clear browser/blog cues route to their specialized modes,
/// and all other prompts default cleanly to `SessionMode::GeneralChat`.
pub fn auto_assign_session_mode(input: &str) -> SessionMode {
    match classify_orchestration_intent(input) {
        IntentClassification::Matched(mode) => mode,
        IntentClassification::Ambiguous { .. } => SessionMode::GeneralChat,
    }
}

/// Derives a concise sidebar session title from the user's first prompt (`UX-08`).
///
/// Streams characters in O(1) memory, skipping control characters, collapsing whitespace to single
/// spaces, stripping repeated leading markdown prefix tokens (`#`, `-`, `*`, `>`), stopping after 33
/// Unicode scalar characters, returning `None` when nothing meaningful remains, and truncating >32
/// characters cleanly to 31 chars + `'…'`.
pub fn auto_session_title_from_prompt(prompt: &str) -> Option<String> {
    const MAX_CHARS: usize = 32;
    let mut out = String::new();
    let mut char_count = 0usize;
    let mut started = false;
    let mut pending_space = false;
    let mut overflow = false;

    for c in prompt.chars() {
        if c.is_whitespace() {
            if started {
                pending_space = true;
            }
            continue;
        }
        if c.is_control() {
            continue;
        }
        if !started {
            if matches!(c, '#' | '-' | '*' | '>') {
                continue;
            }
            started = true;
        }
        if pending_space {
            pending_space = false;
            if char_count == MAX_CHARS {
                overflow = true;
                break;
            }
            out.push(' ');
            char_count += 1;
        }
        if char_count == MAX_CHARS {
            overflow = true;
            break;
        }
        out.push(c);
        char_count += 1;
    }

    if out.is_empty() {
        return None;
    }
    if overflow {
        let mut prefix: String = out.chars().take(MAX_CHARS - 1).collect();
        let trimmed_len = prefix.trim_end().len();
        prefix.truncate(trimmed_len);
        prefix.push('…');
        Some(prefix)
    } else {
        Some(out)
    }
}

fn first_user_prompt_title(s: &Session) -> Option<String> {
    s.items.iter().find_map(|item| match item {
        Item::User(text) => auto_session_title_from_prompt(text),
        _ => None,
    })
}

/// Returns `true` for internal workflow step sessions that must stay hidden from the
/// user's chat sidebar (`ORCH-12`), including legacy persisted `[Workflow "..."]` sessions.
fn is_sidebar_hidden(s: &Session) -> bool {
    if s.hidden_from_sidebar {
        return true;
    }
    s.items.iter().find_map(|item| match item {
        Item::User(text) => Some(text.trim_start().starts_with("[Workflow \"")),
        _ => None,
    }) == Some(true)
}

/// Quick-insert prompt or slash-skill favorite (`POL-UI-03`).
/// Clicking a favorite only inserts `body` into the composer and never auto-sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptFavoriteVm {
    pub id: String,
    pub label: String,
    pub body: String,
    pub mode: SessionMode,
    pub pinned: bool,
}

/// Device-local non-sensitive user preferences (`Personal Settings`, `ORCH-09`, `ORCH-10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPreferencesVm {
    pub appearance: AppearanceMode,
    pub default_session_mode: SessionMode,
    pub default_agent: AgentKind,
    pub default_model: Option<String>,
    pub cellular_preview_fallback: bool,
    pub notifications_enabled: bool,
    /// When `true` (default), complex multi-step Auto tasks propose a plan card for confirmation (`ORCH-10`).
    pub complex_plan_confirm: bool,
    /// Opt-in cross-platform auto fallback when a platform exhausts all tiers (`ORCH-09`). Default `false`.
    pub cross_platform_fallback: bool,
    /// Explicit priority list of approved profile IDs allowed for cross-platform fallback (`ORCH-09`).
    pub cross_platform_priority: Vec<String>,
    /// Automatically compact long sessions into a structured core state + recent turns.
    pub auto_compact_enabled: bool,
    /// Cumulative character threshold triggering automatic session compaction.
    pub auto_compact_threshold_chars: u32,
}

impl Default for UserPreferencesVm {
    fn default() -> Self {
        Self {
            appearance: AppearanceMode::System,
            default_session_mode: SessionMode::Orchestration,
            default_agent: AgentKind::Claude,
            default_model: None,
            cellular_preview_fallback: true,
            notifications_enabled: true,
            complex_plan_confirm: true,
            cross_platform_fallback: false,
            cross_platform_priority: Vec::new(),
            auto_compact_enabled: true,
            auto_compact_threshold_chars: DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS,
        }
    }
}

impl UserPreferencesVm {
    /// Extracts the host-synced runtime auto-routing preferences slice (`ORCH-09`, `ORCH-10`).
    pub fn routing_preferences(&self) -> RoutingPreferencesWire {
        RoutingPreferencesWire {
            complex_plan_confirm: self.complex_plan_confirm,
            cross_platform_fallback: self.cross_platform_fallback,
            cross_platform_priority: self.cross_platform_priority.clone(),
            auto_compact_enabled: self.auto_compact_enabled,
            auto_compact_threshold_chars: self.auto_compact_threshold_chars,
        }
    }

    /// Synchronizes host-provided runtime auto-routing preferences into this view model.
    pub fn apply_routing_preferences(&mut self, prefs: &RoutingPreferencesWire) {
        self.complex_plan_confirm = prefs.complex_plan_confirm;
        self.cross_platform_fallback = prefs.cross_platform_fallback;
        self.cross_platform_priority = prefs.cross_platform_priority.clone();
        self.auto_compact_enabled = prefs.auto_compact_enabled;
        self.auto_compact_threshold_chars = prefs.auto_compact_threshold_chars;
    }
}

/// Human-readable display name for an [`AgentKind`] across desktop and mobile UIs.
pub fn agent_display_label(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "Claude Code",
        AgentKind::Agy => "Antigravity (agy)",
        AgentKind::Codex => "Codex CLI",
        AgentKind::Mock => "Mock",
    }
}

/// Compact pill label for an [`AgentKind`].
pub fn agent_short_label(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "Claude",
        AgentKind::Agy => "agy",
        AgentKind::Codex => "Codex",
        AgentKind::Mock => "Mock",
    }
}

/// Rejects API keys, bearer tokens, and inline passwords in `PromptFavoriteVm` (`POL-UI-03`).
pub fn contains_secret_pattern(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const FORBIDDEN: &[&str] = &[
        "sk-ant-",
        "sk-proj-",
        "sk-live-",
        "bearer ",
        "bearer\t",
        "password=",
        "passwd=",
        "pwd=",
        "secret=",
        "api_key=",
        "apikey=",
        "access_token=",
        "refresh_token=",
        "-----begin ",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
    ];
    FORBIDDEN.iter().any(|pat| lower.contains(pat))
}

/// Formats the canonical `PromptFavorite` label for a hired AI Office employee.
pub fn employee_favorite_label(room_name: &str, employee_name: &str) -> String {
    let clean_room = room_name.trim();
    let clean_emp = employee_name.trim();
    if clean_room.is_empty() { format!("직원: {clean_emp}") } else { format!("직원({clean_room}): {clean_emp}") }
}

/// Returns `true` when a `PromptFavoriteVm` label represents a hired AI Office employee.
pub fn is_employee_favorite_label(label: &str) -> bool {
    let trimmed = label.trim();
    trimmed.starts_with("직원(") || trimmed.starts_with("직원:")
}

/// Extracts a suggested employee name and structured Korean work manual from a chat session's
/// items (`ORCH-14` / "채팅에서 바로 직원 고용"). Secret-matching lines are redacted automatically.
pub fn extract_employee_manual_from_items(title: Option<&str>, items: &[Item]) -> (String, String) {
    let sanitize_lines = |raw: &str| -> String {
        raw.lines()
            .map(|line| {
                if contains_secret_pattern(line) {
                    "[보안상 제외된 민감 정보]".to_string()
                } else {
                    line.trim_end().to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    };

    let user_prompts: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            Item::User(text) => {
                let cleaned = sanitize_lines(text);
                (!cleaned.is_empty()).then_some(cleaned)
            }
            _ => None,
        })
        .collect();

    let suggested_name = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(ToString::to_string)
        .or_else(|| user_prompts.first().and_then(|first| auto_session_title_from_prompt(first)))
        .unwrap_or_else(|| "새 AI 직원".to_string());

    let mut sections: Vec<String> = Vec::new();
    if let Some((first, rest)) = user_prompts.split_first() {
        sections.push(format!("[직원 역할 및 핵심 지침]\n{first}"));
        if !rest.is_empty() {
            let followups = rest
                .iter()
                .enumerate()
                .map(|(idx, text)| format!("{}. {}", idx + 1, text))
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!("[대화 중 반영된 수정·선호 사항]\n{followups}"));
        }
    }

    if let Some(last_assistant) = items.iter().rev().find_map(|item| match item {
        Item::Assistant(text) => {
            let cleaned = sanitize_lines(text);
            (!cleaned.is_empty()).then_some(cleaned)
        }
        _ => None,
    }) {
        let mut preview: String = last_assistant.chars().take(400).collect();
        if last_assistant.chars().count() > 400 {
            preview.push('…');
        }
        sections.push(format!("[기대 출력 형식·톤 참고]\n{preview}"));
    }

    let manual = if sections.is_empty() {
        format!("[직원 역할 및 핵심 지침]\n{suggested_name} 업무를 수행합니다.")
    } else {
        sections.join("\n\n")
    };
    (suggested_name, manual)
}

/// Built-in starter favorites for common web, chat, and blog workflows (`POL-UI-03`).
pub fn default_prompt_favorites() -> Vec<PromptFavoriteVm> {
    vec![
        PromptFavoriteVm {
            id: "fav-web-lowest-price".into(),
            label: "웹 최저가 비교".into(),
            body: "지정한 쇼핑몰에서 상품 모델명 기준 최저가와 배송 조건을 비교 표로 정리해줘: ".into(),
            mode: SessionMode::BrowserTask,
            pinned: true,
        },
        PromptFavoriteVm {
            id: "fav-web-page-summary".into(),
            label: "웹 페이지 요약".into(),
            body: "아래 웹 페이지의 핵심 사실과 기준일·이용 조건을 원출처 중심으로 요약해줘: ".into(),
            mode: SessionMode::BrowserTask,
            pinned: true,
        },
        PromptFavoriteVm {
            id: "fav-skill-browser-operator".into(),
            label: "/browser-operator".into(),
            body: "/browser-operator ".into(),
            mode: SessionMode::BrowserTask,
            pinned: true,
        },
        PromptFavoriteVm {
            id: "fav-skill-naver-blog".into(),
            label: "/naver-blog".into(),
            body: "/naver-blog ".into(),
            mode: SessionMode::BlogPost,
            pinned: true,
        },
    ]
}

/// Unidirectional user intents accepted by `AppFacade`.
#[derive(Debug, Clone, PartialEq)]
pub enum AppIntent {
    SelectSection(AppSection),
    SelectSession(SessionId),
    CreateSession {
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
    },
    /// Creates a new session using the selected AI/model (and optional non-default provider profile)
    /// and automatically dispatches `text` as soon as the host confirms session creation.
    CreateSessionAndSend {
        agent: AgentKind,
        profile_id: Option<String>,
        model: Option<String>,
        workspace: PathBuf,
        mode: SessionMode,
        text: String,
    },
    CloseSession(SessionId),
    SendMessage {
        text: String,
    },
    SetModel {
        model: Option<String>,
    },
    SwitchProvider {
        profile_id: String,
        model: Option<String>,
    },
    RespondApproval {
        approval_id: ApprovalId,
        action_hash: String,
        response: ApprovalResponse,
    },
    CancelActiveTask,
    EmergencyStop,
    RunWorkflow(WorkflowSpec),
    CancelWorkflow(WorkflowId),
    RefreshAdmin(AdminResource),
    /// On-demand provider quota refresh (`UX-06`, never background-polled).
    RefreshProviderQuotas,
    /// Approves or cancels a proposed multi-step Auto workflow plan (`ORCH-10`).
    RespondWorkflowPlan {
        plan_id: String,
        approve: bool,
    },
    /// Updates runtime auto-routing preferences and syncs to Host (`ORCH-09`, `ORCH-10`).
    UpdateRoutingPreferences {
        preferences: RoutingPreferencesWire,
    },
    ReadArtifact {
        session_id: SessionId,
        path: PathBuf,
    },
    DeleteArtifact {
        session_id: SessionId,
        path: PathBuf,
    },
    CreateInvite,
    RevokeDevice(String),
    /// Owner only: updates a paired device's AI Office access level (`ORCH-15`).
    SetDeviceOfficeAccess {
        id: String,
        access: OfficeAccessLevel,
    },
    /// Owner only: enables or revokes remote Mac local CLI control for a paired device (`ORCH-19`).
    SetDeviceLocalCliControl {
        id: String,
        enabled: bool,
    },
    /// Owner only: enables or revokes access to registered host accounts (`AI관리 > 계정`) for a paired device.
    SetDeviceAccountAccess {
        id: String,
        enabled: bool,
    },
    /// Requests Mac recent projects and base directories when `is_owner || local_cli_control` (`UX-13`).
    LoadLocalWorkspaces,
    SaveAccount {
        account: AccountInfo,
        username: String,
        password: Option<String>,
    },
    DeleteAccount(String),
    SaveProviderApiKey {
        profile_id: String,
        api_key: String,
    },
    InstallSkill(PathBuf),
    SetSkillEnabled {
        id: String,
        enabled: bool,
    },
    UpdateUserPreferences(UserPreferencesVm),
    SetAppearance(AppearanceMode),
    SetSessionMode {
        session_id: SessionId,
        mode: SessionMode,
    },
    RenameSession {
        session_id: SessionId,
        title: Option<String>,
    },
    SetSessionFilter {
        query: String,
        mode_filter: Option<SessionMode>,
        busy_only: bool,
    },
    SavePromptFavorite {
        id: Option<String>,
        label: String,
        body: String,
        mode: SessionMode,
        pinned: bool,
    },
    TogglePromptFavoritePin {
        id: String,
    },
    DeletePromptFavorite {
        id: String,
    },
    LoadOlderMessages {
        session_id: SessionId,
        step: usize,
    },
    /// Refreshes the live AI Office snapshot (`UX-07`).
    RefreshOffice,
    SelectOfficeTab(OfficeTab),
    SelectOfficeRoom(Option<String>),
    SetOfficeTaskFilter(OfficeTaskFilter),
    /// Toggles collapse state of a unified workflow progress card inside chat (`ORCH-12`).
    ToggleWorkflowCardCollapsed(WorkflowId),
    /// Resolves an awaiting-review unified workflow card directly from chat (`확인` or `질문하기` / follow-up),
    /// transitioning it to completed, dismissing it from the chat tail, and marking any linked AI Office task `Done`.
    ResolveWorkflowReview {
        workflow_id: WorkflowId,
    },
    /// Owner only: creates or updates an AI Office room (`UX-07`).
    SaveOfficeRoom {
        room_id: Option<String>,
        name: String,
        description: String,
        avatar_key: String,
        skill_ids: Vec<String>,
    },
    /// Owner only: deletes a custom AI Office room (`UX-07`).
    DeleteOfficeRoom {
        room_id: String,
    },
    /// Owner only: creates an AI Office task card (`UX-07`).
    CreateOfficeTask {
        room_id: String,
        title: String,
        summary: String,
    },
    /// Owner only: updates an AI Office task status (`UX-07`).
    UpdateOfficeTaskStatus {
        task_id: String,
        status: OfficeTaskStatus,
    },
    /// Owner only: appends a subtask checklist item to an Office task (`UX-07`).
    AddOfficeSubtask {
        task_id: String,
        title: String,
        assignee: String,
    },
    /// Owner only: toggles completion of an Office subtask (`UX-07`).
    ToggleOfficeSubtask {
        task_id: String,
        subtask_id: String,
        done: bool,
    },
    /// Owner only: removes an Office subtask (`UX-07`).
    DeleteOfficeSubtask {
        task_id: String,
        subtask_id: String,
    },
    /// Owner only: creates or updates a recurring AI Office schedule or employee (`UX-07`, `UX-11`, `ORCH-18`).
    SaveOfficeSchedule {
        schedule_id: Option<String>,
        room_id: String,
        name: String,
        prompt: String,
        representative_skill: Option<String>,
        cron_expr: String,
        enabled: bool,
        avatar_key: Option<String>,
        subtasks: Vec<EmployeeSubtaskWire>,
        favorite: Option<bool>,
    },
    /// Owner only: deletes an AI Office schedule (`UX-07`).
    DeleteOfficeSchedule {
        schedule_id: String,
    },
    /// Owner only: immediately triggers an AI Office schedule run (`UX-07`, `ORCH-18`).
    RunOfficeScheduleNow {
        schedule_id: String,
    },
    /// Owner only: runs an AI Office employee with an optional additional user prompt
    /// inside `session_id` (or creates a dedicated session when `None`).
    RunOfficeScheduleWithPrompt {
        schedule_id: String,
        extra_prompt: Option<String>,
        session_id: Option<SessionId>,
    },
    CancelEmployeeRun {
        session_id: SessionId,
    },
    /// Generates an evaluation-backed procedure improvement proposal for an AI Employee.
    ProposeEmployeeImprovement {
        schedule_id: String,
    },
    /// Applies a pending improvement proposal to an AI Employee.
    ApplyEmployeeImprovement {
        proposal_id: String,
    },
    /// Rolls back an applied improvement revision to its previous snapshot.
    RollbackEmployeeRevision {
        proposal_id: String,
    },
    /// Dismisses a pending improvement proposal.
    DismissEmployeeImprovement {
        proposal_id: String,
    },
    /// Retires an experimental employee that missed its Kill Date threshold.
    RetireExperimentalEmployee {
        schedule_id: String,
        reason: String,
    },
    /// Compresses a chat session into a sequential employee subtask draft (`UX-11`).
    RequestEmployeeDraftFromChat {
        session_id: SessionId,
    },
    /// Clears any cached employee compression draft after closing or saving the hire modal.
    ClearEmployeeDraft,
    /// Dismisses a top in-app alert banner (`UX-12`).
    DismissAlertBanner {
        id: String,
    },
    /// Owner only: hires the current chat workflow as an AI Office employee (subtasks + avatar + optional schedule/favorite).
    HireEmployeeFromChat {
        room_id: String,
        room_name: String,
        employee_name: String,
        manual_prompt: String,
        cron_expr: String,
        run_on_schedule: bool,
        favorite: bool,
        avatar_key: Option<String>,
        subtasks: Vec<EmployeeSubtaskWire>,
    },
    /// Owner only: sets or removes an AI Office employee as a favorite quick-call entry in chat.
    SetEmployeeFavorite {
        room_name: String,
        employee_name: String,
        manual_prompt: String,
        favorite: bool,
    },
}

/// Admin data slices refreshed through the facade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminResource {
    Devices,
    Skills,
    Accounts,
    Stats,
    PromptFavorites,
    Providers,
    RoutingPreferences,
    UncertainPublishes,
}

/// Structured outcome of dispatching an `AppIntent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchAck {
    /// Local UI state changed; no network call needed.
    LocalStateChanged,
    /// Intent intentionally skipped with no state change or network call.
    NoOp,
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
    SessionCreationPending,
    EmptyMessage,
    NoRunningTask,
    SecretInFavoriteForbidden,
    FavoriteNotFound,
    OwnerOnlyForbidden,
    InvalidInput(String),
}

impl fmt::Display for FacadeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected => write!(f, "host connection is not available"),
            Self::OfflineApprovalForbidden => write!(f, "approvals cannot be queued while offline"),
            Self::NoActiveSession => write!(f, "no session is currently selected"),
            Self::SessionCreationPending => write!(f, "session creation is already in progress"),
            Self::EmptyMessage => write!(f, "message text cannot be empty"),
            Self::NoRunningTask => write!(f, "active session has no running task to cancel"),
            Self::SecretInFavoriteForbidden => write!(f, "secrets or credentials cannot be saved in prompt favorites"),
            Self::FavoriteNotFound => write!(f, "prompt favorite was not found"),
            Self::OwnerOnlyForbidden => write!(f, "this action requires host owner permission"),
            Self::InvalidInput(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for FacadeError {}

/// Notification badge shown on left sidebar session items (`UX-12`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionNotificationBadge {
    NeedsInput,
    CompletedUnread,
}

/// Top in-app alert banner rendered when a background employee asks for input,
/// requires approval, finishes, or stops (`UX-12`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InAppAlertVm {
    pub id: String,
    pub session_id: SessionId,
    pub kind: SessionAlertKind,
    pub title: String,
    pub message: String,
    pub employee_id: Option<String>,
    pub room_id: Option<String>,
}

/// One-shot OS local notification queued for live alerts (`UX-12`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsNotificationVm {
    pub id: String,
    pub session_id: SessionId,
    pub title: String,
    pub body: String,
}

/// Sequential subtask draft created by compressing a chat session (`UX-11`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmployeeDraftVm {
    pub session_id: SessionId,
    pub loading: bool,
    pub suggested_name: String,
    pub summary_prompt: String,
    pub subtasks: Vec<EmployeeSubtaskWire>,
    pub used_ai: bool,
    pub error: Option<String>,
}

/// Lightweight summary of a session for sidebars/lists (design-agnostic).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummaryVm {
    pub id: SessionId,
    pub profile_id: Option<String>,
    pub agent: AgentKind,
    pub model: Option<String>,
    pub workspace: PathBuf,
    pub title: Option<String>,
    pub mode: SessionMode,
    pub busy: bool,
    pub pending_approvals: usize,
    pub cost_usd: f64,
    pub artifact_count: usize,
    pub notification: Option<SessionNotificationBadge>,
    pub employee_id: Option<String>,
    pub progress: Option<(u32, u32)>,
}

impl From<&Session> for SessionSummaryVm {
    fn from(s: &Session) -> Self {
        Self {
            id: s.id,
            profile_id: s.profile_id.clone(),
            agent: s.agent,
            model: s.model.clone(),
            workspace: s.workspace.clone(),
            title: None,
            mode: SessionMode::Orchestration,
            busy: s.busy(),
            pending_approvals: s.pending_approvals().count(),
            cost_usd: s.cost_usd,
            artifact_count: s.artifacts.len(),
            notification: None,
            employee_id: None,
            progress: None,
        }
    }
}

/// Per-step progress row inside a single-chat unified workflow card (`ORCH-12`, `ORCH-13`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowStepProgressVm {
    pub step_id: String,
    pub role_id: Option<String>,
    pub title: String,
    pub state_label: String,
    pub is_running: bool,
    pub is_done: bool,
    pub is_failed: bool,
    pub summary: Option<String>,
    pub artifact_ids: Vec<String>,
}

/// Collapsible single-chat workflow progress card attached to a parent session (`ORCH-12`, `ORCH-13`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedWorkflowCardVm {
    pub workflow_id: WorkflowId,
    pub name: String,
    pub batch_approved: bool,
    pub office_room_id: Option<String>,
    pub collapsed: bool,
    pub finished: bool,
    pub awaiting_review: bool,
    pub completed_steps: usize,
    pub total_steps: usize,
    pub summary: Option<String>,
    pub steps: Vec<WorkflowStepProgressVm>,
}

/// Active session detail projection consumed by chat views.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveSessionVm {
    pub summary: SessionSummaryVm,
    pub items: Vec<Item>,
    pub has_more_history: bool,
    pub total_items: usize,
    pub streaming: String,
    pub task: Option<(TaskId, TaskState)>,
    pub artifacts: Vec<PathBuf>,
    /// Currently assigned role/model attribution while a turn is running (`ORCH-07`).
    pub active_route: Option<RouteAttributionWire>,
    /// Human-readable status of what the active agent is doing right now while busy.
    pub active_activity: Option<String>,
    /// Per-message route attribution indexed by absolute `items` index.
    pub assistant_routes: HashMap<usize, RouteAttributionWire>,
    /// Per-message latency and token metrics indexed by absolute `items` index.
    pub assistant_metrics: HashMap<usize, TurnMetrics>,
    /// Live unified workflow progress cards whose `parent_session_id` matches this session (`ORCH-12`).
    pub unified_workflows: Vec<UnifiedWorkflowCardVm>,
}

/// Alias for [`ActiveSessionVm`] used in chat detail views.
pub type SessionDetailVm = ActiveSessionVm;

/// Approval inbox entry decoupled from session internals.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalCardVm {
    pub session_id: SessionId,
    pub request: ApprovalRequest,
}

/// Uncertain remote publish record requiring explicit user verification (`S5`, `POL-PUB-02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncertainPublishVm {
    pub id: String,
    pub channel: String,
    pub account_alias: String,
    pub revision_hash: String,
    pub summary: String,
}

/// Live browser view state (`S6`, `UX-10@1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaViewState {
    /// No agent browser tab is open (or the view is closed).
    #[default]
    Idle,
    /// Watch requested; waiting for the first frame.
    Connecting,
    Streaming,
}

impl MediaViewState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "대기 중",
            Self::Connecting => "연결 중",
            Self::Streaming => "실시간 관전 중",
        }
    }
}

/// Receive-only browser view read-model (`S6`). The frame lives in memory only and is
/// dropped when the view closes (`UX-10@1`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaViewVm {
    pub state: MediaViewState,
    pub session_id: Option<SessionId>,
    pub tab_label: String,
    pub url: String,
    /// Latest JPEG frame, base64.
    pub frame: Option<Arc<str>>,
    /// Bumps on every frame so a view can cache its decoded image.
    pub frame_seq: u64,
}

/// Returns `true` when `req` is eligible for "Approve for entire session".
/// High-risk and publish actions MUST always be approved one time (`ORCH-20`).
pub fn allows_session_approval(req: &ApprovalRequest) -> bool {
    !is_always_ask_tool(&req.tool) && !pao_core::requires_one_time_approval(&req.tool, &req.input)
}

/// Returns `true` for high-risk tools that must always be approved one action at a time
/// and must never offer `ApproveForSession` (`POL-PUB-02`, `POL-MEDIA-04`).
pub fn is_always_ask_tool(tool: &str) -> bool {
    matches!(
        tool,
        "mcp__pao__browser_login"
            | "mcp__pao__browser_resume"
            | "mcp__pao__blog_publish"
            | "browser_login"
            | "browser_resume"
            | "blog_publish"
    )
}

/// Owner-approved Mac project folders & base presets (`UX-13`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocalWorkspacesVm {
    pub recent: Vec<LocalWorkspaceEntry>,
    pub presets: Vec<LocalWorkspaceEntry>,
    pub home_dir: String,
}

/// Cheap projection (no transcript clone) for chrome that renders every frame:
/// sidebar, header badges and the approval inbox.
#[derive(Debug, Clone, PartialEq)]
pub struct AppOverviewVm {
    pub connected: bool,
    pub is_owner: bool,
    pub office_access: OfficeAccessLevel,
    pub local_cli_control: bool,
    pub status: String,
    pub sessions: Vec<SessionSummaryVm>,
    pub pending_approvals: Vec<ApprovalCardVm>,
    pub office_pending_review_count: u32,
}

/// Immutable, framework-agnostic ViewModel snapshot rendered by any UI.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSnapshot {
    pub connected: bool,
    /// `true` while initial host backlog replay is still catching up to `welcome_latest_seq`.
    pub syncing_history: bool,
    pub is_owner: bool,
    pub office_access: OfficeAccessLevel,
    pub local_cli_control: bool,
    pub status: String,
    pub last_error: Option<String>,
    pub section: AppSection,
    pub sessions: Vec<SessionSummaryVm>,
    pub active_session: Option<ActiveSessionVm>,
    pub pending_approvals: Vec<ApprovalCardVm>,
    pub uncertain_publishes: Vec<UncertainPublishVm>,
    pub media_view: MediaViewVm,
    pub workflows: Vec<WorkflowView>,
    pub office: OfficeSnapshotWire,
    pub office_tab: OfficeTab,
    pub selected_office_room_id: Option<String>,
    pub office_task_filter: OfficeTaskFilter,
    pub office_pending_review_count: u32,
    pub user_preferences: UserPreferencesVm,
    pub prompt_favorites: Vec<PromptFavoriteVm>,
    pub session_query: String,
    pub session_mode_filter: Option<SessionMode>,
    pub session_busy_only: bool,
    pub alert_banners: Vec<InAppAlertVm>,
    pub employee_draft: Option<EmployeeDraftVm>,
    pub local_workspaces: Option<LocalWorkspacesVm>,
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
    pub providers: &'a Option<Vec<ProviderStatusWire>>,
    pub providers_loading: bool,
    pub error: &'a Option<String>,
    /// Most recent events, newest last.
    pub audit: &'a std::collections::VecDeque<Event>,
    pub workflows: &'a [WorkflowView],
}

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

    /// Returns `true` while initial host backlog replay has not yet reached `welcome_latest_seq`.
    pub fn is_replaying(&self) -> bool {
        self.welcome_latest_seq > 0 && self.state.last_seq < self.welcome_latest_seq
    }

    /// Applies an incoming host/connection event and keeps selection consistent.
    pub fn on_event(&mut self, event: &ClientEvent) {
        match event {
            ClientEvent::Connected => {
                if self.transport.is_some() {
                    let _ = self.send_query(Query::RoutingPreferences);
                }
                // The host forgets a watch with the old connection.
                if self.section == AppSection::BrowserView {
                    self.watch_browser(true);
                }
            }
            ClientEvent::Host(HostMsg::BrowserFrame { session_id, title, url, jpeg_base64 }) => {
                if self.section == AppSection::BrowserView {
                    let mv = &mut self.media_view;
                    mv.state = MediaViewState::Streaming;
                    mv.session_id = Some(*session_id);
                    mv.tab_label.clone_from(title);
                    mv.url.clone_from(url);
                    mv.frame = Some(jpeg_base64.as_str().into());
                    mv.frame_seq += 1;
                    let _ = self.send_query(Query::BrowserFrameAck);
                }
            }
            ClientEvent::Host(HostMsg::BrowserIdle) => {
                if self.section == AppSection::BrowserView {
                    self.media_view = MediaViewVm { frame_seq: self.media_view.frame_seq, ..Default::default() };
                }
            }
            ClientEvent::Host(HostMsg::CommandResult {
                cmd_id,
                outcome: Outcome::Ok { session_id: Some(sid), .. },
            }) if self.pending_create == Some(*cmd_id) => {
                self.selected_session = Some(*sid);
                self.pending_create = None;
                if let Some(mode) = self.pending_create_mode.take() {
                    self.session_modes.insert(*sid, mode);
                }
                if let Some(pending) = self.pending_create_send.take() {
                    self.pending_create_profile = None;
                    if let Some(profile_id) =
                        pending.profile_id.filter(|pid| pid != default_profile_for_agent(pending.agent))
                    {
                        let _ = self.send_cmd(Command::SwitchProvider {
                            session_id: *sid,
                            profile_id,
                            model: pending.model,
                        });
                    }
                    if let Ok(send_id) = self.send_cmd(Command::SendMessage { session_id: *sid, text: pending.text }) {
                        self.pending_send_sessions.insert(*sid, (send_id, false));
                    }
                } else if let Some((agent, profile_id, model)) = self.pending_create_profile.take()
                    && profile_id != default_profile_for_agent(agent)
                {
                    let _ = self.send_cmd(Command::SwitchProvider { session_id: *sid, profile_id, model });
                }
            }
            ClientEvent::Host(HostMsg::Event(Event { session_id, body: EventBody::SessionCreated { .. }, .. }))
                if self.state.session(*session_id).is_none() =>
            {
                let default_mode = self.pending_create_mode.unwrap_or(self.user_preferences.default_session_mode);
                self.session_modes.entry(*session_id).or_insert(default_mode);
            }
            ClientEvent::Disconnected { .. } => {
                self.welcome_latest_seq = 0;
                self.pending_send_sessions.clear();
                self.pending_create = None;
                self.pending_create_mode = None;
                self.pending_create_profile = None;
                self.pending_create_send = None;
                self.pending_upload_grant_query = None;
                self.cached_upload_grant = None;
                self.fail_pending_media_uploads("호스트 연결이 끊어졌습니다".into());
            }
            ClientEvent::Host(HostMsg::Event(Event {
                session_id,
                task_id,
                body: EventBody::TaskCreated { .. },
                ..
            })) => {
                let pending_cancel = self.pending_send_sessions.remove(session_id).is_some_and(|(_, cancel)| cancel);
                if pending_cancel && let Some(tid) = task_id {
                    let _ = self.send_cmd(Command::Cancel { task_id: *tid });
                }
            }
            ClientEvent::Host(HostMsg::CommandResult { cmd_id, outcome: Outcome::Err { .. } }) => {
                if self.pending_create == Some(*cmd_id) {
                    self.pending_create = None;
                    self.pending_create_mode = None;
                    self.pending_create_send = None;
                }
                self.pending_send_sessions.retain(|_, (pending_cmd_id, _)| pending_cmd_id != cmd_id);
            }
            ClientEvent::Host(HostMsg::Welcome { latest_seq, .. }) => {
                self.welcome_latest_seq = *latest_seq;
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::SessionAlert { kind, title, message, employee_id, room_id },
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                self.record_session_alert(
                    *id,
                    *session_id,
                    *kind,
                    title.clone(),
                    message.clone(),
                    employee_id.clone(),
                    room_id.clone(),
                    is_live,
                );
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::SessionCompacted {
                    compacted_messages,
                    retained_messages,
                    original_chars,
                    compacted_chars,
                    ..
                },
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                let reduction_pct = if *original_chars > 0 {
                    let saved = original_chars.saturating_sub(*compacted_chars) as u64;
                    ((saved * 100) / (*original_chars as u64)).min(99)
                } else {
                    70
                };
                let label = self.session_alert_label(*session_id);
                self.record_session_alert(
                    *id,
                    *session_id,
                    SessionAlertKind::Completed,
                    format!("{label} · 대화 자동 압축 ({reduction_pct}% 절감)"),
                    format!("{compacted_messages}개 메시지 핵심 요약 완료 · 최근 {retained_messages}개 원문 유지"),
                    None,
                    None,
                    is_live,
                );
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::ApprovalRequested(req),
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                if let Some(s) = self.state.session(*session_id)
                    && !is_sidebar_hidden(s)
                    && !self.is_office_employee_session(*session_id)
                {
                    let label = self.session_alert_label(*session_id);
                    let message = format!("{} 도구 실행 승인이 필요합니다.", req.tool);
                    self.record_session_alert(
                        *id,
                        *session_id,
                        SessionAlertKind::NeedsApproval,
                        format!("{label} · 승인 요청"),
                        message,
                        None,
                        None,
                        is_live,
                    );
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                seq,
                id,
                session_id,
                body: EventBody::TaskStateChanged { state },
                ..
            })) => {
                let is_live = *seq == 0 || *seq > self.welcome_latest_seq;
                if let Some(s) = self.state.session(*session_id)
                    && !is_sidebar_hidden(s)
                    && !self.is_office_employee_session(*session_id)
                    && s.task.as_ref().map(|(_, current)| current) != Some(state)
                {
                    let alert = match state {
                        TaskState::Completed => Some((
                            SessionAlertKind::Completed,
                            format!("{} · 작업 완료", self.session_alert_label(*session_id)),
                            "응답 생성이 완료되었습니다.".to_string(),
                        )),
                        TaskState::Failed { reason } => {
                            let body = reason.split_whitespace().collect::<Vec<_>>().join(" ");
                            let body = if body.is_empty() {
                                "작업 실행 중 오류가 발생했습니다.".to_string()
                            } else if body.chars().count() > 120 {
                                let truncated: String = body.chars().take(119).collect();
                                format!("{truncated}…")
                            } else {
                                body
                            };
                            Some((
                                SessionAlertKind::Failed,
                                format!("{} · 작업 실패", self.session_alert_label(*session_id)),
                                body,
                            ))
                        }
                        _ => None,
                    };
                    if let Some((kind, title, message)) = alert {
                        self.record_session_alert(*id, *session_id, kind, title, message, None, None, is_live);
                    }
                }
            }
            ClientEvent::Host(HostMsg::Event(Event { session_id, body: EventBody::SessionClosed, .. })) => {
                self.session_modes.remove(session_id);
                self.session_titles.remove(session_id);
                self.visible_item_limits.remove(session_id);
                self.pending_send_sessions.remove(session_id);
                self.session_notifications.remove(session_id);
                self.alert_banners.retain(|a| a.session_id != *session_id);
            }
            ClientEvent::Host(HostMsg::QueryResult {
                query_id,
                result: QueryResult::EmployeeDraft { suggested_name, summary_prompt, subtasks, used_ai },
            }) if self.pending_compress_query.is_some_and(|(qid, _)| qid == *query_id) => {
                let (_, sid) = self.pending_compress_query.take().expect("checked");
                self.employee_draft = Some(EmployeeDraftVm {
                    session_id: sid,
                    loading: false,
                    suggested_name: suggested_name.clone(),
                    summary_prompt: summary_prompt.clone(),
                    subtasks: subtasks.clone(),
                    used_ai: *used_ai,
                    error: None,
                });
            }
            ClientEvent::Host(HostMsg::QueryResult { query_id, result: QueryResult::Error { message } })
                if self.pending_compress_query.is_some_and(|(qid, _)| qid == *query_id) =>
            {
                let (_, sid) = self.pending_compress_query.take().expect("checked");
                self.employee_draft = Some(EmployeeDraftVm {
                    session_id: sid,
                    loading: false,
                    suggested_name: String::new(),
                    summary_prompt: String::new(),
                    subtasks: Vec::new(),
                    used_ai: false,
                    error: Some(message.clone()),
                });
            }
            ClientEvent::Host(HostMsg::QueryResult { result: QueryResult::PromptFavorites { favorites }, .. }) => {
                self.prompt_favorites = favorites
                    .iter()
                    .map(|f| PromptFavoriteVm {
                        id: f.id.clone(),
                        label: f.label.clone(),
                        body: f.body.clone(),
                        mode: SessionMode::from_wire_str(&f.mode),
                        pinned: f.pinned,
                    })
                    .collect();
            }
            ClientEvent::Host(HostMsg::QueryResult {
                result: QueryResult::RoutingPreferences { preferences }, ..
            }) => {
                self.user_preferences.apply_routing_preferences(preferences);
            }
            ClientEvent::Host(HostMsg::QueryResult {
                result: QueryResult::UncertainPublishes { publishes }, ..
            }) => {
                self.uncertain_publishes = publishes
                    .iter()
                    .map(|u| UncertainPublishVm {
                        id: u.id.clone(),
                        channel: u.channel.clone(),
                        account_alias: u.account_alias.clone(),
                        revision_hash: u.revision_hash.clone(),
                        summary: format!("{} ({}) 원격 게시 여부 확인 필요", u.channel, u.account_alias),
                    })
                    .collect();
            }
            ClientEvent::Host(HostMsg::QueryResult {
                result: QueryResult::LocalWorkspaces { recent, presets, home_dir },
                ..
            }) => {
                self.local_workspaces = Some(LocalWorkspacesVm {
                    recent: recent.clone(),
                    presets: presets.clone(),
                    home_dir: home_dir.clone(),
                });
            }
            ClientEvent::Host(HostMsg::QueryResult {
                query_id,
                result: QueryResult::MediaUploadGrant { upload_url, bearer_token, expires_in_secs },
            }) if self.pending_upload_grant_query == Some(*query_id) => {
                self.pending_upload_grant_query = None;
                match crate::media_upload::UploadTarget::parse(upload_url, bearer_token) {
                    Ok(target) => {
                        let ttl = (*expires_in_secs).max(60);
                        self.cached_upload_grant = Some(CachedUploadGrant {
                            target: target.clone(),
                            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(ttl),
                        });
                        if let Some(rt) = self.transport.as_ref().and_then(|t| t.runtime_handle()) {
                            let pending = std::mem::take(&mut self.pending_media_uploads);
                            for job in pending {
                                Self::spawn_media_upload_on_rt(&rt, target.clone(), job);
                            }
                        } else {
                            self.fail_pending_media_uploads("백그라운드 업로드 런타임이 초기화되지 않았습니다".into());
                        }
                    }
                    Err(e) => {
                        self.fail_pending_media_uploads(e);
                    }
                }
            }
            ClientEvent::Host(HostMsg::QueryResult { query_id, result: QueryResult::Error { message } })
                if self.pending_upload_grant_query == Some(*query_id) =>
            {
                self.pending_upload_grant_query = None;
                self.fail_pending_media_uploads(message.clone());
            }
            _ => {}
        }

        self.state.apply(event);

        match event {
            ClientEvent::Host(HostMsg::Event(Event {
                session_id, body: EventBody::ApprovalResolved { .. }, ..
            })) => {
                if self.state.session(*session_id).is_some_and(|s| s.pending_approvals().next().is_none()) {
                    if matches!(self.session_notifications.get(session_id), Some(SessionNotificationBadge::NeedsInput))
                    {
                        self.session_notifications.remove(session_id);
                    }
                    self.alert_banners
                        .retain(|a| !(a.session_id == *session_id && a.kind == SessionAlertKind::NeedsApproval));
                }
            }
            ClientEvent::Host(HostMsg::Welcome { .. }) => {
                if self.can_read_office() {
                    let _ = self.dispatch(AppIntent::RefreshOffice);
                } else {
                    self.selected_office_room_id = None;
                }
                if self.state.is_owner || self.state.local_cli_control {
                    let _ = self.dispatch(AppIntent::LoadLocalWorkspaces);
                } else {
                    self.local_workspaces = None;
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                body: EventBody::DeviceOfficeAccessChanged { access, .. },
                ..
            })) if !self.state.is_owner => {
                if access.can_read() {
                    let _ = self.dispatch(AppIntent::RefreshOffice);
                } else {
                    self.selected_office_room_id = None;
                }
            }
            ClientEvent::Host(HostMsg::Event(Event {
                body: EventBody::DeviceLocalCliControlChanged { enabled, .. },
                ..
            })) if !self.state.is_owner => {
                if *enabled {
                    let _ = self.dispatch(AppIntent::LoadLocalWorkspaces);
                } else {
                    self.local_workspaces = None;
                }
            }
            _ => {}
        }

        // Clear selected office room if an office state update removed it.
        let office_updated = matches!(
            event,
            ClientEvent::Host(HostMsg::QueryResult { result: QueryResult::OfficeState { .. }, .. })
                | ClientEvent::Host(HostMsg::Event(Event { body: EventBody::OfficeStateUpdated { .. }, .. }))
        );
        if office_updated
            && let Some(selected_room) = self.selected_office_room_id.as_deref()
            && !self.state.office.rooms.iter().any(|r| r.id == selected_room)
        {
            self.selected_office_room_id = None;
        }

        // Defer initial auto-selection until backlog replay finishes so launch jumps directly
        // to the latest session without flashing historical sessions.
        if !self.is_replaying() {
            if let Some(sel) = self.selected_session
                && self.state.session(sel).is_none_or(is_sidebar_hidden)
            {
                self.selected_session = self.state.sessions.iter().rev().find(|s| !is_sidebar_hidden(s)).map(|s| s.id);
            }
            if self.selected_session.is_none() {
                self.selected_session = self.state.sessions.iter().rev().find(|s| !is_sidebar_hidden(s)).map(|s| s.id);
            }
        }
    }

    /// Creates a new session pre-tagged with the desired `SessionMode`.
    pub fn create_session_with_mode(
        &mut self,
        agent: AgentKind,
        model: Option<String>,
        workspace: PathBuf,
        mode: SessionMode,
    ) -> Result<DispatchAck, FacadeError> {
        self.create_session_with_profile(agent, None, model, workspace, mode)
    }

    /// Creates a new session pre-tagged with `SessionMode` and switches to `profile_id` once created.
    pub fn create_session_with_profile(
        &mut self,
        agent: AgentKind,
        profile_id: Option<String>,
        model: Option<String>,
        workspace: PathBuf,
        mode: SessionMode,
    ) -> Result<DispatchAck, FacadeError> {
        self.pending_create_mode = Some(mode);
        let res = self.dispatch(AppIntent::CreateSession { agent, model: model.clone(), workspace });
        if res.is_ok() {
            self.pending_create_profile = profile_id
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .map(|p| (agent, p, model));
        } else {
            self.pending_create_mode = None;
            self.pending_create_profile = None;
        }
        res
    }

    /// Single explicit command/query entry point for all UI actions.
    pub fn dispatch(&mut self, intent: AppIntent) -> Result<DispatchAck, FacadeError> {
        match intent {
            AppIntent::SelectSection(section) => {
                let was_watching = self.section == AppSection::BrowserView;
                self.section = section;
                if was_watching != (section == AppSection::BrowserView) {
                    self.watch_browser(!was_watching);
                }
                if section == AppSection::Office && self.state.connected && self.transport.is_some() {
                    if !self.can_read_office() {
                        return Ok(DispatchAck::NoOp);
                    }
                    if self.state.admin.skills.is_none() {
                        let _ = self.send_query(Query::Skills);
                    }
                    let qid = self.send_query(Query::OfficeState)?;
                    return Ok(DispatchAck::QuerySent(qid));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SelectSession(id) => {
                if self.state.session(id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                self.selected_session = Some(id);
                if matches!(self.session_notifications.get(&id), Some(SessionNotificationBadge::CompletedUnread)) {
                    self.session_notifications.remove(&id);
                }
                self.alert_banners.retain(|a| {
                    !(a.session_id == id && matches!(a.kind, SessionAlertKind::Completed | SessionAlertKind::Failed))
                });
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::CreateSession { agent, model, workspace } => {
                let id = self.send_cmd(Command::CreateSession { agent, model, workspace })?;
                self.pending_create = Some(id);
                self.pending_create_profile = None;
                self.pending_create_send = None;
                if self.pending_create_mode.is_none() {
                    self.pending_create_mode = Some(self.user_preferences.default_session_mode);
                }
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CreateSessionAndSend { agent, profile_id, model, workspace, mode, text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return Err(FacadeError::EmptyMessage);
                }
                if self.pending_create.is_some() {
                    return Err(FacadeError::SessionCreationPending);
                }
                let id = self.send_cmd(Command::CreateSession { agent, model: model.clone(), workspace })?;
                self.pending_create = Some(id);
                self.pending_create_mode = Some(mode);
                self.pending_create_profile = None;
                self.pending_create_send = Some(PendingCreateSend {
                    agent,
                    profile_id: profile_id.filter(|p| !p.trim().is_empty()),
                    model,
                    text: trimmed.to_string(),
                });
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
                let finished_wfs: Vec<WorkflowId> = self
                    .state
                    .workflows
                    .iter()
                    .filter(|wf| wf.parent_session_id == Some(session_id) && wf.finished.is_some())
                    .map(|wf| wf.id)
                    .collect();
                for wf_id in finished_wfs {
                    self.resolve_workflow_review_for(wf_id);
                }
                let id = self.send_cmd(Command::SendMessage { session_id, text: trimmed.to_string() })?;
                self.pending_send_sessions.insert(session_id, (id, false));
                if matches!(self.session_notifications.get(&session_id), Some(SessionNotificationBadge::NeedsInput)) {
                    self.session_notifications.remove(&session_id);
                }
                self.alert_banners.retain(|a| {
                    !(a.session_id == session_id
                        && matches!(a.kind, SessionAlertKind::NeedsInput | SessionAlertKind::NeedsApproval))
                });
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SetModel { model } => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::SetModel { session_id, model })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SwitchProvider { profile_id, model } => {
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::SwitchProvider { session_id, profile_id, model })?;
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
                if let Some(task_id) = self
                    .state
                    .session(session_id)
                    .filter(|s| s.busy())
                    .and_then(|s| s.task.as_ref().map(|(tid, _)| *tid))
                {
                    self.pending_send_sessions.remove(&session_id);
                    let id = self.send_cmd(Command::Cancel { task_id })?;
                    Ok(DispatchAck::CommandSent(id))
                } else if let Some((_, pending_cancel)) = self.pending_send_sessions.get_mut(&session_id) {
                    *pending_cancel = true;
                    Ok(DispatchAck::LocalStateChanged)
                } else {
                    Err(FacadeError::NoRunningTask)
                }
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
                    AdminResource::PromptFavorites => Query::PromptFavorites,
                    AdminResource::Providers => Query::Providers,
                    AdminResource::RoutingPreferences => Query::RoutingPreferences,
                    AdminResource::UncertainPublishes => Query::UncertainPublishes,
                };
                let qid = self.send_query(q)?;
                if resource == AdminResource::Providers {
                    self.state.providers_loading = true;
                }
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::RefreshProviderQuotas => {
                let qid = self.send_query(Query::RefreshProviderQuotas)?;
                self.state.providers_loading = true;
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::RespondWorkflowPlan { plan_id, approve } => {
                if !self.state.connected {
                    return Err(FacadeError::OfflineApprovalForbidden);
                }
                let session_id = self.selected_session.ok_or(FacadeError::NoActiveSession)?;
                let id = self.send_cmd(Command::RespondWorkflowPlan { session_id, plan_id, approve })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::UpdateRoutingPreferences { preferences } => {
                self.user_preferences.apply_routing_preferences(&preferences);
                self.state.routing_preferences = preferences.clone();
                if self.transport.is_some() {
                    let id = self.send_cmd(Command::UpdateRoutingPreferences { preferences })?;
                    return Ok(DispatchAck::CommandSent(id));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::ReadArtifact { session_id, path } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::ReadArtifact { session_id, path })?))
            }
            AppIntent::DeleteArtifact { session_id, path } => {
                Ok(DispatchAck::CommandSent(self.send_cmd(Command::DeleteArtifact { session_id, path })?))
            }
            AppIntent::CreateInvite => Ok(DispatchAck::QuerySent(self.send_query(Query::CreateInvite)?)),
            AppIntent::RevokeDevice(id) => Ok(DispatchAck::QuerySent(self.send_query(Query::RevokeDevice { id })?)),
            AppIntent::SetDeviceOfficeAccess { id, access } => {
                self.require_owner()?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(FacadeError::InvalidInput("device id cannot be empty".into()));
                }
                Ok(DispatchAck::QuerySent(
                    self.send_query(Query::SetDeviceOfficeAccess { id: id.to_string(), access })?,
                ))
            }
            AppIntent::SetDeviceLocalCliControl { id, enabled } => {
                self.require_owner()?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(FacadeError::InvalidInput("device id cannot be empty".into()));
                }
                Ok(DispatchAck::QuerySent(
                    self.send_query(Query::SetDeviceLocalCliControl { id: id.to_string(), enabled })?,
                ))
            }
            AppIntent::SetDeviceAccountAccess { id, enabled } => {
                self.require_owner()?;
                let id = id.trim();
                if id.is_empty() {
                    return Err(FacadeError::InvalidInput("device id cannot be empty".into()));
                }
                Ok(DispatchAck::QuerySent(
                    self.send_query(Query::SetDeviceAccountAccess { id: id.to_string(), enabled })?,
                ))
            }
            AppIntent::LoadLocalWorkspaces => {
                if !(self.state.is_owner || self.state.local_cli_control) {
                    return Ok(DispatchAck::NoOp);
                }
                Ok(DispatchAck::QuerySent(self.send_query(Query::ListLocalWorkspaces)?))
            }
            AppIntent::SaveAccount { account, username, password } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SaveAccount { account, username, password })?))
            }
            AppIntent::DeleteAccount(id) => Ok(DispatchAck::QuerySent(self.send_query(Query::DeleteAccount { id })?)),
            AppIntent::SaveProviderApiKey { profile_id, api_key } => {
                let qid = self.send_query(Query::SaveProviderApiKey { profile_id, api_key })?;
                let _ = self.send_query(Query::Providers);
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::InstallSkill(path) => Ok(DispatchAck::QuerySent(self.send_query(Query::InstallSkill { path })?)),
            AppIntent::SetSkillEnabled { id, enabled } => {
                Ok(DispatchAck::QuerySent(self.send_query(Query::SetSkillEnabled { id, enabled })?))
            }
            AppIntent::UpdateUserPreferences(prefs) => {
                let prev_routing = self.user_preferences.routing_preferences();
                let next_routing = prefs.routing_preferences();
                let routing_changed = prev_routing != next_routing;
                self.user_preferences = prefs;
                if routing_changed {
                    self.state.routing_preferences = next_routing.clone();
                    if self.transport.is_some() {
                        let id = self.send_cmd(Command::UpdateRoutingPreferences { preferences: next_routing })?;
                        return Ok(DispatchAck::CommandSent(id));
                    }
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetAppearance(appearance) => {
                self.user_preferences.appearance = appearance;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetSessionMode { session_id, mode } => {
                if self.state.session(session_id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                self.session_modes.insert(session_id, mode);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::RenameSession { session_id, title } => {
                if self.state.session(session_id).is_none() {
                    return Err(FacadeError::NoActiveSession);
                }
                match title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    Some(clean) => {
                        self.session_titles.insert(session_id, clean.to_string());
                    }
                    None => {
                        self.session_titles.remove(&session_id);
                    }
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetSessionFilter { query, mode_filter, busy_only } => {
                self.session_query = query;
                self.session_mode_filter = mode_filter;
                self.session_busy_only = busy_only;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SavePromptFavorite { id, label, body, mode, pinned } => {
                let body_trimmed = body.trim();
                if body_trimmed.is_empty() {
                    return Err(FacadeError::EmptyMessage);
                }
                if contains_secret_pattern(&label) || contains_secret_pattern(&body) {
                    return Err(FacadeError::SecretInFavoriteForbidden);
                }
                let clean_label = {
                    let trimmed = label.trim();
                    if trimmed.is_empty() {
                        let first_line = body_trimmed.lines().next().unwrap_or(body_trimmed).trim();
                        let mut short: String = first_line.chars().take(18).collect();
                        if first_line.chars().count() > 18 {
                            short.push('…');
                        }
                        short
                    } else {
                        trimmed.to_string()
                    }
                };
                let preserved_body = if body_trimmed.starts_with('/') && body.ends_with(' ') {
                    format!("{body_trimmed} ")
                } else {
                    body_trimmed.to_string()
                };
                let fav_id = if let Some(existing_id) = id.as_deref()
                    && let Some(slot) = self.prompt_favorites.iter_mut().find(|f| f.id == existing_id)
                {
                    slot.label = clean_label.clone();
                    slot.body = preserved_body.clone();
                    slot.mode = mode;
                    slot.pinned = pinned;
                    existing_id.to_string()
                } else {
                    let fav_id = id.unwrap_or_else(|| format!("fav-{}", Uuid::now_v7()));
                    self.prompt_favorites.push(PromptFavoriteVm {
                        id: fav_id.clone(),
                        label: clean_label.clone(),
                        body: preserved_body.clone(),
                        mode,
                        pinned,
                    });
                    fav_id
                };
                if self.state.connected && self.transport.is_some() {
                    let qid = self.send_query(Query::SavePromptFavorite {
                        id: fav_id,
                        label: clean_label,
                        body: preserved_body,
                        mode: mode.as_wire_str().to_string(),
                        pinned,
                    })?;
                    return Ok(DispatchAck::QuerySent(qid));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::TogglePromptFavoritePin { id } => {
                let slot =
                    self.prompt_favorites.iter_mut().find(|f| f.id == id).ok_or(FacadeError::FavoriteNotFound)?;
                slot.pinned = !slot.pinned;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::DeletePromptFavorite { id } => {
                let before = self.prompt_favorites.len();
                self.prompt_favorites.retain(|f| f.id != id);
                if self.prompt_favorites.len() == before {
                    return Err(FacadeError::FavoriteNotFound);
                }
                if self.state.connected && self.transport.is_some() {
                    let qid = self.send_query(Query::DeletePromptFavorite { id })?;
                    return Ok(DispatchAck::QuerySent(qid));
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::LoadOlderMessages { session_id, step } => {
                let total = self.state.session(session_id).ok_or(FacadeError::NoActiveSession)?.items.len();
                let current = self.visible_item_limits.get(&session_id).copied().unwrap_or(DEFAULT_CHAT_PAGE_SIZE);
                let increment = if step == 0 { DEFAULT_CHAT_PAGE_SIZE } else { step };
                let next = current.saturating_add(increment).min(total);
                self.visible_item_limits.insert(session_id, next);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::RefreshOffice => {
                if !self.can_read_office() {
                    return Ok(DispatchAck::NoOp);
                }
                Ok(DispatchAck::QuerySent(self.send_query(Query::OfficeState)?))
            }
            AppIntent::SelectOfficeTab(tab) => {
                self.office_tab = tab;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SelectOfficeRoom(room_id) => {
                self.selected_office_room_id = room_id.filter(|id| !id.trim().is_empty());
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::SetOfficeTaskFilter(filter) => {
                self.office_task_filter = filter;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::ToggleWorkflowCardCollapsed(workflow_id) => {
                if !self.collapsed_workflow_cards.remove(&workflow_id) {
                    self.collapsed_workflow_cards.insert(workflow_id);
                }
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::ResolveWorkflowReview { workflow_id } => {
                if let Some(cmd_id) = self.resolve_workflow_review_for(workflow_id) {
                    Ok(DispatchAck::CommandSent(cmd_id))
                } else {
                    Ok(DispatchAck::LocalStateChanged)
                }
            }
            AppIntent::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids } => {
                self.require_office_manage()?;
                let id =
                    self.send_cmd(Command::SaveOfficeRoom { room_id, name, description, avatar_key, skill_ids })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DeleteOfficeRoom { room_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DeleteOfficeRoom { room_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CreateOfficeTask { room_id, title, summary } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::CreateOfficeTask { room_id, title, summary })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::UpdateOfficeTaskStatus { task_id, status } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::UpdateOfficeTaskStatus { task_id, status })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::AddOfficeSubtask { task_id, title, assignee } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::AddOfficeSubtask { task_id, title, assignee })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::ToggleOfficeSubtask { task_id, subtask_id, done } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::ToggleOfficeSubtask { task_id, subtask_id, done })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DeleteOfficeSubtask { task_id, subtask_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DeleteOfficeSubtask { task_id, subtask_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::SaveOfficeSchedule {
                schedule_id,
                room_id,
                name,
                prompt,
                representative_skill,
                cron_expr,
                enabled,
                avatar_key,
                subtasks,
                favorite,
            } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::SaveOfficeSchedule {
                    schedule_id,
                    room_id,
                    name,
                    prompt,
                    representative_skill,
                    cron_expr,
                    enabled,
                    avatar_key,
                    subtasks,
                    favorite,
                })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DeleteOfficeSchedule { schedule_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DeleteOfficeSchedule { schedule_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RunOfficeScheduleNow { schedule_id } => {
                self.require_office_manage()?;
                let id =
                    self.send_cmd(Command::RunOfficeScheduleNow { schedule_id, extra_prompt: None, session_id: None })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RunOfficeScheduleWithPrompt { schedule_id, extra_prompt, session_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::RunOfficeScheduleNow { schedule_id, extra_prompt, session_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::CancelEmployeeRun { session_id } => {
                let id = self.send_cmd(Command::CancelEmployeeRun { session_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::ProposeEmployeeImprovement { schedule_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::ProposeEmployeeImprovement { schedule_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::ApplyEmployeeImprovement { proposal_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::ApplyEmployeeImprovement { proposal_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RollbackEmployeeRevision { proposal_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::RollbackEmployeeRevision { proposal_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::DismissEmployeeImprovement { proposal_id } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::DismissEmployeeImprovement { proposal_id })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RetireExperimentalEmployee { schedule_id, reason } => {
                self.require_office_manage()?;
                let id = self.send_cmd(Command::RetireExperimentalEmployee { schedule_id, reason })?;
                Ok(DispatchAck::CommandSent(id))
            }
            AppIntent::RequestEmployeeDraftFromChat { session_id } => {
                self.require_office_manage()?;
                let qid = self.send_query(Query::CompressSessionForEmployee { session_id })?;
                self.pending_compress_query = Some((qid, session_id));
                self.employee_draft = Some(EmployeeDraftVm {
                    session_id,
                    loading: true,
                    suggested_name: String::new(),
                    summary_prompt: String::new(),
                    subtasks: Vec::new(),
                    used_ai: false,
                    error: None,
                });
                Ok(DispatchAck::QuerySent(qid))
            }
            AppIntent::ClearEmployeeDraft => {
                self.pending_compress_query = None;
                self.employee_draft = None;
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::DismissAlertBanner { id } => {
                self.alert_banners.retain(|a| a.id != id);
                Ok(DispatchAck::LocalStateChanged)
            }
            AppIntent::HireEmployeeFromChat {
                room_id,
                room_name: _,
                employee_name,
                manual_prompt,
                cron_expr,
                run_on_schedule,
                favorite,
                avatar_key,
                subtasks,
            } => {
                self.require_office_manage()?;
                let clean_room_id = room_id.trim().to_string();
                let clean_name = employee_name.trim().to_string();
                let clean_prompt = manual_prompt.trim().to_string();
                let clean_cron = cron_expr.trim().to_string();
                if clean_room_id.is_empty() {
                    return Err(FacadeError::InvalidInput("소속 팀을 선택해 주세요.".into()));
                }
                if clean_name.is_empty() {
                    return Err(FacadeError::InvalidInput("직원 이름을 입력해 주세요.".into()));
                }
                if clean_prompt.is_empty() && subtasks.is_empty() {
                    return Err(FacadeError::InvalidInput("업무 매뉴얼 또는 순차 하위작업을 입력해 주세요.".into()));
                }
                if contains_secret_pattern(&clean_name)
                    || contains_secret_pattern(&clean_prompt)
                    || subtasks
                        .iter()
                        .any(|st| contains_secret_pattern(&st.title) || contains_secret_pattern(&st.prompt))
                {
                    return Err(FacadeError::SecretInFavoriteForbidden);
                }
                let effective_cron = if run_on_schedule {
                    if clean_cron.is_empty() {
                        return Err(FacadeError::InvalidInput("정기 실행 주기(Cron)를 입력해 주세요.".into()));
                    }
                    clean_cron
                } else if clean_cron.is_empty() {
                    "0 9 * * *".to_string()
                } else {
                    clean_cron
                };

                let cmd_id = self.send_cmd(Command::SaveOfficeSchedule {
                    schedule_id: None,
                    room_id: clean_room_id,
                    name: clean_name,
                    prompt: clean_prompt,
                    representative_skill: None,
                    cron_expr: effective_cron,
                    enabled: run_on_schedule,
                    avatar_key,
                    subtasks,
                    favorite: Some(favorite),
                })?;

                Ok(DispatchAck::CommandSent(cmd_id))
            }
            AppIntent::SetEmployeeFavorite { room_name, employee_name, manual_prompt, favorite } => {
                self.require_office_manage()?;
                let clean_room_name = room_name.trim();
                let clean_name = employee_name.trim();
                let clean_prompt = manual_prompt.trim();
                if clean_name.is_empty() || clean_prompt.is_empty() {
                    return Err(FacadeError::InvalidInput("직원 이름과 업무 매뉴얼이 필요합니다.".into()));
                }
                if contains_secret_pattern(clean_name) || contains_secret_pattern(clean_prompt) {
                    return Err(FacadeError::SecretInFavoriteForbidden);
                }
                if favorite {
                    self.upsert_employee_favorite(clean_room_name, clean_name, clean_prompt);
                } else {
                    self.remove_employee_favorite(clean_room_name, clean_name);
                }
                Ok(DispatchAck::LocalStateChanged)
            }
        }
    }

    fn upsert_employee_favorite(&mut self, room_name: &str, employee_name: &str, manual_prompt: &str) {
        let fav_label = employee_favorite_label(room_name, employee_name);
        let fallback_label = format!("직원: {}", employee_name.trim());
        let fav_id = if let Some(existing) =
            self.prompt_favorites.iter_mut().find(|f| f.label == fav_label || f.label == fallback_label)
        {
            existing.label = fav_label.clone();
            existing.body = manual_prompt.to_string();
            existing.mode = SessionMode::Orchestration;
            existing.pinned = true;
            existing.id.clone()
        } else {
            let id = format!("emp-{}", Uuid::now_v7());
            self.prompt_favorites.push(PromptFavoriteVm {
                id: id.clone(),
                label: fav_label.clone(),
                body: manual_prompt.to_string(),
                mode: SessionMode::Orchestration,
                pinned: true,
            });
            id
        };
        if self.state.connected && self.transport.is_some() {
            let _ = self.send_query(Query::SavePromptFavorite {
                id: fav_id,
                label: fav_label,
                body: manual_prompt.to_string(),
                mode: SessionMode::Orchestration.as_wire_str().to_string(),
                pinned: true,
            });
        }
    }

    fn remove_employee_favorite(&mut self, room_name: &str, employee_name: &str) {
        let fav_label = employee_favorite_label(room_name, employee_name);
        let fallback_label = format!("직원: {}", employee_name.trim());
        let removed_ids: Vec<String> = self
            .prompt_favorites
            .iter()
            .filter(|f| f.label == fav_label || f.label == fallback_label)
            .map(|f| f.id.clone())
            .collect();
        self.prompt_favorites.retain(|f| !removed_ids.contains(&f.id));
        if self.state.connected && self.transport.is_some() {
            for id in removed_ids {
                let _ = self.send_query(Query::DeletePromptFavorite { id });
            }
        }
    }

    fn is_office_employee_session(&self, session_id: SessionId) -> bool {
        self.state.session(session_id).is_some_and(|s| s.office_room_id.is_some())
            || self.state.office.schedules.iter().any(|sched| sched.active_session_id == Some(session_id))
    }

    fn session_alert_label(&self, session_id: SessionId) -> String {
        if let Some(title) = self.session_titles.get(&session_id).map(String::as_str).filter(|t| !t.is_empty()) {
            return title.to_string();
        }
        if let Some(s) = self.state.session(session_id) {
            if let Some(prompt_title) = first_user_prompt_title(s) {
                return prompt_title;
            }
            if let Some(name) = s.workspace.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()) {
                return name.to_string();
            }
        }
        "세션".to_string()
    }

    #[allow(clippy::too_many_arguments)]
    fn record_session_alert(
        &mut self,
        event_id: Uuid,
        session_id: SessionId,
        kind: SessionAlertKind,
        title: String,
        message: String,
        employee_id: Option<String>,
        room_id: Option<String>,
        is_live: bool,
    ) {
        let badge = match kind {
            SessionAlertKind::NeedsInput | SessionAlertKind::NeedsApproval => {
                Some(SessionNotificationBadge::NeedsInput)
            }
            SessionAlertKind::Completed | SessionAlertKind::Failed => {
                let currently_viewing = self.section == AppSection::Chat && self.selected_session == Some(session_id);
                (!currently_viewing).then_some(SessionNotificationBadge::CompletedUnread)
            }
        };
        if let Some(b) = badge {
            self.session_notifications.insert(session_id, b);
        } else {
            self.session_notifications.remove(&session_id);
        }
        if is_live {
            let banner_id = event_id.to_string();
            self.alert_banners.retain(|a| !(a.session_id == session_id && a.kind == kind));
            self.alert_banners.push(InAppAlertVm {
                id: banner_id.clone(),
                session_id,
                kind,
                title: title.clone(),
                message: message.clone(),
                employee_id,
                room_id,
            });
            if self.alert_banners.len() > 8 {
                self.alert_banners.drain(0..self.alert_banners.len() - 8);
            }
            if self.user_preferences.notifications_enabled {
                self.pending_os_notifications.push(OsNotificationVm {
                    id: banner_id,
                    session_id,
                    title,
                    body: message,
                });
            }
        }
    }

    fn session_summary(&self, s: &Session) -> SessionSummaryVm {
        let mut summary = SessionSummaryVm::from(s);
        let linked_emp = self.state.office.schedules.iter().find(|sched| {
            sched.active_session_id == Some(s.id)
                || sched.last_task_id.as_deref().is_some_and(|tid| {
                    self.state.office.tasks.iter().any(|t| t.id == tid && t.session_id == Some(s.id))
                })
        });
        if let Some(sched) = linked_emp {
            summary.employee_id = Some(sched.id.clone());
            if sched.is_running && sched.total_steps > 0 {
                summary.progress = Some((sched.completed_steps, sched.total_steps));
            }
        }
        summary.title = self
            .session_titles
            .get(&s.id)
            .cloned()
            .or_else(|| linked_emp.map(|sched| sched.name.clone()))
            .or_else(|| first_user_prompt_title(s));
        summary.mode = self.session_modes.get(&s.id).copied().unwrap_or(self.user_preferences.default_session_mode);
        if self.pending_send_sessions.contains_key(&s.id) {
            summary.busy = true;
        }
        summary.notification = if summary.pending_approvals > 0 {
            Some(SessionNotificationBadge::NeedsInput)
        } else {
            self.session_notifications.get(&s.id).copied()
        };
        summary
    }

    /// Current user preferences (`Personal Settings`).
    pub fn user_preferences(&self) -> &UserPreferencesVm {
        &self.user_preferences
    }

    /// Saved prompt favorites ordered with pinned items first (`POL-UI-03`).
    pub fn prompt_favorites(&self) -> Vec<PromptFavoriteVm> {
        let mut out: Vec<PromptFavoriteVm> = self.prompt_favorites.iter().filter(|f| f.pinned).cloned().collect();
        out.extend(self.prompt_favorites.iter().filter(|f| !f.pinned).cloned());
        out
    }

    /// Returns the mode assigned to `session_id` (falling back to default preference).
    pub fn session_mode(&self, session_id: SessionId) -> SessionMode {
        self.session_modes.get(&session_id).copied().unwrap_or(self.user_preferences.default_session_mode)
    }

    /// Returns the custom title alias assigned to `session_id`, if any.
    pub fn session_title(&self, session_id: SessionId) -> Option<&str> {
        self.session_titles.get(&session_id).map(String::as_str)
    }

    /// Current session search query text.
    pub fn session_query(&self) -> &str {
        &self.session_query
    }

    /// Current session mode filter (`None` means all modes).
    pub fn session_mode_filter(&self) -> Option<SessionMode> {
        self.session_mode_filter
    }

    /// True when the session list is filtered to running/pending-approval sessions only.
    pub fn session_busy_only(&self) -> bool {
        self.session_busy_only
    }

    /// Sessions matching `session_query`, `session_mode_filter`, and `session_busy_only`,
    /// excluding child workflow sessions (`hidden_from_sidebar == true`, `ORCH-12`).
    pub fn filtered_sessions(&self) -> Vec<SessionSummaryVm> {
        let q = self.session_query.trim().to_lowercase();
        self.state
            .sessions
            .iter()
            .filter(|s| !is_sidebar_hidden(s))
            .map(|s| self.session_summary(s))
            .filter(|s| {
                if self.session_busy_only && !s.busy && s.pending_approvals == 0 {
                    return false;
                }
                if let Some(mode) = self.session_mode_filter
                    && s.mode != mode
                {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let ws = s.workspace.to_string_lossy().to_lowercase();
                let title_match = s.title.as_ref().is_some_and(|t| t.to_lowercase().contains(&q));
                let model_match = s.model.as_ref().is_some_and(|m| m.to_lowercase().contains(&q));
                let agent_match = agent_display_label(s.agent).to_lowercase().contains(&q)
                    || agent_short_label(s.agent).to_lowercase().contains(&q);
                let mode_match =
                    s.mode.label().to_lowercase().contains(&q) || s.mode.short_label().to_lowercase().contains(&q);
                ws.contains(&q) || title_match || model_match || agent_match || mode_match
            })
            .collect()
    }

    /// Light projection for always-visible chrome; see [`AppOverviewVm`].
    pub fn overview(&self) -> AppOverviewVm {
        AppOverviewVm {
            connected: self.state.connected,
            is_owner: self.state.is_owner,
            office_access: self.state.office_access,
            local_cli_control: self.state.local_cli_control,
            status: self.state.status.clone(),
            sessions: self
                .state
                .sessions
                .iter()
                .filter(|s| !is_sidebar_hidden(s))
                .map(|s| self.session_summary(s))
                .collect(),
            pending_approvals: self
                .state
                .pending_approvals()
                .into_iter()
                .map(|(session_id, req)| ApprovalCardVm { session_id, request: req.clone() })
                .collect(),
            office_pending_review_count: self.office_pending_review_count(),
        }
    }

    fn resolve_workflow_review_for(&mut self, workflow_id: WorkflowId) -> Option<CommandId> {
        self.dismissed_workflow_cards.insert(workflow_id);
        let mut linked_task_id: Option<String> = None;
        if let Some(wf) = self.state.workflows.iter_mut().find(|w| w.id == workflow_id) {
            wf.awaiting_review = false;
            linked_task_id = wf.office_task_id.clone();
        }
        if linked_task_id.is_none() {
            linked_task_id =
                self.state.office.tasks.iter().find(|t| t.workflow_id == Some(workflow_id)).map(|t| t.id.clone());
        }
        if let Some(task_id) = linked_task_id
            && self.can_manage_office()
            && self.state.connected
            && self.transport.is_some()
        {
            return self.send_cmd(Command::UpdateOfficeTaskStatus { task_id, status: OfficeTaskStatus::Done }).ok();
        }
        None
    }

    fn project_unified_workflows(&self, parent_session_id: SessionId) -> Vec<UnifiedWorkflowCardVm> {
        self.state
            .workflows
            .iter()
            .filter(|wf| {
                wf.parent_session_id == Some(parent_session_id) && !self.dismissed_workflow_cards.contains(&wf.id)
            })
            .map(|wf| {
                let mut completed_steps = 0usize;
                let steps = wf
                    .steps
                    .iter()
                    .map(|(step_id, state)| {
                        let meta = wf.step_meta.get(step_id);
                        let is_running = matches!(state, StepState::Running { .. });
                        let is_done = matches!(state, StepState::Done);
                        let is_failed = matches!(state, StepState::Failed { .. });
                        if is_done {
                            completed_steps += 1;
                        }
                        let state_label = match state {
                            StepState::Pending => "대기 중".to_string(),
                            StepState::Running { .. } => "진행 중".to_string(),
                            StepState::Done => "완료".to_string(),
                            StepState::Failed { reason } => {
                                let trimmed = reason.trim();
                                if trimmed.is_empty() { "실패".to_string() } else { format!("실패: {trimmed}") }
                            }
                            StepState::Skipped { reason } => {
                                let trimmed = reason.trim();
                                if trimmed.is_empty() {
                                    "건너뜀".to_string()
                                } else {
                                    format!("건너뜀: {trimmed}")
                                }
                            }
                        };
                        let title = meta
                            .and_then(|m| m.step_title.as_deref())
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                            .unwrap_or(step_id.as_str())
                            .to_string();
                        WorkflowStepProgressVm {
                            step_id: step_id.clone(),
                            role_id: meta.and_then(|m| m.role_id.clone()),
                            title,
                            state_label,
                            is_running,
                            is_done,
                            is_failed,
                            summary: meta.and_then(|m| m.summary.clone()),
                            artifact_ids: meta.map(|m| m.artifact_ids.clone()).unwrap_or_default(),
                        }
                    })
                    .collect::<Vec<_>>();
                let summary =
                    wf.summary.clone().or_else(|| wf.finished.as_ref().and_then(|(_, reason)| reason.clone()));
                UnifiedWorkflowCardVm {
                    workflow_id: wf.id,
                    name: wf.name.clone(),
                    batch_approved: wf.batch_approved,
                    office_room_id: wf.office_room_id.clone(),
                    collapsed: self.collapsed_workflow_cards.contains(&wf.id),
                    finished: wf.finished.is_some(),
                    awaiting_review: wf.awaiting_review,
                    completed_steps,
                    total_steps: wf.steps.len(),
                    summary,
                    steps,
                }
            })
            .collect()
    }

    /// Produces an immutable ViewModel snapshot for the presentation layer.
    pub fn snapshot(&self) -> AppSnapshot {
        let AppOverviewVm {
            connected,
            is_owner,
            office_access,
            local_cli_control,
            status,
            sessions,
            pending_approvals,
            office_pending_review_count,
        } = self.overview();

        let active_session = self.selected_session.and_then(|id| self.state.session(id)).map(|s| {
            let total_items = s.items.len();
            let visible_limit = self.visible_item_limits.get(&s.id).copied().unwrap_or(DEFAULT_CHAT_PAGE_SIZE);
            let start = total_items.saturating_sub(visible_limit);
            let summary = self.session_summary(s);
            let active_activity = if summary.busy {
                if let Some(tool) = s.active_tool.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                    Some(tool.to_string())
                } else if matches!(s.task, Some((_, TaskState::WaitingForApproval { .. }))) {
                    Some("승인 대기 중".to_string())
                } else if let Some(act) =
                    s.active_route.as_ref().and_then(|r| r.activity.as_deref()).map(str::trim).filter(|v| !v.is_empty())
                {
                    Some(act.to_string())
                } else if !s.streaming.is_empty() {
                    Some("응답 작성 중".to_string())
                } else {
                    Some("작업 처리 중".to_string())
                }
            } else {
                None
            };
            ActiveSessionVm {
                summary,
                items: s.items[start..].to_vec(),
                has_more_history: start > 0,
                total_items,
                streaming: s.streaming.clone(),
                task: s.task.clone(),
                artifacts: s.artifacts.clone(),
                active_route: s.active_route.clone(),
                active_activity,
                assistant_routes: s.assistant_routes.clone(),
                assistant_metrics: s.assistant_metrics.clone(),
                unified_workflows: self.project_unified_workflows(s.id),
            }
        });

        AppSnapshot {
            connected,
            syncing_history: self.is_replaying(),
            is_owner,
            office_access,
            local_cli_control,
            status,
            last_error: self.state.last_error.clone(),
            section: self.section,
            sessions,
            active_session,
            pending_approvals,
            uncertain_publishes: self.uncertain_publishes.clone(),
            media_view: self.media_view.clone(),
            workflows: self.state.workflows.clone(),
            office: self.state.office.clone(),
            office_tab: self.office_tab,
            selected_office_room_id: self.selected_office_room_id.clone(),
            office_task_filter: self.office_task_filter,
            office_pending_review_count,
            user_preferences: self.user_preferences.clone(),
            prompt_favorites: self.prompt_favorites(),
            session_query: self.session_query.clone(),
            session_mode_filter: self.session_mode_filter,
            session_busy_only: self.session_busy_only,
            alert_banners: self.alert_banners.clone(),
            employee_draft: self.employee_draft.clone(),
            local_workspaces: self.local_workspaces.clone(),
        }
    }

    /// Drains one-shot live OS notifications queued since the previous poll (`UX-12`).
    pub fn take_pending_os_notifications(&mut self) -> Vec<OsNotificationVm> {
        std::mem::take(&mut self.pending_os_notifications)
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
            providers: &a.providers,
            providers_loading: self.state.providers_loading,
            error: &a.error,
            audit: &self.state.audit,
            workflows: &self.state.workflows,
        }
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
        job: PendingMediaUpload,
    ) {
        rt.spawn(async move {
            let res = crate::media_upload::stream_file_to_clipflow(&target, &job.local_path).await;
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
            && cached.expires_at > now + std::time::Duration::from_secs(60)
        {
            Self::spawn_media_upload_on_rt(
                &rt,
                cached.target.clone(),
                PendingMediaUpload { local_path, delete_local_after, reply: tx },
            );
            return rx;
        }

        if let Some(env_target) = crate::media_upload::UploadTarget::from_runtime_env() {
            Self::spawn_media_upload_on_rt(
                &rt,
                env_target,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct MockTransport {
        commands: RefCell<Vec<(CommandId, Command)>>,
        queries: RefCell<Vec<(Uuid, Query)>>,
        runtime: Option<tokio::runtime::Handle>,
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

        fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
            self.runtime.clone()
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
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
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
        assert_eq!(transport.queries.borrow().len(), 2);
        assert_eq!(transport.queries.borrow()[0].1, Query::RoutingPreferences);
        assert_eq!(transport.queries.borrow()[1].1, Query::Skills);
    }

    #[test]
    fn facade_tracks_running_task_cancel_and_session_close_fallback() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        let (s1, s2, t1) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        app.on_event(&host_ev(
            1,
            s1,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: None,
                workspace: "/a".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        app.on_event(&host_ev(
            2,
            s2,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: None,
                workspace: "/b".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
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
            EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: None,
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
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
            EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: Some("m".into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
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
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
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
            warning: None,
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
                role_id: None,
                profile_id: None,
                model: None,
                agent: None,
            }],
            max_parallel: 1,
            budget_usd: Some(1.0),
            model: None,
            agent: AgentKind::Mock,
            parent_session_id: None,
            batch_approved: false,
            office_room_id: None,
            office_task_id: None,
        };
        app.on_event(&host_ev(
            7,
            wid,
            None,
            EventBody::WorkflowStarted {
                spec: wf_spec,
                parent_session_id: None,
                batch_approved: false,
                office_room_id: None,
                office_task_id: None,
            },
        ));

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
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), 7);

        for res in [
            QueryResult::Devices {
                devices: vec![DeviceInfo {
                    id: "d1".into(),
                    name: "iPhone".into(),
                    paired_at: 100,
                    office_access: OfficeAccessLevel::Off,
                    local_cli_control: false,
                    account_access: false,
                }],
            },
            QueryResult::Skills {
                skills: vec![SkillInfo {
                    id: "blog".into(),
                    version: "1.0.0".into(),
                    builtin: true,
                    description: "Blog writer".into(),
                    allowed_tools: vec!["Read".into()],
                    representative: false,
                    companion_skills: vec![],
                    default_room: None,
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

    #[test]
    fn user_preferences_and_prompt_favorites_enforce_secret_guard_and_pin_ordering() {
        let mut app: AppFacade<MockTransport> = AppFacade::new(None);

        // Starter favorites are pre-populated with web/blog workflows and zero secrets.
        let initial = app.prompt_favorites();
        assert_eq!(initial.len(), 4);
        assert!(initial.iter().any(|f| f.label == "웹 최저가 비교" && f.mode == SessionMode::BrowserTask));
        assert!(initial.iter().any(|f| f.label == "웹 페이지 요약" && f.mode == SessionMode::BrowserTask));
        assert!(initial.iter().any(|f| f.label == "/browser-operator" && f.body == "/browser-operator "));
        assert!(initial.iter().any(|f| f.label == "/naver-blog" && f.mode == SessionMode::BlogPost));

        // Reject secret patterns in body or label (POL-UI-03).
        for bad_body in [
            "내 키는 sk-ant-api03-1234567890",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9",
            "네이버 로그인 password=supersecret",
            "API_KEY=abcd1234",
        ] {
            assert_eq!(
                app.dispatch(AppIntent::SavePromptFavorite {
                    id: None,
                    label: "잘못된 프롬프트".into(),
                    body: bad_body.into(),
                    mode: SessionMode::GeneralChat,
                    pinned: false,
                }),
                Err(FacadeError::SecretInFavoriteForbidden),
                "secret body must be rejected: {bad_body}"
            );
        }
        assert_eq!(
            app.dispatch(AppIntent::SavePromptFavorite {
                id: None,
                label: "sk-ant-leak".into(),
                body: "정상 본문".into(),
                mode: SessionMode::GeneralChat,
                pinned: false,
            }),
            Err(FacadeError::SecretInFavoriteForbidden)
        );
        assert_eq!(
            app.dispatch(AppIntent::SavePromptFavorite {
                id: None,
                label: "빈 본문".into(),
                body: "   ".into(),
                mode: SessionMode::GeneralChat,
                pinned: false,
            }),
            Err(FacadeError::EmptyMessage)
        );

        // Add an unpinned favorite, toggle pin, and delete.
        assert_eq!(
            app.dispatch(AppIntent::SavePromptFavorite {
                id: Some("custom-1".into()),
                label: String::new(),
                body: "과장 형용사 빼고 사실 위주로 다듬어줘".into(),
                mode: SessionMode::BlogPost,
                pinned: false,
            }),
            Ok(DispatchAck::LocalStateChanged)
        );
        let after_add = app.prompt_favorites();
        assert_eq!(after_add.len(), 5);
        assert_eq!(after_add.last().unwrap().id, "custom-1");
        assert!(!after_add.last().unwrap().pinned);
        assert!(!after_add.last().unwrap().label.is_empty(), "empty label auto-derives from body");

        assert_eq!(
            app.dispatch(AppIntent::TogglePromptFavoritePin { id: "custom-1".into() }),
            Ok(DispatchAck::LocalStateChanged)
        );
        assert!(app.prompt_favorites().iter().find(|f| f.id == "custom-1").unwrap().pinned);

        assert_eq!(
            app.dispatch(AppIntent::DeletePromptFavorite { id: "custom-1".into() }),
            Ok(DispatchAck::LocalStateChanged)
        );
        assert_eq!(app.prompt_favorites().len(), 4);
        assert_eq!(
            app.dispatch(AppIntent::DeletePromptFavorite { id: "missing".into() }),
            Err(FacadeError::FavoriteNotFound)
        );

        // UserPreferencesVm updates round-trip through snapshot.
        let prefs = UserPreferencesVm {
            appearance: AppearanceMode::Dark,
            default_session_mode: SessionMode::BrowserTask,
            default_agent: AgentKind::Agy,
            default_model: Some("gemini-2.5-pro".into()),
            cellular_preview_fallback: false,
            notifications_enabled: false,
            complex_plan_confirm: true,
            cross_platform_fallback: false,
            cross_platform_priority: Vec::new(),
            auto_compact_enabled: true,
            auto_compact_threshold_chars: DEFAULT_AUTO_COMPACT_THRESHOLD_CHARS,
        };
        assert_eq!(app.dispatch(AppIntent::UpdateUserPreferences(prefs.clone())), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(app.snapshot().user_preferences, prefs);
        assert_eq!(app.dispatch(AppIntent::SetAppearance(AppearanceMode::Light)), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(app.user_preferences().appearance, AppearanceMode::Light);
    }

    #[test]
    fn session_modes_aliases_and_filters_project_cleanly() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        // Set default mode to BrowserTask, then create s1 via default and s2 with explicit BlogPost mode.
        app.dispatch(AppIntent::UpdateUserPreferences(UserPreferencesVm {
            default_session_mode: SessionMode::BrowserTask,
            ..UserPreferencesVm::default()
        }))
        .unwrap();

        let (s1, s2, s3, t2) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        app.on_event(&host_ev(
            1,
            s1,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/web".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        let DispatchAck::CommandSent(cmd2) = app
            .create_session_with_mode(AgentKind::Claude, Some("opus".into()), "/blog".into(), SessionMode::BlogPost)
            .unwrap()
        else {
            panic!("expected CommandSent");
        };
        app.on_event(&host_ev(
            2,
            s2,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("opus".into()),
                workspace: "/blog".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: cmd2,
            outcome: Outcome::Ok { session_id: Some(s2), task_id: None },
        }));
        app.on_event(&host_ev(
            3,
            s3,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/chat".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        app.dispatch(AppIntent::SetSessionMode { session_id: s3, mode: SessionMode::GeneralChat }).unwrap();
        app.dispatch(AppIntent::RenameSession { session_id: s2, title: Some("성수동 맛집 리뷰".into()) }).unwrap();
        app.on_event(&host_ev(4, s2, Some(t2), EventBody::TaskStateChanged { state: TaskState::Running }));

        assert_eq!(app.session_mode(s1), SessionMode::BrowserTask);
        assert_eq!(app.session_mode(s2), SessionMode::BlogPost);
        assert_eq!(app.session_mode(s3), SessionMode::GeneralChat);
        assert_eq!(app.session_title(s2), Some("성수동 맛집 리뷰"));

        // Mode filter: BrowserTask only -> [s1].
        app.dispatch(AppIntent::SetSessionFilter {
            query: String::new(),
            mode_filter: Some(SessionMode::BrowserTask),
            busy_only: false,
        })
        .unwrap();
        assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s1]);

        // Busy-only filter -> [s2].
        app.dispatch(AppIntent::SetSessionFilter { query: String::new(), mode_filter: None, busy_only: true }).unwrap();
        assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s2]);

        // Query search matches custom session alias.
        app.dispatch(AppIntent::SetSessionFilter { query: "성수동".into(), mode_filter: None, busy_only: false })
            .unwrap();
        assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s2]);

        // Clearing alias falls back to None.
        app.dispatch(AppIntent::RenameSession { session_id: s2, title: Some("  ".into()) }).unwrap();
        assert_eq!(app.session_title(s2), None);
    }

    #[test]
    fn sections_media_view_uncertain_publishes_and_always_ask_tool_rules() {
        let mut app: AppFacade<MockTransport> = AppFacade::new(None);

        // S2 / S5 / S6 top-level sections round-trip through snapshot.
        for sec in [AppSection::Home, AppSection::Approvals, AppSection::BrowserView] {
            assert_eq!(app.dispatch(AppIntent::SelectSection(sec)), Ok(DispatchAck::LocalStateChanged));
            assert_eq!(app.snapshot().section, sec);
        }

        // ALWAYS_ASK tools must always hide ApproveForSession.
        for tool in [
            "mcp__pao__browser_login",
            "mcp__pao__browser_resume",
            "mcp__pao__blog_publish",
            "browser_login",
            "browser_resume",
            "blog_publish",
        ] {
            assert!(is_always_ask_tool(tool), "expected always-ask for {tool}");
        }
        for tool in ["Bash", "Write", "mcp__pao__blog_draft_save", "mcp__pao__workflow_run"] {
            assert!(!is_always_ask_tool(tool), "expected session-approvable for {tool}");
        }

        // Uncertain publish projection & resolution.
        let uncertain = UncertainPublishVm {
            id: "pub-1".into(),
            channel: "naver-blog".into(),
            account_alias: "main".into(),
            revision_hash: "abcdef123456".into(),
            summary: "발행 응답 타임아웃으로 원격 게시 여부 불명".into(),
        };
        app.push_uncertain_publish(uncertain.clone());
        app.push_uncertain_publish(uncertain.clone()); // deduplicated by id
        assert_eq!(app.snapshot().uncertain_publishes, vec![uncertain]);
        app.resolve_uncertain_publish("pub-1");
        assert!(app.snapshot().uncertain_publishes.is_empty());
    }

    /// `UX-10@1`: capture is requested only while the browser view is open, re-requested
    /// after a reconnect, and the in-memory frame is dropped when the view closes.
    #[test]
    fn browser_view_watches_only_while_open_and_drops_frames_on_close() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let watches = |app: &AppFacade<MockTransport>| -> Vec<bool> {
            let t = app.transport.as_ref().unwrap();
            t.queries
                .borrow()
                .iter()
                .filter_map(|(_, q)| match q {
                    Query::WatchBrowser { on } => Some(*on),
                    _ => None,
                })
                .collect()
        };

        app.dispatch(AppIntent::SelectSection(AppSection::Chat)).unwrap();
        assert_eq!(watches(&app), Vec::<bool>::new());
        app.dispatch(AppIntent::SelectSection(AppSection::BrowserView)).unwrap();
        app.dispatch(AppIntent::SelectSection(AppSection::BrowserView)).unwrap();
        assert_eq!(watches(&app), vec![true], "re-selecting the open view does not restart capture");
        assert_eq!(app.media_view().state, MediaViewState::Connecting);

        let sid = Uuid::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::BrowserFrame {
            session_id: sid,
            title: "블로그 글쓰기".into(),
            url: "https://blog.example/write".into(),
            jpeg_base64: "/9j/AA==".into(),
        }));
        let mv = app.snapshot().media_view;
        assert_eq!(mv.state, MediaViewState::Streaming);
        assert_eq!(
            (mv.session_id, mv.tab_label.as_str(), mv.frame.as_deref()),
            (Some(sid), "블로그 글쓰기", Some("/9j/AA=="))
        );
        assert_eq!(mv.frame_seq, 1);
        assert!(
            app.transport.as_ref().unwrap().queries.borrow().iter().any(|(_, q)| *q == Query::BrowserFrameAck),
            "each frame is acked so the host sends the next"
        );

        app.on_event(&ClientEvent::Host(HostMsg::BrowserIdle));
        assert_eq!(app.media_view().state, MediaViewState::Idle);
        assert_eq!(app.media_view().frame, None);

        app.on_event(&ClientEvent::Disconnected("x".into()));
        app.on_event(&ClientEvent::Connected);
        assert_eq!(watches(&app), vec![true, true], "watch is re-requested on reconnect");

        app.dispatch(AppIntent::SelectSection(AppSection::Chat)).unwrap();
        assert_eq!(watches(&app), vec![true, true, false]);
        app.on_event(&ClientEvent::Host(HostMsg::BrowserFrame {
            session_id: sid,
            title: "late".into(),
            url: String::new(),
            jpeg_base64: "/9j/BB==".into(),
        }));
        assert_eq!(app.media_view().frame, None, "a late frame after closing is not kept");
    }

    #[test]
    fn e2e_favorites_providers_and_uncertain_publishes_sync_over_transport() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        // RefreshAdmin dispatches the new v21 additive queries.
        for res in [AdminResource::PromptFavorites, AdminResource::Providers, AdminResource::UncertainPublishes] {
            assert!(matches!(app.dispatch(AppIntent::RefreshAdmin(res)), Ok(DispatchAck::QuerySent(_))));
        }

        // Connected SavePromptFavorite / DeletePromptFavorite persist via CommandTransport
        // while still rejecting secrets before sending.
        assert_eq!(
            app.dispatch(AppIntent::SavePromptFavorite {
                id: Some("bad".into()),
                label: "bad".into(),
                body: "sk-ant-api03-1234567890".into(),
                mode: SessionMode::GeneralChat,
                pinned: false,
            }),
            Err(FacadeError::SecretInFavoriteForbidden)
        );
        assert!(matches!(
            app.dispatch(AppIntent::SavePromptFavorite {
                id: Some("sync-1".into()),
                label: "Synced".into(),
                body: "Summarize carefully".into(),
                mode: SessionMode::BlogPost,
                pinned: true,
            }),
            Ok(DispatchAck::QuerySent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::DeletePromptFavorite { id: "sync-1".into() }),
            Ok(DispatchAck::QuerySent(_))
        ));

        let sent = app.transport.as_ref().unwrap().queries.borrow();
        assert_eq!(sent.len(), 6);
        assert_eq!(sent[0].1, Query::RoutingPreferences);
        assert_eq!(sent[1].1, Query::PromptFavorites);
        assert_eq!(sent[2].1, Query::Providers);
        assert_eq!(sent[3].1, Query::UncertainPublishes);
        assert_eq!(
            sent[4].1,
            Query::SavePromptFavorite {
                id: "sync-1".into(),
                label: "Synced".into(),
                body: "Summarize carefully".into(),
                mode: "blog_post".into(),
                pinned: true,
            }
        );
        assert_eq!(sent[5].1, Query::DeletePromptFavorite { id: "sync-1".into() });
        drop(sent);

        // Incoming QueryResults project cleanly into snapshot and admin_panel.
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::PromptFavorites {
                favorites: vec![PromptFavoriteWire {
                    id: "host-fav".into(),
                    label: "Host Fav".into(),
                    body: "Check facts".into(),
                    mode: "browser_task".into(),
                    pinned: true,
                    shared: false,
                }],
            },
        }));
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::Providers {
                providers: vec![ProviderStatusWire {
                    id: "claude-cli".into(),
                    provider: "anthropic".into(),
                    runtime: "claude_cli".into(),
                    billing: "unknown (CLI)".into(),
                    egress: "approved_cloud".into(),
                    gate_ready: true,
                    gate_reason: None,
                    display_name: "Claude Code CLI".into(),
                    default_model: "sonnet".into(),
                    models: vec![ProviderModelWire {
                        model_id: "sonnet".into(),
                        label: "Sonnet".into(),
                        verification: "verified".into(),
                        failure_reason: None,
                    }],
                    connected: true,
                    connection_reason: None,
                    quota: None,
                }],
            },
        }));
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::UncertainPublishes {
                publishes: vec![UncertainPublishWire {
                    id: "pub-99".into(),
                    channel: "naver-blog".into(),
                    account_alias: "main".into(),
                    revision_hash: "deadbeef".into(),
                }],
            },
        }));

        let snap = app.snapshot();
        assert_eq!(snap.prompt_favorites.len(), 1);
        assert_eq!(snap.prompt_favorites[0].id, "host-fav");
        assert_eq!(snap.prompt_favorites[0].mode, SessionMode::BrowserTask);
        assert_eq!(snap.uncertain_publishes.len(), 1);
        assert_eq!(snap.uncertain_publishes[0].id, "pub-99");

        let panel = app.admin_panel();
        let providers = panel.providers.as_ref().expect("providers projected");
        assert_eq!(providers.len(), 1);
        assert!(providers[0].gate_ready);
    }

    #[test]
    fn session_mode_defaults_to_orchestration_and_classifies_intents() {
        assert_eq!(SessionMode::default(), SessionMode::Orchestration);
        assert_eq!(SessionMode::Orchestration.label(), "오케스트레이션");
        assert_eq!(SessionMode::Orchestration.short_label(), "오케스트");
        assert_eq!(SessionMode::Orchestration.as_wire_str(), "orchestration");
        assert_eq!(SessionMode::from_wire_str("orchestration"), SessionMode::Orchestration);
        assert_eq!(SessionMode::from_wire_str("general_chat"), SessionMode::GeneralChat);
        assert_eq!(SessionMode::from_wire_str("browser_task"), SessionMode::BrowserTask);
        assert_eq!(SessionMode::from_wire_str("blog_post"), SessionMode::BlogPost);
        assert_eq!(UserPreferencesVm::default().default_session_mode, SessionMode::Orchestration);

        assert_eq!(
            classify_orchestration_intent("https://example.com 웹 페이지 최저가 비교해줘"),
            IntentClassification::Matched(SessionMode::BrowserTask)
        );
        assert_eq!(
            classify_orchestration_intent("네이버 블로그 초안 작성해줘"),
            IntentClassification::Matched(SessionMode::BlogPost)
        );
        assert_eq!(
            classify_orchestration_intent("Rust 코드 리팩토링 방법 설명해줘"),
            IntentClassification::Matched(SessionMode::GeneralChat)
        );

        for vague in ["", "   ", "해줘", "이거 처리해", "부탁해", "웹 크롤링해서 블로그 포스팅해줘"]
        {
            assert!(
                matches!(classify_orchestration_intent(vague), IntentClassification::Ambiguous { .. }),
                "expected Ambiguous ask-back for `{vague}`"
            );
        }

        // Free-form conversation auto-assigns without ever blocking.
        assert_eq!(auto_assign_session_mode("https://example.com 최저가 비교해줘"), SessionMode::BrowserTask);
        assert_eq!(auto_assign_session_mode("네이버 블로그 초안 작성해줘"), SessionMode::BlogPost);
        assert_eq!(auto_assign_session_mode("안녕 오늘 뭐하지?"), SessionMode::GeneralChat);
        assert_eq!(auto_assign_session_mode("도와줘"), SessionMode::GeneralChat);
    }

    #[test]
    fn reverse_chat_pagination_slices_latest_tail_and_loads_older_messages() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: None,
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));

        let total = DEFAULT_CHAT_PAGE_SIZE + 25;
        for i in 0..total {
            let tid = Uuid::now_v7();
            app.on_event(&host_ev((i + 2) as u64, sid, Some(tid), EventBody::TaskCreated { text: format!("msg-{i}") }));
        }

        let snap = app.snapshot();
        let active = snap.active_session.expect("active session");
        assert_eq!(active.total_items, total);
        assert!(active.has_more_history);
        assert_eq!(active.items.len(), DEFAULT_CHAT_PAGE_SIZE);
        assert!(matches!(&active.items[0], Item::User(t) if t == "msg-25"));
        assert!(matches!(active.items.last().unwrap(), Item::User(t) if t == &format!("msg-{}", total - 1)));

        // Load 15 older messages -> 45 visible, still 10 hidden.
        assert_eq!(
            app.dispatch(AppIntent::LoadOlderMessages { session_id: sid, step: 15 }),
            Ok(DispatchAck::LocalStateChanged)
        );
        let active = app.snapshot().active_session.unwrap();
        assert_eq!(active.items.len(), DEFAULT_CHAT_PAGE_SIZE + 15);
        assert!(active.has_more_history);
        assert!(matches!(&active.items[0], Item::User(t) if t == "msg-10"));

        // Load remaining older messages -> clamped to total, has_more_history == false.
        assert_eq!(
            app.dispatch(AppIntent::LoadOlderMessages { session_id: sid, step: 50 }),
            Ok(DispatchAck::LocalStateChanged)
        );
        let active = app.snapshot().active_session.unwrap();
        assert_eq!(active.items.len(), total);
        assert!(!active.has_more_history);
        assert!(matches!(&active.items[0], Item::User(t) if t == "msg-0"));
    }

    #[test]
    fn stop_generation_works_during_cold_spawn_and_multi_agent_labels_resolve() {
        assert_eq!(agent_display_label(AgentKind::Claude), "Claude Code");
        assert_eq!(agent_display_label(AgentKind::Agy), "Antigravity (agy)");
        assert_eq!(agent_display_label(AgentKind::Codex), "Codex CLI");
        assert_eq!(agent_short_label(AgentKind::Agy), "agy");

        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Agy,
                model: Some("gemini-2.5-pro".into()),
                workspace: "/agy-ws".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));

        // Immediately after SendMessage (before TaskCreated arrives), session reports busy and can be cancelled.
        assert!(matches!(
            app.dispatch(AppIntent::SendMessage { text: "테스트 질문".into() }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(app.snapshot().active_session.unwrap().summary.busy);
        assert_eq!(app.dispatch(AppIntent::CancelActiveTask), Ok(DispatchAck::LocalStateChanged));

        // Unrelated command errors must NOT wipe a queued cold-spawn cancel.
        let unrelated_cmd = Uuid::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: unrelated_cmd,
            outcome: Outcome::Err { code: ErrorCode::Internal, message: "unrelated".into() },
        }));
        assert!(app.snapshot().active_session.unwrap().summary.busy);

        // When TaskCreated arrives from Host, the queued cancel automatically sends Command::Cancel { task_id }.
        let tid = Uuid::now_v7();
        app.on_event(&host_ev(2, sid, Some(tid), EventBody::TaskCreated { text: "테스트 질문".into() }));
        let sent = app.transport.as_ref().unwrap().commands.borrow();
        assert!(sent.iter().any(|(_, cmd)| matches!(cmd, Command::Cancel { task_id } if *task_id == tid)));
        drop(sent);

        // A failing SendMessage command matching its own CommandId clears the pending busy flag.
        let send_cmd_id = match app.dispatch(AppIntent::SendMessage { text: "실패할 전송".into() }).unwrap() {
            DispatchAck::CommandSent(id) => id,
            other => panic!("expected CommandSent, got {other:?}"),
        };
        assert!(app.snapshot().active_session.unwrap().summary.busy);
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: send_cmd_id,
            outcome: Outcome::Err { code: ErrorCode::Internal, message: "boom".into() },
        }));
        assert!(!app.snapshot().active_session.unwrap().summary.busy);
    }

    #[test]
    fn switch_provider_dispatches_command_and_updates_active_session_projection() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));

        assert!(matches!(
            app.dispatch(AppIntent::SwitchProvider {
                profile_id: "openai-direct".into(),
                model: Some("gpt-4.1".into()),
            }),
            Ok(DispatchAck::CommandSent(_))
        ));

        app.on_event(&host_ev(
            2,
            sid,
            None,
            EventBody::ProviderChanged {
                profile_id: "openai-direct".into(),
                agent: AgentKind::Codex,
                model: Some("gpt-4.1".into()),
                handoff_messages: 2,
            },
        ));

        let active = app.snapshot().active_session.expect("active session");
        assert_eq!(active.summary.profile_id.as_deref(), Some("openai-direct"));
        assert_eq!(active.summary.agent, AgentKind::Codex);
        assert_eq!(active.summary.model.as_deref(), Some("gpt-4.1"));
        assert!(active.items.iter().any(|it| matches!(it, Item::Notice(t) if t.contains("openai-direct"))));
    }

    #[test]
    fn route_attribution_activity_priority_and_turn_metrics_project_into_active_session() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let (sid, tid, aid) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let ev_at = |seq, at, task_id, body| {
            ClientEvent::Host(HostMsg::Event(Event { seq, id: Uuid::now_v7(), at, session_id: sid, task_id, body }))
        };

        app.on_event(&ev_at(
            1,
            1_000,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some(AUTO_MODEL_ID.into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        assert!(app.snapshot().active_session.unwrap().active_activity.is_none());

        // Busy fallback: "작업 처리 중"
        app.on_event(&ev_at(2, 10_000, Some(tid), EventBody::TaskCreated { text: "리팩터링 해줘".into() }));
        app.on_event(&ev_at(3, 10_010, Some(tid), EventBody::TaskStateChanged { state: TaskState::Running }));
        assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("작업 처리 중"));

        // Streaming overrides generic fallback: "응답 작성 중"
        app.on_event(&ClientEvent::Host(HostMsg::Delta { session_id: sid, task_id: tid, text: "분석 중".into() }));
        assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("응답 작성 중"));

        // RouteAssigned.activity overrides streaming
        let route = RouteAttributionWire {
            role_id: "developer".into(),
            role_label: "개발자".into(),
            tier: "medium".into(),
            profile_id: "claude-cli".into(),
            model: "claude-sonnet-4-5".into(),
            mode: "auto".into(),
            activity: Some("코드 수정 중".into()),
            downgraded_from: None,
            cross_fallback_from: None,
        };
        app.on_event(&ev_at(4, 10_100, Some(tid), EventBody::RouteAssigned { attribution: route.clone() }));
        let active = app.snapshot().active_session.unwrap();
        assert_eq!(active.active_route.as_ref(), Some(&route));
        assert_eq!(active.active_activity.as_deref(), Some("코드 수정 중"));

        // WaitingForApproval overrides route.activity
        app.on_event(&ev_at(
            5,
            10_200,
            Some(tid),
            EventBody::TaskStateChanged { state: TaskState::WaitingForApproval { approval_id: aid } },
        ));
        assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("승인 대기 중"));

        // Active tool has highest priority
        app.on_event(&ev_at(6, 10_300, Some(tid), EventBody::TaskStateChanged { state: TaskState::Running }));
        app.on_event(&ev_at(
            7,
            10_350,
            Some(tid),
            EventBody::ToolStarted {
                call_id: "t1".into(),
                name: "Read".into(),
                input: serde_json::json!({"file_path": "/w/src/main.rs"}),
            },
        ));
        assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("Read 실행 중 (main.rs)"));

        app.on_event(&ev_at(
            8,
            10_500,
            Some(tid),
            EventBody::ToolFinished { call_id: "t1".into(), ok: true, output: "done".into() },
        ));
        assert_eq!(app.snapshot().active_session.unwrap().active_activity.as_deref(), Some("코드 수정 중"));

        // Usage before + after AgentMessage and Completed latency projection
        app.on_event(&ev_at(
            9,
            10_900,
            Some(tid),
            EventBody::Usage { input_tokens: 320, output_tokens: 80, cost_usd: None },
        ));
        app.on_event(&ev_at(10, 11_400, Some(tid), EventBody::AgentMessage { text: "리팩터링 완료".into() }));
        app.on_event(&ev_at(
            11,
            11_500,
            Some(tid),
            EventBody::Usage { input_tokens: 80, output_tokens: 45, cost_usd: Some(0.05) },
        ));
        app.on_event(&ev_at(12, 11_750, Some(tid), EventBody::TaskStateChanged { state: TaskState::Completed }));

        let active = app.snapshot().active_session.unwrap();
        assert!(active.active_route.is_none());
        assert!(active.active_activity.is_none());
        let assistant_idx = active.items.iter().position(|it| matches!(it, Item::Assistant(_))).unwrap();
        assert_eq!(active.assistant_routes.get(&assistant_idx), Some(&route));
        assert_eq!(
            active.assistant_metrics.get(&assistant_idx),
            Some(&TurnMetrics { elapsed_ms: Some(1_750), input_tokens: 400, output_tokens: 125 })
        );
    }

    #[test]
    fn workflow_plan_proposed_respond_and_resolved_roundtrip() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let sid = Uuid::now_v7();
        app.on_event(&host_ev(
            1,
            sid,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some(AUTO_MODEL_ID.into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));

        let step = PlannedStepWire {
            id: "step-1".into(),
            role_id: "architect".into(),
            role_label: "아키텍트".into(),
            tier: "high".into(),
            profile_id: "claude-cli".into(),
            model: "opus".into(),
            parallel_group: 0,
            summary: "변경 범위 설계".into(),
            depends_on: vec![],
        };
        app.on_event(&host_ev(
            2,
            sid,
            None,
            EventBody::WorkflowPlanProposed {
                plan_id: "plan-42".into(),
                title: "멀티 스텝 자동 실행".into(),
                steps: vec![step.clone()],
                requires_confirmation: true,
                batch_approval_notice: None,
                representative_skill: None,
            },
        ));
        assert!(app.snapshot().active_session.unwrap().items.contains(&Item::WorkflowPlan {
            plan_id: "plan-42".into(),
            title: "멀티 스텝 자동 실행".into(),
            steps: vec![step.clone()],
            requires_confirmation: true,
            resolution: None,
            batch_approval_notice: None,
            representative_skill: None,
        }));

        assert!(matches!(
            app.dispatch(AppIntent::RespondWorkflowPlan { plan_id: "plan-42".into(), approve: true }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert_eq!(
            app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
            Some(Command::RespondWorkflowPlan { session_id: sid, plan_id: "plan-42".into(), approve: true })
        );

        app.on_event(&host_ev(
            3,
            sid,
            None,
            EventBody::WorkflowPlanResolved { plan_id: "plan-42".into(), approved: true },
        ));
        assert!(app.snapshot().active_session.unwrap().items.contains(&Item::WorkflowPlan {
            plan_id: "plan-42".into(),
            title: "멀티 스텝 자동 실행".into(),
            steps: vec![step],
            requires_confirmation: true,
            resolution: Some(true),
            batch_approval_notice: None,
            representative_skill: None,
        }));
    }

    #[test]
    fn refresh_provider_quotas_and_connected_providers_filter() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        assert!(!app.admin_panel().providers_loading);

        assert!(matches!(app.dispatch(AppIntent::RefreshProviderQuotas), Ok(DispatchAck::QuerySent(_))));
        assert!(app.admin_panel().providers_loading);
        assert_eq!(
            app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
            Some(Query::RefreshProviderQuotas)
        );

        let make_provider = |id: &str, connected: bool, gate_ready: bool| ProviderStatusWire {
            id: id.into(),
            provider: "anthropic".into(),
            runtime: "claude_cli".into(),
            billing: "unknown (CLI)".into(),
            egress: "approved_cloud".into(),
            gate_ready,
            gate_reason: (!gate_ready).then(|| "gate blocked".into()),
            display_name: id.into(),
            default_model: "sonnet".into(),
            models: vec![],
            connected,
            connection_reason: (!connected).then(|| "not logged in".into()),
            quota: None,
        };

        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::Providers {
                providers: vec![
                    make_provider("claude-cli", true, true),
                    make_provider("codex-cli", false, true),
                    make_provider("agy-cli", true, false),
                ],
            },
        }));

        assert!(!app.admin_panel().providers_loading);
        let connected = app.connected_providers();
        assert_eq!(connected.len(), 1);
        assert_eq!(connected[0].id, "claude-cli");
    }

    #[test]
    fn routing_preferences_defaults_toggle_and_host_sync() {
        let mut app = AppFacade::new(Some(MockTransport::default()));

        // Safe defaults (`ORCH-09`, `ORCH-10`)
        assert!(app.user_preferences().complex_plan_confirm);
        assert!(!app.user_preferences().cross_platform_fallback);
        assert!(app.user_preferences().cross_platform_priority.is_empty());
        assert_eq!(app.routing_preferences(), &RoutingPreferencesWire::default());

        // Connecting queries host routing preferences and hydrates both state and user_preferences
        app.on_event(&ClientEvent::Connected);
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow()[0].1, Query::RoutingPreferences);

        let host_prefs = RoutingPreferencesWire {
            complex_plan_confirm: false,
            cross_platform_fallback: true,
            cross_platform_priority: vec!["claude-cli".into(), "codex-cli".into()],
            ..RoutingPreferencesWire::default()
        };
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::RoutingPreferences { preferences: host_prefs.clone() },
        }));
        assert_eq!(app.routing_preferences(), &host_prefs);
        assert_eq!(app.user_preferences().routing_preferences(), host_prefs);

        // Explicit UpdateRoutingPreferences updates local state and dispatches Command::UpdateRoutingPreferences
        let toggled = RoutingPreferencesWire {
            complex_plan_confirm: true,
            cross_platform_fallback: false,
            cross_platform_priority: vec!["claude-cli".into()],
            ..RoutingPreferencesWire::default()
        };
        assert!(matches!(
            app.dispatch(AppIntent::UpdateRoutingPreferences { preferences: toggled.clone() }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert_eq!(app.routing_preferences(), &toggled);
        assert_eq!(app.user_preferences().routing_preferences(), toggled);
        assert_eq!(
            app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
            Some(Command::UpdateRoutingPreferences { preferences: toggled })
        );

        // UpdateUserPreferences also syncs routing changes to Host
        let mut next_vm = app.user_preferences().clone();
        next_vm.cross_platform_fallback = true;
        assert!(matches!(
            app.dispatch(AppIntent::UpdateUserPreferences(next_vm.clone())),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(app.routing_preferences().cross_platform_fallback);
        assert_eq!(
            app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
            Some(Command::UpdateRoutingPreferences { preferences: next_vm.routing_preferences() })
        );
    }

    #[test]
    fn create_session_and_send_creates_session_and_dispatches_message_on_confirmation() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        let ack = app
            .dispatch(AppIntent::CreateSessionAndSend {
                agent: AgentKind::Agy,
                profile_id: Some("agy-cli".into()),
                model: Some("auto".into()),
                workspace: "/work".into(),
                mode: SessionMode::GeneralChat,
                text: "  안녕 PAO  ".into(),
            })
            .expect("auto-create and send should dispatch CreateSession");
        let DispatchAck::CommandSent(create_cmd_id) = ack else {
            panic!("expected CommandSent, got {ack:?}");
        };

        assert_eq!(
            app.transport.as_ref().unwrap().commands.borrow().as_slice(),
            &[(
                create_cmd_id,
                Command::CreateSession { agent: AgentKind::Agy, model: Some("auto".into()), workspace: "/work".into() }
            )]
        );

        let sid = Uuid::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            id: Uuid::now_v7(),
            seq: 1,
            at: 100,
            session_id: sid,
            task_id: None,
            body: EventBody::SessionCreated {
                agent: AgentKind::Agy,
                model: Some("auto".into()),
                workspace: "/work".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        })));
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: create_cmd_id,
            outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
        }));

        assert_eq!(app.selected_session(), Some(sid));
        assert_eq!(app.session_mode(sid), SessionMode::GeneralChat);
        let cmds = app.transport.as_ref().unwrap().commands.borrow();
        assert_eq!(cmds.len(), 2, "expected CreateSession then SendMessage (no redundant SwitchProvider)");
        assert_eq!(cmds[1].1, Command::SendMessage { session_id: sid, text: "안녕 PAO".into() });
        assert!(app.snapshot().active_session.is_some_and(|s| s.summary.busy));
    }

    #[test]
    fn create_session_and_send_switches_non_default_provider_before_sending() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        let DispatchAck::CommandSent(create_cmd_id) = app
            .dispatch(AppIntent::CreateSessionAndSend {
                agent: AgentKind::Codex,
                profile_id: Some("openai-direct".into()),
                model: Some("gpt-4.1".into()),
                workspace: "/work".into(),
                mode: SessionMode::Orchestration,
                text: "코드 리뷰해줘".into(),
            })
            .expect("should create session")
        else {
            panic!("expected CommandSent");
        };

        let sid = Uuid::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            id: Uuid::now_v7(),
            seq: 1,
            at: 100,
            session_id: sid,
            task_id: None,
            body: EventBody::SessionCreated {
                agent: AgentKind::Codex,
                model: Some("gpt-4.1".into()),
                workspace: "/work".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        })));
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: create_cmd_id,
            outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
        }));

        let cmds = app.transport.as_ref().unwrap().commands.borrow();
        assert_eq!(cmds.len(), 3, "expected CreateSession -> SwitchProvider -> SendMessage");
        assert_eq!(
            cmds[1].1,
            Command::SwitchProvider {
                session_id: sid,
                profile_id: "openai-direct".into(),
                model: Some("gpt-4.1".into()),
            }
        );
        assert_eq!(cmds[2].1, Command::SendMessage { session_id: sid, text: "코드 리뷰해줘".into() });
    }

    #[test]
    fn create_session_and_send_rejects_empty_text_without_creating_session() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        let err = app
            .dispatch(AppIntent::CreateSessionAndSend {
                agent: AgentKind::Claude,
                profile_id: None,
                model: None,
                workspace: "/work".into(),
                mode: SessionMode::GeneralChat,
                text: "   \n\t  ".into(),
            })
            .expect_err("blank message must be rejected");
        assert_eq!(err, FacadeError::EmptyMessage);
        assert!(app.transport.as_ref().unwrap().commands.borrow().is_empty());
    }

    #[test]
    fn create_session_and_send_clears_pending_state_on_error_or_disconnect() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        let DispatchAck::CommandSent(first_create) = app
            .dispatch(AppIntent::CreateSessionAndSend {
                agent: AgentKind::Claude,
                profile_id: None,
                model: None,
                workspace: "/work".into(),
                mode: SessionMode::GeneralChat,
                text: "첫 메시지".into(),
            })
            .unwrap()
        else {
            panic!("expected CommandSent");
        };

        // Host rejects the first CreateSession; pending message must be cleared.
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: first_create,
            outcome: Outcome::Err { code: ErrorCode::InvalidState, message: "failed".into() },
        }));

        // A later plain CreateSession must NOT auto-send the stale first message.
        let DispatchAck::CommandSent(second_create) = app
            .dispatch(AppIntent::CreateSession { agent: AgentKind::Claude, model: None, workspace: "/work".into() })
            .unwrap()
        else {
            panic!("expected CommandSent");
        };
        let sid = Uuid::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::CommandResult {
            cmd_id: second_create,
            outcome: Outcome::Ok { session_id: Some(sid), task_id: None },
        }));

        let cmds = app.transport.as_ref().unwrap().commands.borrow();
        assert_eq!(cmds.len(), 2, "stale pending send must not fire after CreateSession error");
        assert!(matches!(cmds[1].1, Command::CreateSession { .. }));
    }

    #[test]
    fn create_session_and_send_prevents_duplicate_session_while_create_in_flight() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        assert!(matches!(
            app.dispatch(AppIntent::CreateSessionAndSend {
                agent: AgentKind::Claude,
                profile_id: None,
                model: None,
                workspace: "/work".into(),
                mode: SessionMode::GeneralChat,
                text: "첫 번째".into(),
            }),
            Ok(DispatchAck::CommandSent(_))
        ));

        // Second rapid submit while CreateSession is still in-flight must not create a second session.
        let second = app.dispatch(AppIntent::CreateSessionAndSend {
            agent: AgentKind::Claude,
            profile_id: None,
            model: None,
            workspace: "/work".into(),
            mode: SessionMode::GeneralChat,
            text: "두 번째".into(),
        });
        assert_eq!(second, Err(FacadeError::SessionCreationPending));
        assert_eq!(app.transport.as_ref().unwrap().commands.borrow().len(), 1);
    }

    #[test]
    fn hidden_child_workflow_sessions_are_excluded_from_sidebar_and_fallback_selection() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        let (parent_id, child_only_id, child_after_parent_id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        // Hidden child session arriving first must never become the fallback active session or appear in lists.
        app.on_event(&host_ev(
            1,
            child_only_id,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/w".into(),
                parent_session_id: Some(parent_id),
                hidden_from_sidebar: true,
                office_room_id: Some("room-blog".into()),
            },
        ));
        assert!(app.selected_session().is_none());
        assert!(app.overview().sessions.is_empty());
        assert!(app.snapshot().sessions.is_empty());
        assert!(app.filtered_sessions().is_empty());

        // Visible parent session becomes selected and appears in sidebar lists.
        app.on_event(&host_ev(
            2,
            parent_id,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("opus".into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: Some("room-blog".into()),
            },
        ));
        // Second hidden child session must also stay out of sidebar lists while keeping parent selected.
        app.on_event(&host_ev(
            3,
            child_after_parent_id,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some("sonnet".into()),
                workspace: "/w".into(),
                parent_session_id: Some(parent_id),
                hidden_from_sidebar: true,
                office_room_id: Some("room-blog".into()),
            },
        ));

        assert_eq!(app.selected_session(), Some(parent_id));
        assert_eq!(app.overview().sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![parent_id]);
        assert_eq!(app.snapshot().sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![parent_id]);
        assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![parent_id]);

        // Closing the parent session must NOT fall back to selecting a hidden child session.
        app.on_event(&host_ev(4, parent_id, None, EventBody::SessionClosed));
        assert!(app.selected_session().is_none());
        assert!(app.snapshot().sessions.is_empty());
    }

    #[test]
    fn unified_workflow_card_projects_live_steps_artifacts_and_collapse_toggle() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        let (parent_id, other_id, wf_id, child_sid, child_tid) =
            (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        app.on_event(&host_ev(
            1,
            parent_id,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: Some(AUTO_MODEL_ID.into()),
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: Some("room-blog".into()),
            },
        ));
        app.on_event(&host_ev(
            2,
            other_id,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/other".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        assert_eq!(app.dispatch(AppIntent::SelectSession(parent_id)), Ok(DispatchAck::LocalStateChanged));

        // WorkflowPlanProposed carries batch_approval_notice & representative_skill.
        app.on_event(&host_ev(
            3,
            parent_id,
            None,
            EventBody::WorkflowPlanProposed {
                plan_id: "plan-blog".into(),
                title: "블로그 초안 및 교정".into(),
                steps: vec![],
                requires_confirmation: true,
                batch_approval_notice: Some("승인 시 하위 단계가 일괄 실행되며 외부 게시는 별도 승인됩니다.".into()),
                representative_skill: Some("naver-blog".into()),
            },
        ));
        assert!(app.snapshot().active_session.unwrap().items.iter().any(|item| matches!(
            item,
            Item::WorkflowPlan {
                plan_id,
                batch_approval_notice: Some(notice),
                representative_skill: Some(skill),
                ..
            } if plan_id == "plan-blog" && notice.contains("일괄 실행") && skill == "naver-blog"
        )));

        let spec = WorkflowSpec {
            name: "블로그 제작".into(),
            workspace: "/w".into(),
            steps: vec![
                StepSpec {
                    id: "research".into(),
                    prompt: "조사".into(),
                    depends_on: vec![],
                    isolate: false,
                    timeout_secs: None,
                    role_id: Some("researcher".into()),
                    profile_id: None,
                    model: None,
                    agent: None,
                },
                StepSpec {
                    id: "draft".into(),
                    prompt: "집필".into(),
                    depends_on: vec!["research".into()],
                    isolate: false,
                    timeout_secs: None,
                    role_id: Some("writer".into()),
                    profile_id: None,
                    model: None,
                    agent: None,
                },
            ],
            max_parallel: 2,
            budget_usd: None,
            model: None,
            agent: AgentKind::Claude,
            parent_session_id: Some(parent_id),
            batch_approved: true,
            office_room_id: Some("room-blog".into()),
            office_task_id: Some("task-blog-1".into()),
        };

        app.on_event(&host_ev(
            4,
            wf_id,
            None,
            EventBody::WorkflowStarted {
                spec,
                parent_session_id: Some(parent_id),
                batch_approved: true,
                office_room_id: Some("room-blog".into()),
                office_task_id: Some("task-blog-1".into()),
            },
        ));
        app.on_event(&host_ev(
            5,
            wf_id,
            None,
            EventBody::WorkflowStepChanged {
                step_id: "research".into(),
                state: StepState::Done,
                role_id: Some("researcher".into()),
                step_title: Some("키워드 및 출처 조사".into()),
                summary: Some("참고 자료 5건 정리 완료".into()),
                artifact_ids: vec!["research.md".into()],
            },
        ));
        app.on_event(&host_ev(
            6,
            wf_id,
            None,
            EventBody::WorkflowStepChanged {
                step_id: "draft".into(),
                state: StepState::Running { session_id: child_sid, task_id: child_tid, workspace: "/w".into() },
                role_id: Some("writer".into()),
                step_title: Some("초안 작성".into()),
                summary: Some("서론 및 본문 작성 중".into()),
                artifact_ids: vec![],
            },
        ));

        let active = app.snapshot().active_session.unwrap();
        assert_eq!(active.unified_workflows.len(), 1);
        let card = &active.unified_workflows[0];
        assert_eq!(card.workflow_id, wf_id);
        assert_eq!(card.name, "블로그 제작");
        assert!(card.batch_approved);
        assert_eq!(card.office_room_id.as_deref(), Some("room-blog"));
        assert!(!card.collapsed, "running workflow cards start expanded by default");
        assert!(!card.finished);
        assert!(!card.awaiting_review);
        assert_eq!(card.completed_steps, 1);
        assert_eq!(card.total_steps, 2);
        assert_eq!(card.steps.len(), 2);
        assert_eq!(card.steps[0].title, "키워드 및 출처 조사");
        assert_eq!(card.steps[0].role_id.as_deref(), Some("researcher"));
        assert!(card.steps[0].is_done);
        assert_eq!(card.steps[0].summary.as_deref(), Some("참고 자료 5건 정리 완료"));
        assert_eq!(card.steps[0].artifact_ids, vec!["research.md".to_string()]);
        assert!(card.steps[1].is_running);
        assert_eq!(card.steps[1].state_label, "진행 중");

        // Toggle collapse state via AppIntent.
        assert_eq!(app.dispatch(AppIntent::ToggleWorkflowCardCollapsed(wf_id)), Ok(DispatchAck::LocalStateChanged));
        assert!(app.snapshot().active_session.unwrap().unified_workflows[0].collapsed);
        assert_eq!(app.dispatch(AppIntent::ToggleWorkflowCardCollapsed(wf_id)), Ok(DispatchAck::LocalStateChanged));
        assert!(!app.snapshot().active_session.unwrap().unified_workflows[0].collapsed);

        // Workflow completion updates finished, awaiting_review, and summary.
        app.on_event(&host_ev(
            7,
            wf_id,
            None,
            EventBody::WorkflowStepChanged {
                step_id: "draft".into(),
                state: StepState::Done,
                role_id: Some("writer".into()),
                step_title: Some("초안 작성".into()),
                summary: Some("초안 완성".into()),
                artifact_ids: vec!["draft.md".into()],
            },
        ));
        app.on_event(&host_ev(
            8,
            wf_id,
            None,
            EventBody::WorkflowFinished {
                ok: true,
                reason: None,
                summary: Some("초안 및 참고 자료 검토 대기".into()),
                awaiting_review: true,
            },
        ));
        let done_card = &app.snapshot().active_session.unwrap().unified_workflows[0];
        assert!(done_card.finished);
        assert!(done_card.awaiting_review);
        assert_eq!(done_card.completed_steps, 2);
        assert_eq!(done_card.summary.as_deref(), Some("초안 및 참고 자료 검토 대기"));
        assert_eq!(done_card.steps[1].artifact_ids, vec!["draft.md".to_string()]);

        // Unrelated session must not receive another session's unified workflow card.
        assert_eq!(app.dispatch(AppIntent::SelectSession(other_id)), Ok(DispatchAck::LocalStateChanged));
        assert!(app.snapshot().active_session.unwrap().unified_workflows.is_empty());
    }

    #[test]
    fn office_state_query_realtime_updates_and_navigation_project_into_snapshot() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);

        // Selecting AppSection::Office while connected refreshes Skills (if unloaded) and OfficeState.
        assert!(matches!(app.dispatch(AppIntent::SelectSection(AppSection::Office)), Ok(DispatchAck::QuerySent(_))));
        {
            let queries = app.transport.as_ref().unwrap().queries.borrow();
            assert!(queries.iter().any(|(_, q)| *q == Query::Skills));
            assert!(queries.iter().any(|(_, q)| *q == Query::OfficeState));
        }

        let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
        let initial_office = OfficeSnapshotWire {
            rooms: vec![OfficeRoomWire {
                id: "room-blog".into(),
                name: "블로그 실".into(),
                description: "블로그 초안 및 발행 준비".into(),
                avatar_key: "pen".into(),
                skill_ids: vec!["naver-blog".into()],
                is_default: true,
                status: OfficeRoomStatus::AwaitingReview,
                status_bubble: "검토 대기 1건".into(),
                pending_review_count: 1,
                active_task_count: 1,
            }],
            tasks: vec![OfficeTaskWire {
                id: "task-1".into(),
                room_id: "room-blog".into(),
                title: "성수동 카페 후기 초안".into(),
                status: OfficeTaskStatus::AwaitingReview,
                workflow_id: None,
                session_id: None,
                artifact_ids: vec!["draft.md".into()],
                summary: "초안 작성 완료".into(),
                subtasks: vec![],
                created_at: now,
                updated_at: now,
            }],
            feed: vec![],
            schedules: vec![],
            total_pending_review: 1,
        };
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::OfficeState { snapshot: initial_office.clone() },
        }));

        let snap = app.snapshot();
        assert_eq!(snap.section, AppSection::Office);
        assert_eq!(snap.office, initial_office);
        assert_eq!(snap.office_pending_review_count, 1);
        assert_eq!(app.overview().office_pending_review_count, 1);

        // Tab, room, and task filter intents update local ViewModel state.
        assert_eq!(app.dispatch(AppIntent::SelectOfficeTab(OfficeTab::WorkStatus)), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(
            app.dispatch(AppIntent::SelectOfficeRoom(Some("room-blog".into()))),
            Ok(DispatchAck::LocalStateChanged)
        );
        assert_eq!(
            app.dispatch(AppIntent::SetOfficeTaskFilter(OfficeTaskFilter::AwaitingReview)),
            Ok(DispatchAck::LocalStateChanged)
        );
        let snap = app.snapshot();
        assert_eq!(snap.office_tab, OfficeTab::WorkStatus);
        assert_eq!(snap.selected_office_room_id.as_deref(), Some("room-blog"));
        assert_eq!(snap.office_task_filter, OfficeTaskFilter::AwaitingReview);

        // Real-time OfficeStateUpdated updates snapshot.office and pending review count immediately.
        let mut updated_office = initial_office;
        updated_office.total_pending_review = 3;
        updated_office.rooms.clear();
        app.on_event(&host_ev(1, Uuid::nil(), None, EventBody::OfficeStateUpdated { snapshot: updated_office }));
        let snap = app.snapshot();
        assert_eq!(snap.office_pending_review_count, 3);
        assert!(snap.selected_office_room_id.is_none(), "removed room selection clears automatically");
    }

    #[test]
    fn owner_can_mutate_office_and_guest_is_blocked_from_office_mutations() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 0,
            is_owner: true,
            office_access: OfficeAccessLevel::Manage,
            local_cli_control: false,
        }));
        assert!(app.snapshot().is_owner);
        assert!(app.overview().is_owner);

        // Owner can dispatch all Office mutation intents.
        let owner_intents = vec![
            AppIntent::SaveOfficeRoom {
                room_id: None,
                name: "리서치 실".into(),
                description: "시장 조사".into(),
                avatar_key: "search".into(),
                skill_ids: vec!["browser-operator".into()],
            },
            AppIntent::DeleteOfficeRoom { room_id: "room-custom".into() },
            AppIntent::CreateOfficeTask {
                room_id: "room-blog".into(),
                title: "주간 리포트".into(),
                summary: "요약".into(),
            },
            AppIntent::UpdateOfficeTaskStatus { task_id: "task-1".into(), status: OfficeTaskStatus::Done },
            AppIntent::AddOfficeSubtask {
                task_id: "task-1".into(),
                title: "사진 검수".into(),
                assignee: "owner".into(),
            },
            AppIntent::ToggleOfficeSubtask { task_id: "task-1".into(), subtask_id: "sub-1".into(), done: true },
            AppIntent::DeleteOfficeSubtask { task_id: "task-1".into(), subtask_id: "sub-1".into() },
            AppIntent::SaveOfficeSchedule {
                schedule_id: None,
                room_id: "room-blog".into(),
                name: "아침 브리핑".into(),
                prompt: "오늘 이슈 요약".into(),
                representative_skill: Some("naver-blog".into()),
                cron_expr: "0 9 * * *".into(),
                enabled: true,
                avatar_key: None,
                subtasks: vec![],
                favorite: None,
            },
            AppIntent::DeleteOfficeSchedule { schedule_id: "sched-1".into() },
            AppIntent::RunOfficeScheduleNow { schedule_id: "sched-1".into() },
        ];
        for intent in owner_intents.clone() {
            assert!(
                matches!(app.dispatch(intent), Ok(DispatchAck::CommandSent(_))),
                "owner must be allowed to dispatch office mutations"
            );
        }
        let owner_cmd_count = app.transport.as_ref().unwrap().commands.borrow().len();
        assert_eq!(owner_cmd_count, owner_intents.len());

        // Guest (`Welcome { is_owner: false, office_access: Off }`) is blocked from every Office mutation intent.
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 1,
            is_owner: false,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }));
        assert!(!app.snapshot().is_owner);
        assert!(!app.overview().is_owner);

        for intent in owner_intents {
            assert_eq!(
                app.dispatch(intent),
                Err(FacadeError::OwnerOnlyForbidden),
                "guest must be rejected before sending office mutations"
            );
        }
        assert_eq!(
            app.transport.as_ref().unwrap().commands.borrow().len(),
            owner_cmd_count,
            "guest rejections must not emit any host commands"
        );

        // Guest skips Owner-only `Query::OfficeState` without network noise while local tab switches still work.
        let queries_before = app.transport.as_ref().unwrap().queries.borrow().len();
        assert_eq!(app.dispatch(AppIntent::RefreshOffice), Ok(DispatchAck::NoOp));
        assert_eq!(app.dispatch(AppIntent::SelectSection(AppSection::Office)), Ok(DispatchAck::NoOp));
        assert_eq!(
            app.transport.as_ref().unwrap().queries.borrow().len(),
            queries_before,
            "guest RefreshOffice / SelectSection(Office) must not send Query::OfficeState"
        );
        assert_eq!(app.dispatch(AppIntent::SelectOfficeTab(OfficeTab::Schedules)), Ok(DispatchAck::LocalStateChanged));
    }

    #[test]
    fn per_device_office_access_levels_live_events_and_owner_set_device_query() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        // Default office_access before Welcome is Off.
        assert_eq!(app.office_access(), OfficeAccessLevel::Off);
        assert_eq!(app.snapshot().office_access, OfficeAccessLevel::Off);
        assert_eq!(app.overview().office_access, OfficeAccessLevel::Off);

        app.on_event(&ClientEvent::Connected);

        // Paired device with ReadOnly access: Welcome triggers RefreshOffice, reads allowed, mutations forbidden.
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 5,
            is_owner: false,
            office_access: OfficeAccessLevel::ReadOnly,
            local_cli_control: false,
        }));
        assert!(!app.is_owner());
        assert_eq!(app.office_access(), OfficeAccessLevel::ReadOnly);
        assert!(app.can_read_office());
        assert!(!app.can_manage_office());
        assert_eq!(app.snapshot().office_access, OfficeAccessLevel::ReadOnly);
        assert!(
            app.transport.as_ref().unwrap().queries.borrow().iter().any(|(_, q)| *q == Query::OfficeState),
            "ReadOnly Welcome should trigger OfficeState refresh"
        );

        // ReadOnly allows RefreshOffice and SelectSection(Office) but blocks Office mutations.
        assert!(matches!(app.dispatch(AppIntent::RefreshOffice), Ok(DispatchAck::QuerySent(_))));
        assert!(matches!(app.dispatch(AppIntent::SelectSection(AppSection::Office)), Ok(DispatchAck::QuerySent(_))));
        assert_eq!(
            app.dispatch(AppIntent::SaveOfficeRoom {
                room_id: None,
                name: "차단".into(),
                description: "읽기 전용".into(),
                avatar_key: "desk".into(),
                skill_ids: vec![],
            }),
            Err(FacadeError::OwnerOnlyForbidden)
        );
        assert_eq!(
            app.dispatch(AppIntent::SaveOfficeSchedule {
                schedule_id: None,
                room_id: "blog-room".into(),
                name: "읽기 전용 차단".into(),
                prompt: "read-only".into(),
                representative_skill: Some("naver-blog".into()),
                cron_expr: "0 9 * * 1".into(),
                enabled: true,
                avatar_key: None,
                subtasks: vec![],
                favorite: None,
            }),
            Err(FacadeError::OwnerOnlyForbidden)
        );
        assert_eq!(
            app.dispatch(AppIntent::DeleteOfficeSchedule { schedule_id: "sched-1".into() }),
            Err(FacadeError::OwnerOnlyForbidden)
        );
        assert_eq!(
            app.dispatch(AppIntent::RunOfficeScheduleNow { schedule_id: "sched-1".into() }),
            Err(FacadeError::OwnerOnlyForbidden)
        );
        // SetDeviceOfficeAccess is strictly Owner-only even if office_access is ReadOnly or Manage.
        assert_eq!(
            app.dispatch(AppIntent::SetDeviceOfficeAccess { id: "dev-2".into(), access: OfficeAccessLevel::Manage }),
            Err(FacadeError::OwnerOnlyForbidden)
        );

        // Populate office state and select a room, then revoke access live via seq == 0 event.
        let office_snap = OfficeSnapshotWire {
            rooms: vec![OfficeRoomWire {
                id: "room-blog".into(),
                name: "블로그 실".into(),
                description: "초안".into(),
                avatar_key: "pen".into(),
                skill_ids: vec![],
                is_default: true,
                status: OfficeRoomStatus::Idle,
                status_bubble: String::new(),
                pending_review_count: 0,
                active_task_count: 0,
            }],
            tasks: vec![],
            feed: vec![],
            schedules: vec![],
            total_pending_review: 2,
        };
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::OfficeState { snapshot: office_snap.clone() },
        }));
        assert_eq!(
            app.dispatch(AppIntent::SelectOfficeRoom(Some("room-blog".into()))),
            Ok(DispatchAck::LocalStateChanged)
        );
        assert_eq!(app.selected_office_room_id(), Some("room-blog"));
        assert_eq!(app.office().rooms.len(), 1);

        // Live revoke -> Off wipes cached office snapshot and clears selected room without sending queries.
        let queries_before_revoke = app.transport.as_ref().unwrap().queries.borrow().len();
        app.on_event(&host_ev(
            0,
            Uuid::nil(),
            None,
            EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::Off },
        ));
        assert_eq!(app.office_access(), OfficeAccessLevel::Off);
        assert!(!app.can_read_office());
        assert!(!app.can_manage_office());
        assert_eq!(app.office(), &OfficeSnapshotWire::default());
        assert!(app.selected_office_room_id().is_none());
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), queries_before_revoke);
        assert_eq!(app.dispatch(AppIntent::RefreshOffice), Ok(DispatchAck::NoOp));

        // In-flight OfficeState query result & OfficeStateUpdated event arriving AFTER revocation MUST be ignored (F-04).
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::OfficeState { snapshot: office_snap.clone() },
        }));
        assert_eq!(
            app.office(),
            &OfficeSnapshotWire::default(),
            "in-flight QueryResult::OfficeState after revocation must not repopulate office"
        );
        app.on_event(&host_ev(0, Uuid::nil(), None, EventBody::OfficeStateUpdated { snapshot: office_snap }));
        assert_eq!(
            app.office(),
            &OfficeSnapshotWire::default(),
            "in-flight EventBody::OfficeStateUpdated after revocation must not repopulate office"
        );
        assert!(
            !app.state.audit.iter().any(|ev| matches!(ev.body, EventBody::OfficeStateUpdated { .. })),
            "OfficeStateUpdated must never be stored in client audit log"
        );

        // Live upgrade -> ReadOnly triggers RefreshOffice automatically.
        app.on_event(&host_ev(
            0,
            Uuid::nil(),
            None,
            EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::ReadOnly },
        ));
        assert_eq!(app.office_access(), OfficeAccessLevel::ReadOnly);
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), queries_before_revoke + 1);
        assert_eq!(
            app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
            Some(Query::OfficeState)
        );

        // Live upgrade -> Manage triggers RefreshOffice AND allows Office room/task/subtask/schedule mutations (`ORCH-15@2`),
        // while keeping SetDeviceOfficeAccess strictly Owner-only.
        let queries_before_manage = app.transport.as_ref().unwrap().queries.borrow().len();
        app.on_event(&host_ev(
            0,
            Uuid::nil(),
            None,
            EventBody::DeviceOfficeAccessChanged { device_id: "dev-1".into(), access: OfficeAccessLevel::Manage },
        ));
        assert_eq!(app.office_access(), OfficeAccessLevel::Manage);
        assert!(app.can_read_office());
        assert!(app.can_manage_office());
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), queries_before_manage + 1);
        assert!(matches!(
            app.dispatch(AppIntent::SaveOfficeRoom {
                room_id: None,
                name: "모바일 생성 실".into(),
                description: "관리 권한".into(),
                avatar_key: "desk".into(),
                skill_ids: vec![],
            }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::CreateOfficeTask {
                room_id: "blog-room".into(),
                title: "모바일 태스크".into(),
                summary: "관리 허용".into(),
            }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::AddOfficeSubtask {
                task_id: "task-1".into(),
                title: "모바일 체크".into(),
                assignee: "device".into(),
            }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::SaveOfficeSchedule {
                schedule_id: None,
                room_id: "blog-room".into(),
                name: "모바일 정기 업무".into(),
                prompt: "manage-allowed".into(),
                representative_skill: Some("naver-blog".into()),
                cron_expr: "0 9 * * 1".into(),
                enabled: true,
                avatar_key: None,
                subtasks: vec![],
                favorite: None,
            }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::DeleteOfficeSchedule { schedule_id: "sched-1".into() }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::RunOfficeScheduleNow { schedule_id: "sched-1".into() }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert_eq!(
            app.dispatch(AppIntent::SetDeviceOfficeAccess { id: "dev-2".into(), access: OfficeAccessLevel::Off }),
            Err(FacadeError::OwnerOnlyForbidden)
        );

        // Owner Welcome enables SetDeviceOfficeAccess with trimmed non-empty device id validation.
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 6,
            is_owner: true,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }));
        assert!(app.is_owner());
        assert_eq!(app.office_access(), OfficeAccessLevel::Manage);
        assert!(matches!(
            app.dispatch(AppIntent::SetDeviceOfficeAccess { id: "   ".into(), access: OfficeAccessLevel::ReadOnly }),
            Err(FacadeError::InvalidInput(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::SetDeviceOfficeAccess {
                id: "  dev-iphone  ".into(),
                access: OfficeAccessLevel::ReadOnly,
            }),
            Ok(DispatchAck::QuerySent(_))
        ));
        assert_eq!(
            app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
            Some(Query::SetDeviceOfficeAccess { id: "dev-iphone".into(), access: OfficeAccessLevel::ReadOnly })
        );
    }

    #[test]
    fn auto_session_title_from_prompt_formats_and_projects_with_manual_override_and_search() {
        // Empty, whitespace-only, and markdown-only prompts return None.
        assert_eq!(auto_session_title_from_prompt(""), None);
        assert_eq!(auto_session_title_from_prompt("   \n\t  "), None);
        assert_eq!(auto_session_title_from_prompt("### --- >>> ***   "), None);

        // Korean and English prompts with multiline whitespace and repeated markdown prefixes.
        assert_eq!(
            auto_session_title_from_prompt("  ##  성수동   카페\n\t후기  작성해줘 "),
            Some("성수동 카페 후기 작성해줘".into())
        );
        assert_eq!(
            auto_session_title_from_prompt("> - * Refactor client facade\n  for mobile office"),
            Some("Refactor client facade for mobi…".into())
        );
        assert_eq!(auto_session_title_from_prompt("Fix login bug"), Some("Fix login bug".into()));

        // Boundary: 32 chars stays intact; 33+ chars truncates cleanly at 31 chars + trim_end + '…'.
        let exact_32 = "가".repeat(32);
        assert_eq!(auto_session_title_from_prompt(&exact_32), Some(exact_32));

        let long_korean = "가".repeat(33);
        let expected_32 = format!("{}…", "가".repeat(31));
        assert_eq!(auto_session_title_from_prompt(&long_korean), Some(expected_32));

        // Control characters must be stripped cleanly (`F-06`).
        assert_eq!(auto_session_title_from_prompt("\0\x1b"), None);
        assert_eq!(
            auto_session_title_from_prompt("\0\x1b ## \x07성수동\0 카페\t\n후기\x1b "),
            Some("성수동 카페 후기".into())
        );

        // Huge prompt must terminate early in O(1) memory and truncate to 31 chars + '…' (`F-06`).
        let huge = format!("## {}", "x".repeat(500_000));
        assert_eq!(auto_session_title_from_prompt(&huge), Some(format!("{}…", "x".repeat(31))));

        // Space at the 31st character must be trimmed before appending '…'.
        let space_at_31 = format!("{} extra", "a".repeat(30));
        assert_eq!(auto_session_title_from_prompt(&space_at_31), Some(format!("{}…", "a".repeat(30))));

        // Integration with AppFacade: auto-title from first user prompt, manual override, clear fallback, and search.
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        let (s1, s2, t1, t2) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        app.on_event(&host_ev(
            1,
            s1,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/w1".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        app.on_event(&host_ev(
            2,
            s2,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/w2".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));

        // Before any user prompt, title is None.
        assert_eq!(app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title, None);

        // First prompt sets auto-title; second prompt does not overwrite it.
        app.on_event(&host_ev(3, s1, Some(t1), EventBody::TaskCreated { text: "### 제주도 여행\n일정 정리".into() }));
        app.on_event(&host_ev(4, s1, Some(t2), EventBody::TaskCreated { text: "두 번째 질문".into() }));
        assert_eq!(app.session_title(s1), None, "explicit manual alias remains None");
        assert_eq!(
            app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title.as_deref(),
            Some("제주도 여행 일정 정리")
        );

        // Search filter matches auto-generated title.
        app.dispatch(AppIntent::SetSessionFilter { query: "제주도".into(), mode_filter: None, busy_only: false })
            .unwrap();
        assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s1]);

        // Manual RenameSession takes priority over auto-title.
        app.dispatch(AppIntent::RenameSession { session_id: s1, title: Some("여름 휴가 플랜".into()) }).unwrap();
        assert_eq!(app.session_title(s1), Some("여름 휴가 플랜"));
        assert_eq!(
            app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title.as_deref(),
            Some("여름 휴가 플랜")
        );
        app.dispatch(AppIntent::SetSessionFilter { query: "휴가".into(), mode_filter: None, busy_only: false })
            .unwrap();
        assert_eq!(app.filtered_sessions().iter().map(|s| s.id).collect::<Vec<_>>(), vec![s1]);

        // Clearing manual RenameSession restores session_title() to None and falls back to auto-title in summary.
        app.dispatch(AppIntent::RenameSession { session_id: s1, title: None }).unwrap();
        assert_eq!(app.session_title(s1), None);
        assert_eq!(
            app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().title.as_deref(),
            Some("제주도 여행 일정 정리")
        );
    }

    #[test]
    fn legacy_workflow_step_sessions_are_hidden_from_sidebar() {
        let mut app: AppFacade<MockTransport> = AppFacade::new(None);
        let parent = Uuid::now_v7();
        let legacy_step = Uuid::now_v7();

        app.on_event(&host_ev(
            1,
            parent,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: PathBuf::from("/work"),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        app.on_event(&host_ev(
            2,
            parent,
            Some(Uuid::now_v7()),
            EventBody::TaskCreated { text: "블로그 글 쓰고싶어".into() },
        ));
        // Simulate a legacy persisted workflow child session whose hidden_from_sidebar was false.
        app.on_event(&host_ev(
            3,
            legacy_step,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: PathBuf::from("/work"),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        ));
        app.on_event(&host_ev(
            4,
            legacy_step,
            Some(Uuid::now_v7()),
            EventBody::TaskCreated { text: "[Workflow \"naver-blog-rewrite\", step \"s1\"]\n자료 수집".into() },
        ));

        let visible_ids: Vec<SessionId> = app.filtered_sessions().iter().map(|s| s.id).collect();
        assert_eq!(visible_ids, vec![parent], "legacy [Workflow \"...\"] step sessions must be hidden from sidebar");
        let overview_ids: Vec<SessionId> = app.overview().sessions.iter().map(|s| s.id).collect();
        assert_eq!(overview_ids, vec![parent]);
    }

    #[test]
    fn resolve_workflow_review_and_followup_send_dismiss_card_and_complete_office_task() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 1,
            is_owner: true,
            office_access: OfficeAccessLevel::Manage,
            local_cli_control: false,
        }));

        let (parent_id, wf1_id, wf2_id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        app.on_event(&host_ev(
            1,
            parent_id,
            None,
            EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: "/w".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: Some("room-blog".into()),
            },
        ));
        assert_eq!(app.dispatch(AppIntent::SelectSession(parent_id)), Ok(DispatchAck::LocalStateChanged));

        let make_spec = |name: &str, task_id: Option<&str>| WorkflowSpec {
            name: name.into(),
            workspace: "/w".into(),
            steps: vec![StepSpec {
                id: "draft".into(),
                prompt: "초안".into(),
                depends_on: vec![],
                isolate: false,
                timeout_secs: None,
                role_id: Some("writer".into()),
                profile_id: None,
                model: None,
                agent: None,
            }],
            max_parallel: 1,
            budget_usd: None,
            model: None,
            agent: AgentKind::Claude,
            parent_session_id: Some(parent_id),
            batch_approved: true,
            office_room_id: Some("room-blog".into()),
            office_task_id: task_id.map(str::to_string),
        };

        // 1. Explicit ResolveWorkflowReview (`확인` / `질문하기`) marks workflow completed,
        //    removes it from unified_workflows, and updates linked office_task_id -> Done.
        app.on_event(&host_ev(
            2,
            wf1_id,
            None,
            EventBody::WorkflowStarted {
                spec: make_spec("블로그 초안 1", Some("office-task-1")),
                parent_session_id: Some(parent_id),
                batch_approved: true,
                office_room_id: Some("room-blog".into()),
                office_task_id: Some("office-task-1".into()),
            },
        ));
        app.on_event(&host_ev(
            3,
            wf1_id,
            None,
            EventBody::WorkflowFinished {
                ok: true,
                reason: None,
                summary: Some("검토 대기".into()),
                awaiting_review: true,
            },
        ));
        assert_eq!(app.snapshot().active_session.unwrap().unified_workflows.len(), 1);

        assert!(matches!(
            app.dispatch(AppIntent::ResolveWorkflowReview { workflow_id: wf1_id }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(
            app.snapshot().active_session.unwrap().unified_workflows.is_empty(),
            "resolved workflow review card must disappear from chat tail"
        );
        assert!(
            !app.snapshot().workflows.iter().find(|w| w.id == wf1_id).unwrap().awaiting_review,
            "awaiting_review must transition to false (completed)"
        );
        assert_eq!(
            app.transport.as_ref().unwrap().commands.borrow().last().map(|(_, c)| c.clone()),
            Some(Command::UpdateOfficeTaskStatus { task_id: "office-task-1".into(), status: OfficeTaskStatus::Done })
        );

        // 2. Sending a follow-up message (추가 질문) while another workflow is awaiting_review
        //    (linked via OfficeTaskWire.workflow_id) automatically resolves it to Done and dismisses it.
        let now = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::OfficeState {
                snapshot: OfficeSnapshotWire {
                    rooms: vec![],
                    tasks: vec![OfficeTaskWire {
                        id: "office-task-2".into(),
                        room_id: "room-blog".into(),
                        title: "블로그 초안 2".into(),
                        status: OfficeTaskStatus::AwaitingReview,
                        workflow_id: Some(wf2_id),
                        session_id: Some(parent_id),
                        artifact_ids: vec![],
                        summary: "초안 완료".into(),
                        subtasks: vec![],
                        created_at: now,
                        updated_at: now,
                    }],
                    feed: vec![],
                    schedules: vec![],
                    total_pending_review: 1,
                },
            },
        }));
        app.on_event(&host_ev(
            4,
            wf2_id,
            None,
            EventBody::WorkflowStarted {
                spec: make_spec("블로그 초안 2", None),
                parent_session_id: Some(parent_id),
                batch_approved: true,
                office_room_id: Some("room-blog".into()),
                office_task_id: None,
            },
        ));
        app.on_event(&host_ev(
            5,
            wf2_id,
            None,
            EventBody::WorkflowFinished {
                ok: true,
                reason: None,
                summary: Some("검토 대기 2".into()),
                awaiting_review: true,
            },
        ));
        assert_eq!(app.snapshot().active_session.unwrap().unified_workflows.len(), 1);

        assert!(matches!(
            app.dispatch(AppIntent::SendMessage {
                text: "3번째 문단 톤을 좀 더 부드럽게 고쳐줘".into()
            }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert!(
            app.snapshot().active_session.unwrap().unified_workflows.is_empty(),
            "follow-up message must dismiss finished/awaiting-review card so latest chat stays at bottom"
        );
        assert!(
            !app.snapshot().workflows.iter().find(|w| w.id == wf2_id).unwrap().awaiting_review,
            "follow-up message must transition awaiting_review to completed"
        );
        let cmds = app.transport.as_ref().unwrap().commands.borrow();
        assert!(cmds.iter().any(|(_, c)| {
            *c == Command::UpdateOfficeTaskStatus { task_id: "office-task-2".into(), status: OfficeTaskStatus::Done }
        }));
        assert!(cmds.iter().any(|(_, c)| {
            *c == Command::SendMessage {
                session_id: parent_id, text: "3번째 문단 톤을 좀 더 부드럽게 고쳐줘".into()
            }
        }));
    }

    #[test]
    fn extract_employee_manual_from_items_summarizes_and_redacts_secrets() {
        let items = vec![
            Item::User("매일 아침 AI 뉴스 3건 요약해줘".into()),
            Item::Assistant("1. 뉴스 요약입니다.\n2. 핵심 포인트입니다.".into()),
            Item::User("제목은 굵게 쓰고 API_KEY=secret1234 는 빼줘".into()),
            Item::Assistant("수정된 톤의 최종 요약본입니다.".into()),
        ];

        let (name, manual) = extract_employee_manual_from_items(Some("AI 뉴스 브리퍼"), &items);
        assert_eq!(name, "AI 뉴스 브리퍼");
        assert!(manual.contains("[직원 역할 및 핵심 지침]\n매일 아침 AI 뉴스 3건 요약해줘"));
        assert!(manual.contains("[대화 중 반영된 수정·선호 사항]"));
        assert!(manual.contains("[보안상 제외된 민감 정보]"));
        assert!(!manual.contains("secret1234"));
        assert!(manual.contains("[기대 출력 형식·톤 참고]\n수정된 톤의 최종 요약본입니다."));

        // Falls back to first user prompt when session title is None.
        let (fallback_name, _) = extract_employee_manual_from_items(None, &items);
        assert_eq!(fallback_name, "매일 아침 AI 뉴스 3건 요약해줘");
    }

    #[test]
    fn hire_employee_from_chat_and_set_employee_favorite_roundtrip() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 1,
            is_owner: true,
            office_access: OfficeAccessLevel::Manage,
            local_cli_control: false,
        }));

        // Validation errors.
        assert!(matches!(
            app.dispatch(AppIntent::HireEmployeeFromChat {
                room_id: "   ".into(),
                room_name: "마케팅".into(),
                employee_name: "블로그 작가".into(),
                manual_prompt: "글 작성".into(),
                cron_expr: String::new(),
                run_on_schedule: false,
                favorite: true,
                avatar_key: Some("emp-writer".into()),
                subtasks: vec![],
            }),
            Err(FacadeError::InvalidInput(_))
        ));
        assert_eq!(
            app.dispatch(AppIntent::HireEmployeeFromChat {
                room_id: "marketing-room".into(),
                room_name: "마케팅".into(),
                employee_name: "키유출".into(),
                manual_prompt: "내 키는 sk-ant-api03-123456".into(),
                cron_expr: String::new(),
                run_on_schedule: false,
                favorite: true,
                avatar_key: Some("emp-writer".into()),
                subtasks: vec![],
            }),
            Err(FacadeError::SecretInFavoriteForbidden)
        );

        // Hire on-demand employee with subtasks + avatar + favorite = true (kept distinct from PromptFavorite).
        let subtask = EmployeeSubtaskWire {
            id: "step-1".into(),
            title: "뉴스 수집".into(),
            prompt: "AI 뉴스 3건을 모은다".into(),
            ..Default::default()
        };
        assert!(matches!(
            app.dispatch(AppIntent::HireEmployeeFromChat {
                room_id: "marketing-room".into(),
                room_name: "마케팅".into(),
                employee_name: "뉴스 브리퍼".into(),
                manual_prompt: "AI 뉴스 3건 요약".into(),
                cron_expr: String::new(),
                run_on_schedule: false,
                favorite: true,
                avatar_key: Some("emp-analyst".into()),
                subtasks: vec![subtask.clone()],
            }),
            Ok(DispatchAck::CommandSent(_))
        ));

        let cmds = app.transport.as_ref().unwrap().commands.borrow();
        assert_eq!(
            cmds.last().unwrap().1,
            Command::SaveOfficeSchedule {
                schedule_id: None,
                room_id: "marketing-room".into(),
                name: "뉴스 브리퍼".into(),
                prompt: "AI 뉴스 3건 요약".into(),
                representative_skill: None,
                cron_expr: "0 9 * * *".into(),
                enabled: false,
                avatar_key: Some("emp-analyst".into()),
                subtasks: vec![subtask],
                favorite: Some(true),
            }
        );
        drop(cmds);

        assert!(
            !app.prompt_favorites().iter().any(|f| f.label.contains("뉴스 브리퍼")),
            "employees must stay separate from PromptFavorite templates (`ORCH-18`)"
        );
    }

    #[test]
    fn employee_draft_and_session_alert_badges_respect_replay_and_user_ack() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        app.on_event(&ClientEvent::Connected);
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 10,
            is_owner: true,
            office_access: OfficeAccessLevel::Manage,
            local_cli_control: false,
        }));

        let s1 = Uuid::now_v7();
        let s2 = Uuid::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 5,
            id: Uuid::now_v7(),
            at: 1000,
            session_id: s1,
            task_id: None,
            body: EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: PathBuf::from("/tmp/w1"),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            },
        })));
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 6,
            id: Uuid::now_v7(),
            at: 1001,
            session_id: s2,
            task_id: None,
            body: EventBody::SessionCreated {
                agent: AgentKind::Claude,
                model: None,
                workspace: PathBuf::from("/tmp/w2"),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: Some("marketing-room".into()),
            },
        })));

        // Replayed SessionAlert (seq <= latest_seq=10) MUST NOT emit OS notifications.
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 9,
            id: Uuid::now_v7(),
            at: 1002,
            session_id: s1,
            task_id: None,
            body: EventBody::SessionAlert {
                kind: SessionAlertKind::Completed,
                title: "과거 알림".into(),
                message: "리플레이".into(),
                employee_id: None,
                room_id: None,
            },
        })));
        assert!(app.take_pending_os_notifications().is_empty(), "replay must not trigger OS notifications");
        assert!(app.snapshot().alert_banners.is_empty());

        // Select s1 so s2 is a background session.
        assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));

        // Live NeedsInput alert on s2 (seq=11 > latest_seq=10) sets banner, badge, and OS notification.
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 11,
            id: Uuid::now_v7(),
            at: 1003,
            session_id: s2,
            task_id: None,
            body: EventBody::SessionAlert {
                kind: SessionAlertKind::NeedsInput,
                title: "작가 질문".into(),
                message: "어조를 선택해주세요".into(),
                employee_id: Some("emp-1".into()),
                room_id: Some("marketing-room".into()),
            },
        })));
        assert_eq!(app.take_pending_os_notifications().len(), 1);
        let snap1 = app.snapshot();
        assert_eq!(snap1.alert_banners.len(), 1);
        assert_eq!(
            snap1.sessions.iter().find(|s| s.id == s2).unwrap().notification,
            Some(SessionNotificationBadge::NeedsInput)
        );

        // Sending user reply in s2 clears NeedsInput badge and alert banner.
        assert_eq!(app.dispatch(AppIntent::SelectSession(s2)), Ok(DispatchAck::LocalStateChanged));
        assert!(matches!(
            app.dispatch(AppIntent::SendMessage { text: "친근한 톤".into() }),
            Ok(DispatchAck::CommandSent(_))
        ));
        assert_eq!(app.snapshot().sessions.iter().find(|s| s.id == s2).unwrap().notification, None);
        assert!(app.snapshot().alert_banners.is_empty());

        // Live Completed alert while viewing s1 sets CompletedUnread badge on s2 and clears when s2 is opened.
        assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 12,
            id: Uuid::now_v7(),
            at: 1004,
            session_id: s2,
            task_id: None,
            body: EventBody::SessionAlert {
                kind: SessionAlertKind::Completed,
                title: "작가 완료".into(),
                message: "저장 완료".into(),
                employee_id: Some("emp-1".into()),
                room_id: Some("marketing-room".into()),
            },
        })));
        assert_eq!(app.take_pending_os_notifications().len(), 1);
        assert_eq!(
            app.snapshot().sessions.iter().find(|s| s.id == s2).unwrap().notification,
            Some(SessionNotificationBadge::CompletedUnread)
        );
        assert_eq!(app.dispatch(AppIntent::SelectSession(s2)), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(app.snapshot().sessions.iter().find(|s| s.id == s2).unwrap().notification, None);
        assert!(app.snapshot().alert_banners.is_empty());

        // Live ApprovalRequested + ApprovalResolved on regular chat session `s1` (currently viewing `s2`).
        let aid = ApprovalId::now_v7();
        let tid = TaskId::now_v7();
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 13,
            id: Uuid::now_v7(),
            at: 1005,
            session_id: s1,
            task_id: Some(tid),
            body: EventBody::ApprovalRequested(ApprovalRequest {
                approval_id: aid,
                task_id: tid,
                tool: "bash".into(),
                input: serde_json::json!({ "command": "ls" }),
                risk: Risk::Medium,
                action_hash: "hash-approval".into(),
                expires_at: 9_999_999,
                warning: None,
            }),
        })));
        let os_approval = app.take_pending_os_notifications();
        assert_eq!(os_approval.len(), 1);
        assert!(os_approval[0].title.contains("승인 요청"));
        assert!(os_approval[0].body.contains("bash"));
        assert_eq!(app.snapshot().alert_banners.last().map(|b| b.kind), Some(SessionAlertKind::NeedsApproval));
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 14,
            id: Uuid::now_v7(),
            at: 1006,
            session_id: s1,
            task_id: Some(tid),
            body: EventBody::ApprovalResolved { approval_id: aid, resolution: Resolution::Approved },
        })));
        assert!(app.snapshot().alert_banners.is_empty());

        // Live TaskStateChanged::Completed while viewing s2 emits OS notification and CompletedUnread badge on s1.
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 15,
            id: Uuid::now_v7(),
            at: 1007,
            session_id: s1,
            task_id: Some(tid),
            body: EventBody::TaskStateChanged { state: TaskState::Completed },
        })));
        let os_done = app.take_pending_os_notifications();
        assert_eq!(os_done.len(), 1);
        assert!(os_done[0].title.contains("작업 완료"));
        assert_eq!(
            app.snapshot().sessions.iter().find(|s| s.id == s1).unwrap().notification,
            Some(SessionNotificationBadge::CompletedUnread)
        );

        // Office employee sessions (`office_room_id.is_some()`, like `s2`) use SessionAlert instead of duplicating TaskStateChanged.
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 16,
            id: Uuid::now_v7(),
            at: 1008,
            session_id: s2,
            task_id: Some(TaskId::now_v7()),
            body: EventBody::TaskStateChanged { state: TaskState::Completed },
        })));
        assert!(app.take_pending_os_notifications().is_empty());

        // Disabling notifications suppresses OS notifications while preserving in-app banners.
        let mut prefs = app.user_preferences().clone();
        prefs.notifications_enabled = false;
        assert_eq!(app.dispatch(AppIntent::UpdateUserPreferences(prefs)), Ok(DispatchAck::LocalStateChanged));
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 17,
            id: Uuid::now_v7(),
            at: 1009,
            session_id: s1,
            task_id: Some(tid),
            body: EventBody::TaskStateChanged { state: TaskState::Failed { reason: "timeout".into() } },
        })));
        assert!(app.take_pending_os_notifications().is_empty());
        assert_eq!(app.snapshot().alert_banners.last().map(|b| b.kind), Some(SessionAlertKind::Failed));
        let mut prefs = app.user_preferences().clone();
        prefs.notifications_enabled = true;
        assert_eq!(app.dispatch(AppIntent::UpdateUserPreferences(prefs)), Ok(DispatchAck::LocalStateChanged));
        assert_eq!(app.dispatch(AppIntent::SelectSession(s1)), Ok(DispatchAck::LocalStateChanged));

        // RequestEmployeeDraftFromChat tracks loading -> QueryResult::EmployeeDraft -> ClearEmployeeDraft.
        assert!(matches!(
            app.dispatch(AppIntent::RequestEmployeeDraftFromChat { session_id: s1 }),
            Ok(DispatchAck::QuerySent(_))
        ));
        let qid = app.transport.as_ref().unwrap().queries.borrow().last().unwrap().0;
        assert!(app.snapshot().employee_draft.as_ref().unwrap().loading);
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: qid,
            result: QueryResult::EmployeeDraft {
                suggested_name: "브리퍼".into(),
                summary_prompt: "요약".into(),
                subtasks: vec![EmployeeSubtaskWire {
                    id: "step-1".into(),
                    title: "자료 정리".into(),
                    prompt: "정리".into(),
                    ..Default::default()
                }],
                used_ai: true,
            },
        }));
        let draft = app.snapshot().employee_draft.unwrap();
        assert!(!draft.loading);
        assert_eq!(draft.suggested_name, "브리퍼");
        assert_eq!(app.dispatch(AppIntent::ClearEmployeeDraft), Ok(DispatchAck::LocalStateChanged));
        assert!(app.snapshot().employee_draft.is_none());
    }

    #[test]
    fn local_cli_control_and_local_workspaces_gating_roundtrip() {
        let mut app = AppFacade::new(Some(MockTransport::default()));
        // State.local_cli_control defaults fail-closed to false before Welcome.
        assert!(!app.snapshot().local_cli_control);
        assert!(!app.overview().local_cli_control);

        // Paired guest with local_cli_control=false cannot load workspaces or mutate device permissions.
        app.on_event(&ClientEvent::Connected);
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 1,
            is_owner: false,
            office_access: OfficeAccessLevel::Off,
            local_cli_control: false,
        }));
        assert!(!app.local_cli_control());
        assert_eq!(app.dispatch(AppIntent::LoadLocalWorkspaces), Ok(DispatchAck::NoOp));
        assert_eq!(
            app.dispatch(AppIntent::SetDeviceLocalCliControl { id: "dev-1".into(), enabled: true }),
            Err(FacadeError::OwnerOnlyForbidden)
        );

        // Live event enables local CLI control -> triggers ListLocalWorkspaces query.
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 0,
            id: Uuid::now_v7(),
            at: 2000,
            session_id: Uuid::nil(),
            task_id: None,
            body: EventBody::DeviceLocalCliControlChanged { device_id: "dev-1".into(), enabled: true },
        })));
        assert!(app.local_cli_control());
        assert!(
            app.transport.as_ref().unwrap().queries.borrow().iter().any(|(_, q)| *q == Query::ListLocalWorkspaces),
            "enabling local_cli_control must trigger ListLocalWorkspaces"
        );
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: Uuid::nil(),
            result: QueryResult::LocalWorkspaces {
                recent: vec![LocalWorkspaceEntry {
                    label: "my-app".into(),
                    path: "/Users/owner/Desktop/my-app".into(),
                    kind: "recent".into(),
                }],
                presets: vec![LocalWorkspaceEntry {
                    label: "바탕화면".into(),
                    path: "/Users/owner/Desktop".into(),
                    kind: "preset".into(),
                }],
                home_dir: "/Users/owner".into(),
            },
        }));
        assert_eq!(app.snapshot().local_workspaces.as_ref().unwrap().presets.len(), 1);

        // Live revoke clears local_workspaces cache and turns off local_cli_control.
        app.on_event(&ClientEvent::Host(HostMsg::Event(Event {
            seq: 0,
            id: Uuid::now_v7(),
            at: 2001,
            session_id: Uuid::nil(),
            task_id: None,
            body: EventBody::DeviceLocalCliControlChanged { device_id: "dev-1".into(), enabled: false },
        })));
        assert!(!app.local_cli_control());
        assert!(app.snapshot().local_workspaces.is_none());

        // Owner can dispatch SetDeviceLocalCliControl with trimmed ID validation.
        app.on_event(&ClientEvent::Host(HostMsg::Welcome {
            protocol: 1,
            latest_seq: 2,
            is_owner: true,
            office_access: OfficeAccessLevel::Manage,
            local_cli_control: false,
        }));
        assert!(app.local_cli_control());
        assert!(matches!(
            app.dispatch(AppIntent::SetDeviceLocalCliControl { id: "   ".into(), enabled: true }),
            Err(FacadeError::InvalidInput(_))
        ));
        assert!(matches!(
            app.dispatch(AppIntent::SetDeviceLocalCliControl { id: "  dev-iphone  ".into(), enabled: true }),
            Ok(DispatchAck::QuerySent(_))
        ));
        assert_eq!(
            app.transport.as_ref().unwrap().queries.borrow().last().map(|(_, q)| q.clone()),
            Some(Query::SetDeviceLocalCliControl { id: "dev-iphone".into(), enabled: true })
        );
    }

    #[tokio::test]
    async fn media_upload_requests_grant_caches_target_and_keeps_token_out_of_snapshot() {
        let transport = MockTransport { runtime: Some(tokio::runtime::Handle::current()), ..Default::default() };
        let mut app = AppFacade::new(Some(transport));
        app.on_event(&ClientEvent::Connected);

        let rx = app.start_media_upload(PathBuf::from("/tmp/definitely_missing_test_file_for_grant.mp4"), false);
        let qid = app
            .transport
            .as_ref()
            .unwrap()
            .queries
            .borrow()
            .iter()
            .find_map(|(id, q)| matches!(q, Query::MediaUploadGrant).then_some(*id))
            .expect("must dispatch Query::MediaUploadGrant");

        // Grant arrives -> cached inside AppFacade (never exposed in AppSnapshot).
        app.on_event(&ClientEvent::Host(HostMsg::QueryResult {
            query_id: qid,
            result: QueryResult::MediaUploadGrant {
                upload_url: "http://127.0.0.1:4100/api/uploads/stream".into(),
                bearer_token: "cf_upl_secret_ephemeral".into(),
                expires_in_secs: 900,
            },
        }));

        let snap_debug = format!("{:?}", app.snapshot());
        assert!(!snap_debug.contains("cf_upl_secret_ephemeral"));
        let res = rx.await.unwrap();
        assert!(res.is_err()); // missing local file fails cleanly on tokio runtime without panicking

        // Subsequent upload uses the cached grant without re-querying MediaUploadGrant.
        let prev_count = app.transport.as_ref().unwrap().queries.borrow().len();
        let rx2 = app.start_media_upload(PathBuf::from("/tmp/definitely_missing_test_file_for_grant2.mp4"), false);
        assert_eq!(app.transport.as_ref().unwrap().queries.borrow().len(), prev_count);
        assert!(rx2.await.unwrap().is_err());
    }
}
