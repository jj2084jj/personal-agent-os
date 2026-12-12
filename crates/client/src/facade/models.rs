use crate::{Item, Session, TurnMetrics, WorkflowView};
use pao_protocol::*;
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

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

pub(super) fn first_user_prompt_title(s: &Session) -> Option<String> {
    s.items.iter().find_map(|item| match item {
        Item::User(text) => auto_session_title_from_prompt(text),
        _ => None,
    })
}

/// Returns `true` for internal workflow step sessions that must stay hidden from the
/// user's chat sidebar (`ORCH-12`), including legacy persisted `[Workflow "..."]` sessions.
pub(super) fn is_sidebar_hidden(s: &Session) -> bool {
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
    SaveMcpIntegration {
        integration: McpIntegrationInfo,
        secret: Option<String>,
    },
    DeleteMcpIntegration(String),
    TestMcpIntegration(String),
    SaveHostPolicy(HostPolicy),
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
    McpIntegrations,
    HostPolicy,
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
    pub mcp_integrations: &'a Option<Vec<McpIntegrationInfo>>,
    pub host_policy: &'a Option<HostPolicy>,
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

