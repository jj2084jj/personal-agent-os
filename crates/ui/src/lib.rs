//! Chat UI shared by the desktop and iOS apps (GPUI). All state lives on the host;
//! this renders `AppFacade` projections (`AppSnapshot` / `AdminPanelVm`) and dispatches `AppIntent`s.
//! Visual styling binds exclusively to `DesignTokens` (`tokens.rs` ↔ root `DESIGN.md` Coinbase).

pub mod avatars;
mod chat_format;
pub mod icons;
pub mod input;
pub mod markdown;
pub mod motion;
pub mod native_ios_input;
pub mod native_ios_picker;
pub mod native_notifications;
mod office;
pub mod tokens;

pub use tokens::*;

use gpui::{
    AnimationExt, AnyElement, App, ClipboardItem, Context, Entity, Focusable, FontWeight, Hsla, Image, ImageFormat,
    KeyBinding, MouseButton, ScrollHandle, SharedString, Window, WindowHandle, WindowOptions, actions, deferred, div,
    hsla, img, prelude::*, px, relative, rgb,
};
use icons::{LucideIcon, lucide_icon};
use input::{EscapePressed, Submitted, TextInput, selectable_text, selectable_text_fit};
use pao_client::facade::{
    ActiveSessionVm, AdminResource, AppFacade, AppIntent, AppSection, AppSnapshot, AppearanceMode,
    DEFAULT_CHAT_PAGE_SIZE, DispatchAck, FacadeError, InAppAlertVm, MediaViewState, MediaViewVm, SessionMode,
    SessionNotificationBadge, SessionSummaryVm, UnifiedWorkflowCardVm, agent_display_label, agent_short_label,
    auto_assign_session_mode,
};
use pao_client::{ClientEvent, Connection, Item, TurnMetrics};
use pao_protocol::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

/// Monospace for commands and tool output. iOS can't resolve named font families
/// through GPUI's text system (it panics), so the phone uses the system font.
#[cfg(target_os = "ios")]
const MONO: &str = ".SystemUIFont";
#[cfg(not(target_os = "ios"))]
const MONO: &str = "Menlo";

/// Remote iOS builds connect with the Device role (ADR-019): admin write forms
/// stay hidden and only Mac Owner builds expose pairing/account/skill mutations.
#[cfg(target_os = "ios")]
const IS_REMOTE_IOS: bool = true;
#[cfg(not(target_os = "ios"))]
const IS_REMOTE_IOS: bool = false;

actions!(pao_ui, [StopGeneration, OpenSettings, NewSession, FocusSearch, ToggleAside]);

const AUTO_MODEL_OPTION_LABEL: &str = "Auto · 작업별 자동 배정";

const CLAUDE_MODELS: &[(&str, Option<&str>)] = &[
    (AUTO_MODEL_OPTION_LABEL, Some(AUTO_MODEL_ID)),
    ("기본", None),
    ("Sonnet", Some("sonnet")),
    ("Opus", Some("opus")),
    ("Haiku", Some("haiku")),
    ("Sonnet 4.5", Some("claude-sonnet-4-5")),
    ("Opus 4.1", Some("claude-opus-4-1")),
];

const AGY_MODELS: &[(&str, Option<&str>)] = &[
    (AUTO_MODEL_OPTION_LABEL, Some(AUTO_MODEL_ID)),
    ("기본", None),
    ("Gemini 4 Neon (High)", Some("gemini-4-neon-high")),
    ("Gemini 4 Neon (Medium)", Some("gemini-4-neon-medium")),
    ("Gemini 4 Carbon (High)", Some("gemini-4-carbon-high")),
    ("Gemini 4 Carbon (Medium)", Some("gemini-4-carbon-medium")),
    ("Gemini 4 Carbon (Low)", Some("gemini-4-carbon-low")),
    ("Claude Opus 5.5 (High)", Some("claude-opus-5-5-high")),
    ("Claude Sonnet 5.5 (High)", Some("claude-sonnet-5-5-high")),
    ("Gemini 2.5 Pro", Some("gemini-2.5-pro")),
    ("Gemini 2.5 Flash", Some("gemini-2.5-flash")),
];

const CODEX_MODELS: &[(&str, Option<&str>)] = &[
    (AUTO_MODEL_OPTION_LABEL, Some(AUTO_MODEL_ID)),
    ("기본", None),
    ("GPT-5 Codex", Some("gpt-5-codex")),
    ("GPT-5.5", Some("gpt-5.5")),
    ("GPT-4.1", Some("gpt-4.1")),
    ("o3", Some("o3")),
];

fn models_for_agent(agent: AgentKind) -> &'static [(&'static str, Option<&'static str>)] {
    match agent {
        AgentKind::Claude | AgentKind::Mock => CLAUDE_MODELS,
        AgentKind::Agy => AGY_MODELS,
        AgentKind::Codex => CODEX_MODELS,
    }
}

/// Creates a connection from a pairing invite (the phone's onboarding).
pub type Connector = Box<dyn Fn(&str) -> Result<(Connection, UnboundedReceiver<ClientEvent>), String>>;

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Chat,
    Office,
    Approvals,
    BrowserView,
    Artifacts,
    Admin,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AdminTab {
    Devices,
    Providers,
    Workflows,
    Accounts,
    Skills,
    Stats,
    Audit,
}

const ADMIN_TABS: &[(AdminTab, &str, &str)] = &[
    (AdminTab::Devices, "devices", "기기"),
    (AdminTab::Providers, "providers", "런타임·모델"),
    (AdminTab::Workflows, "workflows", "워크플로"),
    (AdminTab::Accounts, "accounts", "계정"),
    (AdminTab::Skills, "skills", "스킬"),
    (AdminTab::Stats, "stats", "통계"),
    (AdminTab::Audit, "audit", "감사 로그"),
];

const F_ID: &str = "ID (영문, 예: naver-main)";
const F_SERVICE: &str = "서비스 이름";
const F_ALIAS: &str = "별칭";
const F_PURPOSE: &str = "용도";
const F_ORIGIN: &str = "사이트 주소 (예: https://nid.naver.com)";
const F_USERNAME: &str = "아이디";
const F_PASSWORD: &str = "비밀번호 (수정 시 비우면 유지)";

/// Two-step confirmation state for irreversible destructive actions (`UX-A05`).
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum ConfirmAction {
    EmergencyStop,
    CloseSession(SessionId),
    DeleteFavorite(String),
    RevokeDevice(String),
    DeleteAccount(String),
    DeleteOfficeRoom(String),
    DeleteOfficeSchedule(String),
}

struct AccountForm {
    fields: Vec<(&'static str, Entity<TextInput>)>,
    editing: bool,
}

impl AccountForm {
    fn new(existing: Option<&AccountInfo>, cx: &mut Context<ChatApp>) -> Self {
        let v = |f: fn(&AccountInfo) -> String| existing.map(f).unwrap_or_default();
        let mut mk = |label: &'static str, value: String, masked: bool| {
            let input = cx.new(|cx| {
                let i = TextInput::new(cx, label, &value).single_line();
                if masked { i.masked() } else { i }
            });
            (label, input)
        };
        let fields = vec![
            mk(F_ID, v(|a| a.id.clone()), false),
            mk(F_SERVICE, v(|a| a.service.clone()), false),
            mk(F_ALIAS, v(|a| a.alias.clone()), false),
            mk(F_PURPOSE, v(|a| a.purpose.clone()), false),
            mk(F_ORIGIN, v(|a| a.allowed_origins.join(", ")), false),
            mk(F_USERNAME, String::new(), false),
            mk(F_PASSWORD, String::new(), true),
        ];
        Self { fields, editing: existing.is_some() }
    }
}

#[derive(Clone)]
pub(crate) struct SubtaskDraftRow {
    pub id: String,
    pub title: Entity<TextInput>,
    pub prompt: Entity<TextInput>,
    pub assignee_employee_id: Option<String>,
    pub depends_on: Vec<String>,
    pub input_contract: Option<String>,
    pub output_contract: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubtaskEditorTarget {
    HireModal,
    OfficeSchedule,
}

pub(crate) fn default_employee_avatar_key() -> String {
    avatars::EMPLOYEE_AVATAR_PRESETS.first().map(|(k, _)| (*k).to_string()).unwrap_or_else(|| "emp-writer".into())
}

pub(crate) fn new_subtask_row(
    wire: Option<&EmployeeSubtaskWire>,
    idx: usize,
    cx: &mut Context<ChatApp>,
) -> SubtaskDraftRow {
    let id =
        wire.map(|w| w.id.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("step-{}", idx + 1));
    let initial_title = wire.map(|w| w.title.as_str()).unwrap_or("");
    let initial_prompt = wire.map(|w| w.prompt.as_str()).unwrap_or("");
    let title = cx.new(|cx| TextInput::new(cx, "하위 작업 제목 (예: 자료 수집 및 정리)", initial_title).single_line());
    let prompt = cx.new(|cx| TextInput::new(cx, "이 단계에서 직원이 수행할 지시 내용", initial_prompt));
    SubtaskDraftRow {
        id,
        title,
        prompt,
        assignee_employee_id: wire.and_then(|w| w.assignee_employee_id.clone()),
        depends_on: wire.map(|w| w.depends_on.clone()).unwrap_or_default(),
        input_contract: wire.and_then(|w| w.input_contract.clone()),
        output_contract: wire.and_then(|w| w.output_contract.clone()),
    }
}

pub(crate) fn collect_subtask_wires(rows: &[SubtaskDraftRow], cx: &App) -> Vec<EmployeeSubtaskWire> {
    rows.iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let raw_title = row.title.read(cx).text().trim().to_string();
            let raw_prompt = row.prompt.read(cx).text().trim().to_string();
            if raw_title.is_empty() && raw_prompt.is_empty() {
                return None;
            }
            let title = if raw_title.is_empty() { format!("단계 {}", i + 1) } else { raw_title };
            let prompt = if raw_prompt.is_empty() { title.clone() } else { raw_prompt };
            Some(EmployeeSubtaskWire {
                id: if row.id.trim().is_empty() { format!("step-{}", i + 1) } else { row.id.clone() },
                title,
                prompt,
                assignee_employee_id: row.assignee_employee_id.clone(),
                depends_on: row.depends_on.clone(),
                input_contract: row.input_contract.clone(),
                output_contract: row.output_contract.clone(),
                verification_check: None,
            })
        })
        .collect()
}

pub(crate) fn render_progress_gauge(done: u32, total: u32, t: &DesignTokens) -> AnyElement {
    let safe_total = total.max(1);
    let pct = (done as f32 / safe_total as f32).clamp(0.0, 1.0);
    let fill_color = if done >= safe_total { t.status_ok } else { t.text_accent };
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(56.))
                .h(px(6.))
                .rounded_full()
                .overflow_hidden()
                .bg(t.surface_strong)
                .child(div().h_full().w(relative(pct)).rounded_full().bg(fill_color)),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_secondary)
                .child(format!("{done}/{safe_total}")),
        )
        .into_any_element()
}

pub struct ChatApp {
    facade: AppFacade<Connection>,
    connector: Option<Connector>,
    composer: Entity<TextInput>,
    workspace: Entity<TextInput>,
    session_search_input: Entity<TextInput>,
    rename_input: Entity<TextInput>,
    renaming_session: Option<SessionId>,
    fav_label_input: Entity<TextInput>,
    fav_body_input: Entity<TextInput>,
    api_key_inputs: HashMap<&'static str, Entity<TextInput>>,
    favorite_error: Option<String>,
    draft_agent: AgentKind,
    draft_profile_id: Option<String>,
    draft_model: Option<String>,
    scroll: ScrollHandle,
    composer_scroll: ScrollHandle,
    theme: DesignTokens,
    /// Phone layout: model picker collapses into a compact header pill until tapped.
    show_model_picker: bool,
    /// Left navigation aside drawer open/closed state (`UX-03`).
    aside_open: bool,
    /// Tracks viewport compact-mode transitions so resizing desktop -> mobile auto-closes the drawer.
    was_compact: bool,
    /// Currently open floating select popover key (mutually exclusive across all selects).
    open_select: Option<&'static str>,
    /// Small tools button popover for saved prompt/skill favorites above the composer.
    show_favorites_tray: bool,
    selected_employee_target: Option<(String, String)>,
    /// Whether incoming streaming events should auto-scroll to the bottom (`UX-05`).
    auto_follow_bottom: bool,
    /// Throttle guard for reverse history pagination (`UX-05`).
    last_loaded_total: Option<(SessionId, usize)>,
    /// Approval cards whose technical details drawer is currently expanded.
    expanded_approvals: HashSet<ApprovalId>,
    /// Chat user prompt indices whose full multiline text is currently expanded (`UX-09`).
    expanded_chat_prompts: HashSet<usize>,
    view: View,
    previous_view: View,
    admin_tab: AdminTab,
    /// Images shown inline or in the viewer, by the path they were requested with.
    images: HashMap<PathBuf, (Arc<Image>, Option<f32>)>,
    /// FIFO/LRU eviction order for `images` so RAM usage stays bounded.
    image_order: std::collections::VecDeque<PathBuf>,
    /// Decoded live browser frame `(frame_seq, image, aspect)`; memory only (`UX-10@1`).
    live_frame: Option<(u64, Arc<gpui::RenderImage>, Option<f32>)>,
    image_requests: HashMap<uuid::Uuid, PathBuf>,
    requested: HashSet<PathBuf>,
    artifact: Option<PathBuf>,
    /// Artifact waiting for the second "정말 삭제" click.
    confirm_delete: Option<PathBuf>,
    /// Generic two-step confirmation for destructive actions (`UX-A05`).
    pending_confirm: Option<ConfirmAction>,
    account_form: Option<AccountForm>,
    onboarding_error: Option<String>,
    /// Favorite skill IDs, shown as quick-access chips above the composer.
    favorite_skills: HashSet<String>,
    /// Custom model input for the active session & composer model menu.
    model_input: Entity<TextInput>,
    /// Whether the inline local folder picker inside `aside_nav` is expanded.
    show_workspace_picker: bool,
    /// Explicitly selected platform tab inside `composer-model-menu`, if overridden from active session.
    model_menu_profile_id: Option<String>,
    /// Skill path input for installing new skills.
    skill_path_input: Entity<TextInput>,
    /// Last user prompt dispatched in the active session for quick retry (`UX-A06`).
    last_sent_prompt: Option<String>,
    /// Non-blocking top slide-down feedback toast (auto-dismisses after 5s).
    toast: Option<String>,
    toast_seq: u64,
    toast_dismissing: bool,
    /// In-app alert banner IDs that already have a 5s auto-dismiss timer scheduled.
    alert_auto_dismiss_scheduled: HashSet<String>,
    /// In-app alert banner IDs currently playing their upward slide-out exit.
    dismissing_alerts: HashSet<String>,
    /// Monotonic generation for attached transport event loops so re-pairing ignores stale disconnects.
    connection_gen: u64,
    /// Local editor/form inputs for `AI 사무실` (`crates/ui/src/office.rs`).
    office_ui: office::OfficeUiState,
    /// "채팅에서 바로 직원 고용" 모달 상태
    show_hire_modal: bool,
    hire_name_input: Entity<TextInput>,
    hire_manual_input: Entity<TextInput>,
    hire_cron_input: Entity<TextInput>,
    hire_room_id: Option<String>,
    hire_scheduled: bool,
    hire_favorite: bool,
    hire_avatar_key: String,
    hire_subtasks: Vec<SubtaskDraftRow>,
    hire_draft_applied: bool,
    hire_error: Option<String>,
    /// Files attached to the next chat message (images, videos, documents).
    attached_files: Vec<PathBuf>,
    pending_uploads: usize,
}

fn image_format(p: &Path) -> Option<ImageFormat> {
    match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

fn strip_uuid_prefix(s: &str) -> &str {
    // Matches canonical UUID (`8-4-4-4-12` hex + `-` = 36 chars) followed by `_`.
    if let Some((head, tail)) = s.split_once('_')
        && head.len() == 36
    {
        let parts: Vec<&str> = head.split('-').collect();
        if parts.len() == 5
            && [8usize, 4, 4, 4, 12].iter().enumerate().all(|(idx, &expected)| {
                parts[idx].len() == expected && parts[idx].bytes().all(|b| b.is_ascii_hexdigit())
            })
            && !tail.is_empty()
        {
            return tail;
        }
    }
    s
}

/// Strips server `upl_<32hex>_` and iOS picker `<uuid>_` temp prefixes for readable chip/toast labels.
pub(crate) fn display_attachment_name(p: &Path) -> String {
    let raw = file_name(p);
    let mut s = raw.as_str();
    if let Some(rest) = s.strip_prefix("upl_")
        && let Some((hex_id, tail)) = rest.split_once('_')
        && hex_id.len() == 32
        && hex_id.bytes().all(|b| b.is_ascii_hexdigit())
        && !tail.is_empty()
    {
        s = tail;
    }
    s = strip_uuid_prefix(s);
    if s.is_empty() { raw } else { s.to_string() }
}

fn session_display_name(s: &SessionSummaryVm) -> String {
    s.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "새 대화".to_string())
}

pub(crate) fn office_access_label(level: OfficeAccessLevel) -> &'static str {
    match level {
        OfficeAccessLevel::Off => "차단",
        OfficeAccessLevel::ReadOnly => "읽기 전용",
        OfficeAccessLevel::Manage => "관리 허용",
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

/// Pure UTF-8-safe 2-line collapsible preview helper (`UX-09`, Strict DRY).
///
/// Preserves explicit newlines while soft-wrapping lines longer than `max_chars_per_line`
/// Unicode scalar characters. Returns `(preview, is_truncated)`.
pub(crate) fn preview_two_lines(text: &str, max_chars_per_line: usize) -> (String, bool) {
    let width = max_chars_per_line.max(1);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim_end();
    if trimmed.is_empty() {
        return (String::new(), false);
    }

    let mut visual_lines: Vec<(String, bool)> = Vec::with_capacity(2);
    let mut truncated = false;

    'outer: for (para_idx, raw_line) in trimmed.split('\n').enumerate() {
        let chars: Vec<char> = raw_line.chars().collect();
        if chars.is_empty() {
            if visual_lines.len() >= 2 {
                truncated = true;
                break;
            }
            visual_lines.push((String::new(), para_idx > 0));
            continue;
        }
        let mut offset = 0usize;
        while offset < chars.len() {
            if visual_lines.len() >= 2 {
                truncated = true;
                break 'outer;
            }
            let end = (offset + width).min(chars.len());
            let chunk: String = chars[offset..end].iter().collect();
            let is_new_para = para_idx > 0 && offset == 0;
            visual_lines.push((chunk, is_new_para));
            offset = end;
        }
    }

    if !truncated {
        return (trimmed.to_string(), false);
    }

    if let Some((last_line, _)) = visual_lines.last_mut() {
        let last_chars: Vec<char> = last_line.chars().collect();
        let cut = if last_chars.len() >= width { width.saturating_sub(1) } else { last_chars.len() };
        let prefix: String = last_chars[..cut].iter().collect();
        *last_line = format!("{}…", prefix.trim_end());
    }

    let mut out = String::new();
    for (idx, (line, is_new_para)) in visual_lines.into_iter().enumerate() {
        if idx > 0 && is_new_para {
            out.push('\n');
        }
        out.push_str(&line);
    }
    (out, true)
}

/// Renders multiline text cleanly as stacked `div()` lines preserving explicit newlines (`UX-09`).
pub(crate) fn render_multiline_text(text: &str, color: Hsla) -> gpui::Div {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim_end();
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .text_sm()
        .line_height(relative(1.45))
        .text_color(color)
        .children(trimmed.split('\n').map(|line| {
            if line.is_empty() {
                div().w_full().min_h(px(12.))
            } else {
                div().w_full().min_w_0().child(line.to_string())
            }
        }))
}

/// Translates English host/protocol/network error messages into clear Korean for the UI.
pub(crate) fn localize_error_message(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "알 수 없는 오류가 발생했습니다.".into();
    }
    // Already contains Korean characters: keep as-is.
    if trimmed.chars().any(|c| ('가'..='힣').contains(&c)) {
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("not_found_error") || lower.contains("api error: 404") {
        return "선택한 모델을 현재 런타임에서 찾을 수 없습니다 (404). 다른 모델이나 런타임을 선택하세요.".into();
    }
    if lower.contains("unparseable message") || lower.contains("failed to parse") || lower.contains("unknown variant") {
        return "호스트와 메시지 형식이 맞지 않습니다. Mac 호스트를 최신 버전으로 재시작해 주세요.".into();
    }
    if lower.contains("host connection is not available")
        || lower.contains("disconnected")
        || lower.contains("not connected")
    {
        return "호스트에 연결되어 있지 않습니다. 연결 상태를 확인해 주세요.".into();
    }
    if lower.contains("connection refused") || lower.contains("connect error") || lower.contains("websocket") {
        return "호스트 서버에 연결할 수 없습니다. 서버 실행 상태와 네트워크를 확인해 주세요.".into();
    }
    if lower.contains("approvals cannot be queued while offline") {
        return "오프라인 상태에서는 승인할 수 없습니다. 재연결 후 다시 시도해 주세요.".into();
    }
    if lower.contains("no session is currently selected")
        || lower.contains("session not found")
        || lower.contains("no active session")
    {
        return "선택된 세션이 없습니다. 먼저 새 세션을 만들거나 세션을 선택해 주세요.".into();
    }
    if lower.contains("message text cannot be empty") {
        return "메시지 내용을 입력해 주세요.".into();
    }
    if lower.contains("no running task") {
        return "현재 중지할 실행 중인 작업이 없습니다.".into();
    }
    if lower.contains("secrets or credentials cannot be saved") {
        return "보안 정책상 API 키·토큰·비밀번호는 즐겨찾기에 저장할 수 없습니다.".into();
    }
    if lower.contains("favorite was not found") || lower.contains("favorite not found") {
        return "저장된 프롬프트를 찾을 수 없습니다.".into();
    }
    if lower.contains("this build cannot pair") {
        return "이 빌드에서는 기기 페어링을 지원하지 않습니다.".into();
    }
    if lower.contains("invite") || lower.contains("pairing code") || lower.contains("pair code") {
        return "초대 코드 형식이 올바르지 않거나 만료되었습니다. Mac에서 다시 복사해 주세요.".into();
    }
    if lower.contains("requires host owner permission") || lower.contains("owneronlyforbidden") {
        return "소유자 전용 기능입니다.".into();
    }
    if lower.contains("unauthorized")
        || lower.contains("invalid token")
        || lower.contains("owner role")
        || lower.contains("forbidden")
    {
        return "권한이 없습니다. Mac 호스트(소유자)에서 실행하거나 기기 연결을 다시 확인해 주세요.".into();
    }
    if lower.contains("failed to spawn") || lower.contains("no such file or directory") {
        return "실행 파일(CLI)을 찾지 못했거나 시작에 실패했습니다. Mac 호스트에 해당 CLI가 설치되어 있는지 확인해 주세요.".into();
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return "응답 시간이 초과되었습니다. 잠시 후 다시 시도해 주세요.".into();
    }
    if lower.contains("budget") || lower.contains("cost cap") {
        return "설정된 작업 예산 한도를 초과해 작업이 중단되었습니다.".into();
    }
    if lower.contains("policy") || lower.contains("denied") {
        return "보안 정책에 의해 요청이 차단되었습니다.".into();
    }
    if lower.contains("expired") {
        return "유효 시간이 만료되었습니다. 다시 요청해 주세요.".into();
    }
    if lower.contains("too large") || lower.contains("truncated") {
        return "데이터 크기가 제한을 초과했습니다.".into();
    }
    format!("요청을 처리하는 중 오류가 발생했습니다. ({trimmed})")
}

fn model_display_label(model: Option<&str>) -> String {
    match model {
        None | Some("") => "기본".to_string(),
        Some(m) if is_auto_model(m) => "Auto".to_string(),
        Some(m) => CLAUDE_MODELS
            .iter()
            .chain(AGY_MODELS.iter())
            .chain(CODEX_MODELS.iter())
            .find_map(|(label, val)| (*val == Some(m)).then(|| (*label).to_string()))
            .unwrap_or_else(|| m.to_string()),
    }
}

fn provider_agent_kind(p: &ProviderStatusWire) -> AgentKind {
    if p.id == "agy-cli" || p.provider == "antigravity" || p.provider == "google" || p.id.starts_with("google") {
        AgentKind::Agy
    } else if p.id == "codex-cli" || p.provider == "openai" || p.id.starts_with("openai") || p.id.starts_with("codex") {
        AgentKind::Codex
    } else {
        AgentKind::Claude
    }
}

/// Returns `true` when `model_id` belongs to `agent` (or is empty / `Auto`).
fn model_matches_agent(agent: AgentKind, model_id: &str) -> bool {
    let trimmed = model_id.trim();
    if trimmed.is_empty() || is_auto_model(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    match agent {
        AgentKind::Claude | AgentKind::Mock => {
            lower.contains("claude") || matches!(lower.as_str(), "sonnet" | "opus" | "haiku")
        }
        AgentKind::Agy => lower.contains("gemini") || lower.contains("agy"),
        AgentKind::Codex => {
            lower.contains("gpt")
                || lower.contains("codex")
                || lower.starts_with("o1")
                || lower.starts_with("o3")
                || lower.starts_with("o4")
        }
    }
}

/// Drops stale or cross-platform model IDs so chat badges and pickers never display an unrelated runtime's model.
fn sanitized_model_for_chat<'a>(
    raw_model: Option<&'a str>,
    provider: Option<&ProviderStatusWire>,
    agent: AgentKind,
) -> Option<&'a str> {
    let trimmed = raw_model?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_auto_model(trimmed) {
        return raw_model;
    }
    if let Some(p) = provider {
        let p_agent = provider_agent_kind(p);
        if !model_matches_agent(p_agent, trimmed) {
            return None;
        }
        if !p.models.is_empty()
            && !p.models.iter().any(|pm| pm.model_id == trimmed && model_matches_agent(p_agent, &pm.model_id))
        {
            return None;
        }
        return raw_model;
    }
    model_matches_agent(agent, trimmed).then_some(trimmed)
}

fn provider_display_name(p: &ProviderStatusWire) -> &str {
    if p.display_name.is_empty() { p.id.as_str() } else { p.display_name.as_str() }
}

/// Filters host-reported providers down to connected & gate-ready platforms eligible for chat selection (`UX-06`).
fn selectable_providers(providers: &[ProviderStatusWire]) -> Vec<&ProviderStatusWire> {
    providers.iter().filter(|p| p.connected && p.gate_ready).collect()
}

/// Builds the model options for a connected platform, always prepending the per-platform `Auto` entry (`ORCH-07`).
fn provider_model_options(provider: &ProviderStatusWire) -> Vec<ProviderModelWire> {
    let agent = provider_agent_kind(provider);
    let mut out = Vec::with_capacity(provider.models.len() + 2);
    out.push(ProviderModelWire {
        model_id: AUTO_MODEL_ID.to_string(),
        label: AUTO_MODEL_OPTION_LABEL.to_string(),
        verification: "verified".to_string(),
        failure_reason: None,
    });
    let matching_models: Vec<ProviderModelWire> = provider
        .models
        .iter()
        .filter(|m| !is_auto_model(&m.model_id) && model_matches_agent(agent, &m.model_id))
        .cloned()
        .collect();
    if matching_models.is_empty() {
        let fallback_id = if model_matches_agent(agent, &provider.default_model) {
            provider.default_model.clone()
        } else {
            String::new()
        };
        out.push(ProviderModelWire {
            model_id: fallback_id.clone(),
            label: if fallback_id.is_empty() { "기본".to_string() } else { fallback_id },
            verification: "candidate".to_string(),
            failure_reason: None,
        });
    } else {
        out.extend(matching_models);
    }
    out
}

fn format_count_with_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn format_duration_compact(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let total_secs = ms / 1000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs}s")
    }
}

fn format_tokens_compact(input_tokens: u64, output_tokens: u64) -> Option<String> {
    let total = input_tokens.saturating_add(output_tokens);
    if total == 0 {
        return None;
    }
    Some(format!(
        "{} tok (in {} · out {})",
        format_count_with_commas(total),
        format_count_with_commas(input_tokens),
        format_count_with_commas(output_tokens),
    ))
}

/// Formats elapsed duration and token usage for the right side of an assistant reply footer.
/// Returns `None` when no positive duration or token count is recorded.
fn format_turn_metrics_compact(metrics: &TurnMetrics) -> Option<String> {
    let dur = metrics.elapsed_ms.filter(|&ms| ms > 0).map(format_duration_compact);
    let tok = format_tokens_compact(metrics.input_tokens, metrics.output_tokens);
    match (dur, tok) {
        (Some(d), Some(t)) => Some(format!("{d} · {t}")),
        (Some(d), None) => Some(d),
        (None, Some(t)) => Some(t),
        (None, None) => None,
    }
}

/// Formats per-message route attribution badge (`ORCH-07`).
fn format_route_badge_label(route: &RouteAttributionWire) -> String {
    let model = if route.model.is_empty() { "기본" } else { route.model.as_str() };
    let mut parts = vec![route.role_label.clone(), route.tier.clone(), model.to_string()];
    if let Some(from) = route.downgraded_from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("하위 티어 폴백 ({from})"));
    }
    if let Some(from) = route.cross_fallback_from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("교차 전환 ({from})"));
    }
    parts.join(" · ")
}

/// Returns true when a running office employee should appear in the active chat composer bar.
fn should_show_running_employee_in_session(emp: &OfficeScheduleWire, selected_sid: Option<SessionId>) -> bool {
    emp.is_running && selected_sid.is_some() && emp.active_session_id == selected_sid
}

/// Formats the status text displayed on the in-session employee progress bar.
fn running_employee_bar_label(emp_name: &str, step_label: &str, is_paused: bool, needs_input: bool) -> String {
    if is_paused {
        format!("{emp_name} 일시 중지 (대화 입력 시 재개) · {step_label}")
    } else if needs_input {
        format!("{emp_name} (확인 필요) · {step_label}")
    } else {
        format!("{emp_name} 작업 중 · {step_label}")
    }
}

fn default_profile_id_for_agent(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude | AgentKind::Mock => "claude-cli",
        AgentKind::Agy => "agy-cli",
        AgentKind::Codex => "codex-cli",
    }
}

/// Formats the display label for a provider profile (preferring `profile_id` over coarse
/// `AgentKind` so Direct APIs like `google-direct` / `raon-direct` display accurately).
fn profile_display_label(profile_id: Option<&str>, agent: AgentKind) -> &'static str {
    match profile_id.map(str::trim) {
        Some("anthropic-direct") => "Claude API",
        Some("google-direct") => "Google Gemini API",
        Some("raon-direct") => "Krafton Raon API",
        Some("openai-direct") => "OpenAI API",
        Some("claude-cli") => "Claude Code",
        Some("agy-cli") => "Antigravity (agy)",
        Some("codex-cli") => "Codex CLI",
        Some("gemini-cli") => "Gemini CLI",
        Some("local-api") => "Local API",
        _ => agent_display_label(agent),
    }
}

/// Short provider tag for compact sidebar/home session badges (e.g. `[Raon]`, `[Gemini API]`).
fn profile_short_label(profile_id: Option<&str>, agent: AgentKind) -> &'static str {
    match profile_id.map(str::trim) {
        Some("anthropic-direct") => "Claude API",
        Some("google-direct") => "Gemini API",
        Some("raon-direct") => "Raon",
        Some("openai-direct") => "OpenAI",
        Some("claude-cli") => "Claude",
        Some("agy-cli") => "agy",
        Some("codex-cli") => "Codex",
        Some("gemini-cli") => "Gemini",
        Some("local-api") => "Local",
        _ => agent_short_label(agent),
    }
}

/// Formats the display label for the active session's provider profile.
fn session_provider_display_label(summary: &SessionSummaryVm) -> &'static str {
    profile_display_label(summary.profile_id.as_deref(), summary.agent)
}

/// Resolves `(agent, profile_id)` for a new unsaved chat draft.
/// When host providers are loaded and at least one is connected & gate-ready, never falls back
/// to a disconnected CLI (`claude-cli` / `codex-cli`); selects the first connected provider.
fn resolve_draft_provider(
    draft_agent: AgentKind,
    draft_profile_id: Option<&str>,
    loaded_providers: Option<&[ProviderStatusWire]>,
) -> (AgentKind, Option<String>) {
    if let Some(all) = loaded_providers {
        let connected = selectable_providers(all);
        if !connected.is_empty() {
            if let Some(pid) = draft_profile_id.map(str::trim).filter(|s| !s.is_empty())
                && let Some(p) = connected.iter().copied().find(|p| p.id == pid)
            {
                return (provider_agent_kind(p), Some(p.id.clone()));
            }
            let default_pid = default_profile_id_for_agent(draft_agent);
            if let Some(p) = connected.iter().copied().find(|p| p.id == default_pid) {
                return (provider_agent_kind(p), Some(p.id.clone()));
            }
            let first = connected[0];
            return (provider_agent_kind(first), Some(first.id.clone()));
        }
    }
    (draft_agent, draft_profile_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
}

/// Resolves `(agent, profile_id)` for the composer chip and model selector.
/// Existing sessions never inherit local `draft_profile_id`, keeping top header, bottom chip,
/// desktop, and mobile strictly synchronized.
fn resolve_composer_provider(
    active_session: Option<(AgentKind, Option<&str>)>,
    draft_agent: AgentKind,
    draft_profile_id: Option<&str>,
    loaded_providers: Option<&[ProviderStatusWire]>,
) -> (AgentKind, String) {
    if let Some((agent, session_profile_id)) = active_session {
        let pid = session_profile_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| default_profile_id_for_agent(agent).to_string());
        return (agent, pid);
    }
    let (agent, pid) = resolve_draft_provider(draft_agent, draft_profile_id, loaded_providers);
    let resolved_pid = pid.unwrap_or_else(|| default_profile_id_for_agent(agent).to_string());
    (agent, resolved_pid)
}

/// Formats the compact in-flight model + activity indicator rendered under streaming/thinking.
fn format_active_work_status(session: &ActiveSessionVm) -> (String, String) {
    let route_matches_session = session.active_route.as_ref().is_some_and(|route| {
        session
            .summary
            .profile_id
            .as_deref()
            .filter(|p| !p.is_empty())
            .is_none_or(|p| p == route.profile_id)
    });
    let model_text = if route_matches_session
        && let Some(route) = &session.active_route
    {
        let model = if route.model.is_empty() { "기본" } else { route.model.as_str() };
        format!("{} · {} ({} · {})", route.profile_id, model, route.role_label, route.tier)
    } else {
        let platform = session
            .summary
            .profile_id
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| agent_short_label(session.summary.agent));
        let model_label = model_display_label(session.summary.model.as_deref());
        format!("{platform} · {model_label}")
    };
    let activity_text = chat_format::friendly_activity_label(
        session.active_activity.as_deref().unwrap_or(""),
    );
    (model_text, activity_text)
}

fn format_pao_usage_line(quota: &ProviderQuotaStatusWire) -> String {
    let base = format!(
        "PAO 누적 사용량: 입력 {} · 출력 {} 토큰",
        format_count_with_commas(quota.pao_input_tokens),
        format_count_with_commas(quota.pao_output_tokens),
    );
    if quota.pao_cost_micros > 0 { format!("{base} · 비용 ${:.4}", quota.pao_cost_usd()) } else { base }
}

/// Converts remaining quota percentage into `(used_pct, remaining_pct, used_ratio)` for a gauge bar.
fn quota_bucket_gauge(remaining_percent: Option<u8>) -> Option<(u8, u8, f32)> {
    let remaining = remaining_percent?.min(100);
    let used = 100 - remaining;
    Some((used, remaining, f32::from(used) / 100.0))
}

/// Computes `(total_tokens, output_pct, output_ratio)` for the PAO cumulative output-vs-total gauge bar.
fn pao_token_output_gauge(input_tokens: u64, output_tokens: u64) -> Option<(u64, u8, f32)> {
    let total = input_tokens.saturating_add(output_tokens);
    if total == 0 {
        return None;
    }
    let ratio = (output_tokens as f64 / total as f64).clamp(0.0, 1.0);
    let out_pct = (ratio * 100.0).round().clamp(0.0, 100.0) as u8;
    Some((total, out_pct, ratio as f32))
}

/// Toggles inclusion of `profile_id` in the cross-platform fallback priority list (`ORCH-09`).
fn toggle_fallback_priority(priority: &[String], profile_id: &str) -> Vec<String> {
    let mut next = priority.to_vec();
    if let Some(pos) = next.iter().position(|id| id == profile_id) {
        next.remove(pos);
    } else {
        next.push(profile_id.to_string());
    }
    next
}

/// Moves `profile_id` one slot up (`move_up == true`) or down (`move_up == false`) in `priority` (`ORCH-09`).
fn reorder_fallback_priority(priority: &[String], profile_id: &str, move_up: bool) -> Vec<String> {
    let mut next = priority.to_vec();
    let Some(pos) = next.iter().position(|id| id == profile_id) else {
        return next;
    };
    if move_up && pos > 0 {
        next.swap(pos, pos - 1);
    } else if !move_up && pos + 1 < next.len() {
        next.swap(pos, pos + 1);
    }
    next
}

/// Controls whether the iOS native UIKit `UITextView` composer overlay should be visible.
/// Must return `false` whenever any navigation drawer, dropdown, favorites tray, or modal
/// (`show_hire_modal`, `renaming_session`, `account_form`) is active over the chat screen.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_show_native_composer(
    in_chat_view: bool,
    aside_open: bool,
    select_open: bool,
    favorites_tray_open: bool,
    hire_modal_open: bool,
    renaming_session: bool,
    account_form_open: bool,
    has_transport: bool,
) -> bool {
    in_chat_view
        && !aside_open
        && !select_open
        && !favorites_tray_open
        && !hire_modal_open
        && !renaming_session
        && !account_form_open
        && has_transport
}

/// Security UX invariant: credential login, handoff resume, final blog publish,
/// and high-risk CLI/package/git actions (`ORCH-20`) must always be approved one time.
fn allows_session_approval(req: &ApprovalRequest) -> bool {
    pao_client::facade::allows_session_approval(req)
}

/// Translates technical tool names and inputs into clear Korean action labels and
/// readable target summaries for approval cards.
fn friendly_approval_title(req: &ApprovalRequest) -> (String, String) {
    let field = |k: &str| req.input.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let fallback_summary = || truncate_chars(&pao_client::summarize(&req.input), 180);

    match req.tool.as_str() {
        "Bash" => {
            let cmd = field("command").map(|s| truncate_chars(s, 180)).unwrap_or_else(fallback_summary);
            ("터미널 명령 실행".into(), cmd)
        }
        "mcp__pao__git_run" => {
            let action = field("action").unwrap_or("git");
            let args = req
                .input
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let target = if args.is_empty() { format!("git {action}") } else { format!("git {action} {args}") };
            ("Git 작업 실행 (Host 중계)".into(), truncate_chars(&target, 180))
        }
        "mcp__pao__pkg_install" => {
            let mgr = field("manager").unwrap_or("pkg");
            let pkgs = req
                .input
                .get("packages")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let target = if pkgs.is_empty() { mgr.to_string() } else { format!("{mgr}: {pkgs}") };
            ("패키지 설치 (Host 샌드박스)".into(), truncate_chars(&target, 180))
        }
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            let path = field("file_path")
                .or_else(|| field("notebook_path"))
                .or_else(|| field("path"))
                .map(|s| truncate_chars(s, 180))
                .unwrap_or_else(fallback_summary);
            ("파일 수정/저장".into(), path)
        }
        "mcp__pao__browser_login" => {
            let account = field("account_id").or_else(|| field("account"));
            let kind = field("field").map(|f| match f {
                "username" => "아이디",
                "password" => "비밀번호",
                other => other,
            });
            let target = match (account, kind) {
                (Some(a), Some(k)) => format!("{a} · {k}"),
                (Some(a), None) => a.to_string(),
                (None, Some(k)) => k.to_string(),
                (None, None) => fallback_summary(),
            };
            ("계정 로그인 자동 입력".into(), target)
        }
        "mcp__pao__blog_draft_save" | "mcp__pao__blog_publish" => {
            let title = if req.tool == "mcp__pao__blog_publish" {
                "블로그 최종 공개 발행"
            } else {
                "블로그 임시저장"
            };
            let channel = field("channel").or_else(|| field("platform")).or_else(|| field("site"));
            let post_title = field("title").or_else(|| field("post_title")).or_else(|| field("slug"));
            let target = match (channel, post_title) {
                (Some(c), Some(t)) => format!("{c} · {}", truncate_chars(t, 120)),
                (Some(c), None) => c.to_string(),
                (None, Some(t)) => truncate_chars(t, 140),
                (None, None) => fallback_summary(),
            };
            (title.into(), target)
        }
        "mcp__pao__workflow_run" => {
            let name = field("name")
                .or_else(|| req.input.get("workflow").and_then(|w| w.get("name")).and_then(|v| v.as_str()))
                .map(|s| truncate_chars(s, 140))
                .unwrap_or_else(fallback_summary);
            ("멀티 에이전트 워크플로 실행".into(), name)
        }
        other => (other.to_string(), fallback_summary()),
    }
}

fn approval_ttl_hint(expires_at_ms: i64) -> Option<String> {
    if expires_at_ms <= 0 {
        return None;
    }
    let now_ms =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let rem_secs = (expires_at_ms - now_ms) / 1000;
    if rem_secs <= 0 {
        Some("시간 만료됨 — 다시 요청하세요".into())
    } else if rem_secs < 60 {
        Some(format!("유효 시간 약 {rem_secs}초 남음"))
    } else {
        Some(format!("유효 시간 약 {}분 남음", (rem_secs as u64).div_ceil(60)))
    }
}

/// width / height from the file header (PNG, GIF, JPEG), so the image box keeps its
/// proportions when scaled to the screen width instead of reserving its full height.
fn aspect_ratio(b: &[u8]) -> Option<f32> {
    let be = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as f32);
    let (w, h) = if b.starts_with(b"\x89PNG") {
        (
            u32::from_be_bytes(b.get(16..20)?.try_into().ok()?) as f32,
            u32::from_be_bytes(b.get(20..24)?.try_into().ok()?) as f32,
        )
    } else if b.starts_with(b"GIF8") {
        (u16::from_le_bytes([*b.get(6)?, *b.get(7)?]) as f32, u16::from_le_bytes([*b.get(8)?, *b.get(9)?]) as f32)
    } else if b.starts_with(&[0xFF, 0xD8]) {
        // Walk JPEG segments to the first start-of-frame marker.
        let mut i = 2;
        loop {
            if *b.get(i)? != 0xFF {
                return None;
            }
            let marker = *b.get(i + 1)?;
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                break (be(i + 7)?, be(i + 5)?);
            }
            i += 2 + be(i + 2)? as usize;
        }
    } else {
        return None;
    };
    (w > 0. && h > 0.).then_some(w / h)
}

/// An image a chat item refers to: a browser screenshot, or an image file the agent wrote.
fn item_image(item: &Item) -> Option<PathBuf> {
    match item {
        Item::Tool { name, result: Some((true, out)), .. } if name == "mcp__pao__browser_screenshot" => {
            Some(PathBuf::from(out.trim()))
        }
        Item::Tool { name, input, result: Some((true, _)), .. }
            if matches!(name.as_str(), "Write" | "Edit") && image_format(Path::new(input)).is_some() =>
        {
            Some(PathBuf::from(input))
        }
        _ => None,
    }
}

impl ChatApp {
    pub(crate) fn should_show_native_composer(&self) -> bool {
        compute_show_native_composer(
            self.view == View::Chat,
            self.aside_open,
            self.open_select.is_some(),
            self.show_favorites_tray,
            self.show_hire_modal || self.office_ui.show_schedule_editor,
            self.renaming_session.is_some(),
            self.account_form.is_some(),
            self.facade.has_transport(),
        )
    }

    fn new(
        conn: Option<(Connection, UnboundedReceiver<ClientEvent>)>,
        connector: Option<Connector>,
        default_ws: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer_placeholder = if IS_REMOTE_IOS {
            "메시지 또는 작업 지시 입력"
        } else {
            "메시지나 웹·블로그 작업 지시를 입력하세요"
        };
        let composer = cx.new(|cx| TextInput::new(cx, composer_placeholder, ""));
        let ws_placeholder = if IS_REMOTE_IOS {
            "작업 폴더 (비우면 기기 전용 폴더 자동 사용)"
        } else {
            "작업 폴더 경로 (원격 기기는 비워두면 자동 할당)"
        };
        let workspace = cx.new(|cx| TextInput::new(cx, ws_placeholder, &default_ws).single_line());
        let session_search_input = cx.new(|cx| TextInput::new(cx, "세션·주제 검색", "").single_line());
        let rename_input = cx.new(|cx| TextInput::new(cx, "세션 별칭 입력 (비우면 기본값)", "").single_line());
        let fav_label_input = cx.new(|cx| TextInput::new(cx, "즐겨찾기 이름 (예: 쿠팡 최저가 확인)", "").single_line());
        let fav_body_input = cx.new(|cx| TextInput::new(cx, "프롬프트 본문 또는 /스킬 명령어 (비밀 저장 금지)", ""));
        let model_input = cx.new(|cx| {
            TextInput::new(cx, "직접 모델 ID 입력 (예: claude-sonnet-4-5, gemini-2.5-pro, o3)", "").single_line()
        });
        let skill_path_input =
            cx.new(|cx| TextInput::new(cx, "스킬 폴더 경로 (예: /path/to/my-skill)", "").single_line());
        let hire_name_input = cx.new(|cx| TextInput::new(cx, "직원 이름 (예: 블로그 초안 작가)", "").single_line());
        let hire_manual_input = cx.new(|cx| TextInput::new(cx, "직원 업무 매뉴얼(지침·선호 톤·주의사항)", ""));
        let hire_cron_input = cx.new(|cx| TextInput::new(cx, "Cron 표현식 (예: 0 9 * * *)", "0 9 * * *").single_line());
        let mut api_key_inputs: HashMap<&'static str, Entity<TextInput>> = HashMap::new();
        for (profile_id, placeholder) in [
            ("anthropic-direct", "sk-ant-... (클로드 API 키 입력)"),
            ("google-direct", "AIza... (제미나이 API 키 입력)"),
            ("raon-direct", "raon-... (Raon API 키 입력)"),
            ("openai-direct", "sk-... (코덱스/OpenAI API 키 입력)"),
        ] {
            api_key_inputs.insert(profile_id, cx.new(|cx| TextInput::new(cx, placeholder, "").single_line().masked()));
        }
        let office_ui = office::OfficeUiState::new(window, cx);

        cx.subscribe_in(&composer, window, |this, _, _: &Submitted, window, cx| this.send_message(window, cx)).detach();
        cx.subscribe_in(&composer, window, |this, _, _: &EscapePressed, _, cx| this.handle_escape(cx)).detach();
        cx.subscribe_in(&workspace, window, |this, _, _: &Submitted, _, cx| this.create_session(cx)).detach();
        cx.subscribe_in(&rename_input, window, |this, _, _: &Submitted, _, cx| this.commit_rename_session(cx)).detach();
        cx.subscribe_in(&model_input, window, |this, _, _: &Submitted, _, cx| this.apply_custom_session_model(cx))
            .detach();
        cx.subscribe_in(&fav_label_input, window, |this, _, _: &Submitted, window, cx| {
            window.focus(&this.fav_body_input.read(cx).focus_handle(cx), cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&fav_body_input, window, |this, _, _: &Submitted, window, cx| {
            this.add_favorite_from_settings(window, cx)
        })
        .detach();
        cx.subscribe_in(&hire_name_input, window, |this, _, _: &Submitted, window, cx| {
            window.focus(&this.hire_manual_input.read(cx).focus_handle(cx), cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&hire_manual_input, window, |this, _, _: &Submitted, window, cx| {
            this.submit_hire_employee(window, cx);
        })
        .detach();
        cx.subscribe_in(&skill_path_input, window, |this, _, _: &Submitted, _, cx| {
            let path = this.skill_path_input.read(cx).text().trim().to_string();
            if !path.is_empty() {
                let _ = this.facade.dispatch(AppIntent::InstallSkill(PathBuf::from(path)));
                this.show_toast("스킬 설치 요청됨", cx);
            }
        })
        .detach();
        let mut prev_search_query = String::new();
        cx.observe(&session_search_input, move |this, input, cx| {
            let query = input.read(cx).text().to_string();
            if query == prev_search_query {
                return;
            }
            prev_search_query = query.clone();
            let mode_filter = this.facade.session_mode_filter();
            let busy_only = this.facade.session_busy_only();
            let _ = this.facade.dispatch(AppIntent::SetSessionFilter { query, mode_filter, busy_only });
            cx.notify();
        })
        .detach();
        // Keep the composer caret in view only when text length changes (not on 530ms caret blink).
        let mut prev_composer_len = 0usize;
        cx.observe(&composer, move |this, input, cx| {
            let len = input.read(cx).text().len();
            if len != prev_composer_len {
                prev_composer_len = len;
                this.composer_scroll.scroll_to_bottom();
            }
        })
        .detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            let mode = this.facade.user_preferences().appearance;
            this.theme = DesignTokens::resolve(mode, window.appearance());
            cx.notify();
        })
        .detach();
        #[cfg(not(target_os = "ios"))]
        window.focus(&composer.read(cx).focus_handle(cx), cx);
        let facade = AppFacade::new(None);
        let initial_agent = facade.user_preferences().default_agent;
        let initial_compact = window.viewport_size().width < px(720.);
        let mut this = Self {
            facade,
            connector,
            composer,
            workspace,
            session_search_input,
            rename_input,
            renaming_session: None,
            fav_label_input,
            fav_body_input,
            api_key_inputs,
            favorite_error: None,
            draft_agent: initial_agent,
            draft_profile_id: None,
            draft_model: None,
            scroll: ScrollHandle::new(),
            composer_scroll: ScrollHandle::new(),
            theme: DesignTokens::for_window_appearance(window.appearance()),
            show_model_picker: false,
            aside_open: !initial_compact,
            was_compact: initial_compact,
            open_select: None,
            show_favorites_tray: false,
            selected_employee_target: None,
            auto_follow_bottom: true,
            last_loaded_total: None,
            expanded_approvals: HashSet::new(),
            expanded_chat_prompts: HashSet::new(),
            view: View::Chat,
            previous_view: View::Chat,
            admin_tab: AdminTab::Devices,
            images: HashMap::new(),
            image_order: std::collections::VecDeque::new(),
            live_frame: None,
            image_requests: HashMap::new(),
            requested: HashSet::new(),
            artifact: None,
            confirm_delete: None,
            pending_confirm: None,
            account_form: None,
            onboarding_error: None,
            favorite_skills: HashSet::new(),
            model_input,
            show_workspace_picker: false,
            model_menu_profile_id: None,
            skill_path_input,
            last_sent_prompt: None,
            toast: None,
            toast_seq: 0,
            toast_dismissing: false,
            alert_auto_dismiss_scheduled: HashSet::new(),
            dismissing_alerts: HashSet::new(),
            connection_gen: 0,
            office_ui,
            show_hire_modal: false,
            hire_name_input,
            hire_manual_input,
            hire_cron_input,
            hire_room_id: None,
            hire_scheduled: false,
            hire_favorite: true,
            hire_avatar_key: default_employee_avatar_key(),
            hire_subtasks: Vec::new(),
            hire_draft_applied: false,
            hire_error: None,
            attached_files: Vec::new(),
            pending_uploads: 0,
        };
        native_notifications::request_permission_once();
        native_ios_picker::cleanup_stale_temp_files();
        if let Some((conn, events)) = conn {
            this.attach(conn, events, cx);
        }
        let (focus_tx, mut focus_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        native_ios_input::set_on_focus_change(move || {
            let _ = focus_tx.send(());
        });
        cx.spawn(async move |this, cx| {
            while focus_rx.recv().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (pick_tx, mut pick_rx) = tokio::sync::mpsc::unbounded_channel::<Result<PathBuf, String>>();
        native_ios_picker::set_on_picked(move |res| {
            let _ = pick_tx.send(res);
        });
        cx.spawn(async move |this, cx| {
            while let Some(res) = pick_rx.recv().await {
                let keep = this
                    .update(cx, |app, cx| match res {
                        Ok(local_path) => app.upload_and_attach_remote_file(local_path, cx),
                        Err(msg) => app.show_toast(msg, cx),
                    })
                    .is_ok();
                if !keep {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn attach(&mut self, conn: Connection, mut events: UnboundedReceiver<ClientEvent>, cx: &mut Context<Self>) {
        self.connection_gen = self.connection_gen.wrapping_add(1);
        let conn_gen = self.connection_gen;
        self.facade.attach_transport(conn);
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.recv().await {
                let keep_running = this
                    .update(cx, |app, cx| {
                        if app.connection_gen != conn_gen {
                            return false;
                        }
                        app.on_event(ev, cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn on_event(&mut self, ev: ClientEvent, cx: &mut Context<Self>) {
        match &ev {
            ClientEvent::Connected => {
                // Hydrate persisted favorites, uncertain publishes, and provider statuses on connect (`UX-12`).
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::PromptFavorites));
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::UncertainPublishes));
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Providers));
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Skills));
            }
            ClientEvent::Host(HostMsg::CommandResult { cmd_id, outcome: Outcome::Ok { session_id: Some(_), .. } })
                if self.facade.is_pending_create(*cmd_id) =>
            {
                self.view = View::Chat;
            }
            ClientEvent::Host(HostMsg::QueryResult { query_id, result }) => {
                if let Some(path) = self.image_requests.remove(query_id) {
                    if let QueryResult::Artifact { artifact } = result
                        && let Some(b64) = &artifact.image_base64
                        && let Some(format) = image_format(&artifact.path)
                    {
                        use base64::Engine as _;
                        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            const MAX_CACHED_IMAGES: usize = 32;
                            let ratio = aspect_ratio(&bytes);
                            if !self.images.contains_key(&path) {
                                self.image_order.push_back(path.clone());
                            }
                            self.images.insert(path, (Arc::new(Image::from_bytes(format, bytes)), ratio));
                            while self.image_order.len() > MAX_CACHED_IMAGES {
                                if let Some(oldest) = self.image_order.pop_front() {
                                    self.images.remove(&oldest);
                                    self.requested.remove(&oldest);
                                }
                            }
                        }
                    }
                    return cx.notify(); // inline image fetches don't touch the admin state
                }
                if *result == QueryResult::Done {
                    // An admin change went through: refresh what it affects.
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Accounts));
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Devices));
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Skills));
                }
            }
            _ => {}
        }
        if let ClientEvent::Host(HostMsg::Event(Event { body: EventBody::ArtifactDeleted { requested, .. }, .. })) = &ev
        {
            self.images.remove(requested);
            self.image_order.retain(|p| p != requested);
            self.requested.remove(requested);
            if self.artifact.as_ref() == Some(requested) {
                self.artifact = None;
                self.facade.clear_admin_artifact();
            }
        }
        self.facade.on_event(&ev);
        self.schedule_alert_banner_auto_dismiss(cx);
        for os_note in self.facade.take_pending_os_notifications() {
            native_notifications::send_local_notification(&os_note.title, &os_note.body);
        }
        let offset = self.scroll.offset();
        let max_offset = self.scroll.max_offset();
        if max_offset.y > px(0.) && (max_offset.y + offset.y) > px(24.) {
            self.auto_follow_bottom = false;
        }
        if self.auto_follow_bottom {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Puts text in the message box (deep links, snapshots, favorite chip insertion).
    pub fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_text(text, window, cx));
    }

    /// Switches appearance (`System` / `Light` / `Dark`) and updates `DesignTokens` immediately.
    pub fn set_appearance(&mut self, mode: AppearanceMode, window: &Window, cx: &mut Context<Self>) {
        let _ = self.facade.dispatch(AppIntent::SetAppearance(mode));
        self.theme = DesignTokens::resolve(mode, window.appearance());
        cx.notify();
    }

    /// Switches appearance by string name ("light", "dark", "system") for CLI/snapshot hooks.
    pub fn set_appearance_by_name(&mut self, name: &str, window: &Window, cx: &mut Context<Self>) {
        let mode = match name.trim().to_ascii_lowercase().as_str() {
            "light" | "라이트" => AppearanceMode::Light,
            "dark" | "다크" => AppearanceMode::Dark,
            _ => AppearanceMode::System,
        };
        self.set_appearance(mode, window, cx);
    }

    /// Opens a view by name ("home", "chat", "approvals", "browser", "artifacts", "settings",
    /// "workflows", "accounts", "skills", "stats", "audit", "devices", or "admin:<tab>") — deep links and snapshots.
    pub fn show(&mut self, name: &str, cx: &mut Context<Self>) {
        let find_admin_tab = |t: &str| {
            let norm = t.trim().to_ascii_lowercase();
            ADMIN_TABS.iter().find(|(_, en, ko)| *en == norm || *ko == t.trim()).map(|(tab, _, _)| *tab)
        };
        let trimmed = name.trim();
        if trimmed.eq_ignore_ascii_case("home") || trimmed == "홈" {
            return self.open_home(cx);
        }
        if trimmed.eq_ignore_ascii_case("office")
            || trimmed.eq_ignore_ascii_case("ai_office")
            || trimmed.eq_ignore_ascii_case("ai-office")
            || trimmed == "사무실"
            || trimmed == "AI 사무실"
        {
            return self.open_office(cx);
        }
        if trimmed.eq_ignore_ascii_case("approvals") || trimmed == "승인함" {
            return self.open_approvals(cx);
        }
        if trimmed.eq_ignore_ascii_case("browser")
            || trimmed.eq_ignore_ascii_case("browser_view")
            || trimmed == "관전"
            || trimmed == "브라우저 관전"
        {
            return self.open_browser_view(cx);
        }
        if trimmed.eq_ignore_ascii_case("settings") || trimmed == "내 설정" {
            return self.open_settings(cx);
        }
        if let Some(tab) = find_admin_tab(trimmed) {
            return self.open_admin(tab, cx);
        }
        match trimmed.split_once(':') {
            Some((prefix, t)) if prefix.eq_ignore_ascii_case("admin") => {
                let t = find_admin_tab(t).unwrap_or(AdminTab::Devices);
                self.open_admin(t, cx)
            }
            _ if trimmed.eq_ignore_ascii_case("admin") || trimmed == "관리" || trimmed == "AI 관리" => {
                self.open_admin(self.admin_tab, cx)
            }
            _ if trimmed.eq_ignore_ascii_case("artifacts") || trimmed == "결과물" => self.open_artifacts(cx),
            _ => {
                self.view = View::Chat;
                self.open_select = None;
                let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                cx.notify();
            }
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let text = msg.into();
        let total_ms = motion::toast_duration_ms(&text);
        let hold_ms = total_ms.saturating_sub(motion::TOP_NOTIFICATION_EXIT_MS);
        self.toast = Some(text);
        self.toast_dismissing = false;
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(hold_ms)).await;
            let still_active = this
                .update(cx, |app, cx| {
                    if app.toast_seq == seq && app.toast.is_some() {
                        app.toast_dismissing = true;
                        cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !still_active {
                return;
            }
            cx.background_executor().timer(std::time::Duration::from_millis(motion::TOP_NOTIFICATION_EXIT_MS)).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_seq == seq {
                    app.toast = None;
                    app.toast_dismissing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn schedule_alert_banner_auto_dismiss(&mut self, cx: &mut Context<Self>) {
        let active_ids: Vec<String> = self.facade.snapshot().alert_banners.into_iter().map(|a| a.id).collect();
        self.alert_auto_dismiss_scheduled.retain(|id| active_ids.contains(id));
        self.dismissing_alerts.retain(|id| active_ids.contains(id));
        let hold_ms = motion::TOP_NOTIFICATION_DURATION_MS.saturating_sub(motion::TOP_NOTIFICATION_EXIT_MS);
        for alert_id in active_ids {
            if !self.alert_auto_dismiss_scheduled.insert(alert_id.clone()) {
                continue;
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(hold_ms)).await;
                let still_present = this
                    .update(cx, |app, cx| {
                        if app.alert_auto_dismiss_scheduled.contains(&alert_id) {
                            app.dismissing_alerts.insert(alert_id.clone());
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !still_present {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(motion::TOP_NOTIFICATION_EXIT_MS))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    app.dismissing_alerts.remove(&alert_id);
                    app.alert_auto_dismiss_scheduled.remove(&alert_id);
                    let _ = app.facade.dispatch(AppIntent::DismissAlertBanner { id: alert_id.clone() });
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn open_home(&mut self, cx: &mut Context<Self>) {
        self.view = View::Home;
        self.open_select = None;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Home));
        cx.notify();
    }

    fn open_office(&mut self, cx: &mut Context<Self>) {
        self.view = View::Office;
        self.open_select = None;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Office));
        cx.notify();
    }

    fn open_approvals(&mut self, cx: &mut Context<Self>) {
        self.view = View::Approvals;
        self.open_select = None;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Approvals));
        let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::UncertainPublishes));
        cx.notify();
    }

    fn open_browser_view(&mut self, cx: &mut Context<Self>) {
        self.view = View::BrowserView;
        self.open_select = None;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::BrowserView));
        cx.notify();
    }

    fn open_artifacts(&mut self, cx: &mut Context<Self>) {
        self.view = View::Artifacts;
        self.open_select = None;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Artifacts));
        if let Some(s) = self.facade.snapshot().active_session
            && let Some(p) = s.artifacts.last().cloned()
        {
            let sid = s.summary.id;
            self.artifact = Some(p.clone());
            if image_format(&p).is_some() {
                self.request_image(sid, &p);
            } else {
                let _ = self.facade.dispatch(AppIntent::ReadArtifact { session_id: sid, path: p });
            }
        }
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        if self.view != View::Settings {
            self.previous_view = self.view;
        }
        self.view = View::Settings;
        self.open_select = None;
        self.favorite_error = None;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Settings));
        let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Accounts));
        let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Providers));
        let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::RoutingPreferences));
        if self.facade.local_cli_control() {
            let _ = self.facade.dispatch(AppIntent::LoadLocalWorkspaces);
        }
        cx.notify();
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        let next = if self.previous_view == View::Settings { View::Chat } else { self.previous_view };
        self.view = next;
        self.open_select = None;
        let section = match next {
            View::Home => AppSection::Home,
            View::Chat => AppSection::Chat,
            View::Office => AppSection::Office,
            View::Approvals => AppSection::Approvals,
            View::BrowserView => AppSection::BrowserView,
            View::Artifacts => AppSection::Artifacts,
            View::Admin => AppSection::Admin,
            View::Settings => AppSection::Chat,
        };
        let _ = self.facade.dispatch(AppIntent::SelectSection(section));
        cx.notify();
    }

    fn request_image(&mut self, session_id: SessionId, path: &Path) {
        if self.requested.insert(path.to_path_buf())
            && let Ok(DispatchAck::QuerySent(id)) =
                self.facade.dispatch(AppIntent::ReadArtifact { session_id, path: path.to_path_buf() })
        {
            self.image_requests.insert(id, path.to_path_buf());
        }
    }

    fn create_session(&mut self, cx: &mut Context<Self>) {
        self.create_session_with_mode(SessionMode::Orchestration, cx);
    }

    fn resolve_draft_session_config(&self, cx: &Context<Self>) -> (AgentKind, Option<String>, Option<String>, PathBuf) {
        let workspace = PathBuf::from(self.workspace.read(cx).text().trim());
        let loaded_providers = self.facade.admin_panel().providers.as_deref();
        let (agent, profile_id) =
            resolve_draft_provider(self.draft_agent, self.draft_profile_id.as_deref(), loaded_providers);
        let provider_wire = loaded_providers
            .and_then(|list| profile_id.as_deref().and_then(|pid| list.iter().find(|p| p.id == pid)));
        let raw_model = self.draft_model.clone().or_else(|| self.facade.user_preferences().default_model.clone());
        let model = sanitized_model_for_chat(raw_model.as_deref(), provider_wire, agent).map(str::to_string);
        (agent, profile_id, model, workspace)
    }

    fn create_session_with_mode(&mut self, mode: SessionMode, cx: &mut Context<Self>) {
        self.facade.set_last_error(None);
        let (agent, profile_id, model, workspace) = self.resolve_draft_session_config(cx);
        let _ = self.facade.create_session_with_profile(agent, profile_id, model, workspace, mode);
        self.view = View::Chat;
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
        if self.was_compact {
            self.aside_open = false;
        }
        self.open_select = None;
        self.expanded_chat_prompts.clear();
        self.auto_follow_bottom = true;
        cx.notify();
    }

    fn apply_custom_session_model(&mut self, cx: &mut Context<Self>) {
        let text = self.model_input.read(cx).text().trim().to_string();
        let model = (!text.is_empty()).then_some(text);
        let label = model_display_label(model.as_deref());
        if self.facade.selected_session().is_some() {
            let _ = self.facade.dispatch(AppIntent::SetModel { model: model.clone() });
        } else {
            self.draft_model = model;
        }
        self.open_select = None;
        self.show_model_picker = false;
        self.show_toast(format!("모델 설정: {label}"), cx);
    }

    fn stop_active_generation(&mut self, cx: &mut Context<Self>) {
        if self.facade.dispatch(AppIntent::CancelActiveTask).is_ok() {
            self.show_toast("응답 생성을 중지했습니다", cx);
        } else {
            cx.notify();
        }
    }

    fn dismiss_overlays_and_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        native_ios_input::blur();
        window.blur(cx);
        self.open_select = None;
        self.show_favorites_tray = false;
        cx.notify();
    }

    fn handle_escape(&mut self, cx: &mut Context<Self>) {
        if self.show_hire_modal {
            self.show_hire_modal = false;
            self.hire_error = None;
            self.hire_draft_applied = false;
            let _ = self.facade.dispatch(AppIntent::ClearEmployeeDraft);
            return cx.notify();
        }
        if self.office_ui.show_schedule_editor {
            self.office_ui.show_schedule_editor = false;
            self.office_ui.editing_schedule_id = None;
            self.office_ui.schedule_form_error = None;
            return cx.notify();
        }
        if self.pending_confirm.take().is_some() {
            return cx.notify();
        }
        if self.open_select.take().is_some() {
            return cx.notify();
        }
        if self.was_compact && self.aside_open {
            self.aside_open = false;
            return cx.notify();
        }
        if self.show_favorites_tray {
            self.show_favorites_tray = false;
            return cx.notify();
        }
        if self.show_model_picker {
            self.show_model_picker = false;
            return cx.notify();
        }
        if self.view == View::Settings {
            return self.close_settings(cx);
        }
        if self.facade.snapshot().active_session.is_some_and(|s| s.summary.busy) {
            self.stop_active_generation(cx);
        }
    }

    fn commit_rename_session(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.renaming_session.take() else { return };
        let title = self.rename_input.read(cx).text().trim().to_string();
        let opt = (!title.is_empty()).then_some(title);
        let _ = self.facade.dispatch(AppIntent::RenameSession { session_id: sid, title: opt });
        self.show_toast("세션 이름이 변경되었습니다", cx);
    }

    fn subtask_rows_mut(&mut self, target: SubtaskEditorTarget) -> &mut Vec<SubtaskDraftRow> {
        match target {
            SubtaskEditorTarget::HireModal => &mut self.hire_subtasks,
            SubtaskEditorTarget::OfficeSchedule => &mut self.office_ui.schedule_subtasks,
        }
    }

    pub(crate) fn avatar_picker(
        &self,
        target: SubtaskEditorTarget,
        selected_key: &str,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_secondary)
                    .child("직원 캐릭터 (아이콘 아바타)"),
            )
            .child(div().flex().flex_wrap().gap_1p5().children(avatars::EMPLOYEE_AVATAR_PRESETS.iter().map(
                |&(key, label)| {
                    let active = selected_key == key;
                    let key_owned = key.to_string();
                    div()
                        .id(SharedString::from(format!("{id_prefix}-{key}")))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_1()
                        .rounded(px(RADIUS_INPUT_MD))
                        .border_1()
                        .border_color(if active { t.border_focus } else { t.border_subtle })
                        .bg(if active { t.surface_strong } else { t.surface_panel })
                        .cursor_pointer()
                        .hover(|s| s.bg(t.surface_strong))
                        .child(avatars::pixel_employee_avatar(key, false, false, 28.0, &t))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(if active { t.text_accent } else { t.text_primary })
                                .child(label),
                        )
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match target {
                                SubtaskEditorTarget::HireModal => this.hire_avatar_key = key_owned.clone(),
                                SubtaskEditorTarget::OfficeSchedule => {
                                    this.office_ui.schedule_avatar_key = key_owned.clone();
                                }
                            }
                            cx.notify();
                        }))
                },
            )))
            .into_any_element()
    }

    pub(crate) fn subtask_list_editor(
        &self,
        target: SubtaskEditorTarget,
        rows: &[SubtaskDraftRow],
        id_prefix: &'static str,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let total = rows.len();
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_secondary)
                            .child(format!("순차 하위 작업 목록 ({total}단계)")),
                    )
                    .child(self.btn_secondary(
                        compact,
                        SharedString::from(format!("{id_prefix}-add-step")),
                        "단계 추가",
                        cx,
                        move |this, window, cx| {
                            let next_idx = this.subtask_rows_mut(target).len();
                            let new_row = new_subtask_row(None, next_idx, cx);
                            let focus = new_row.title.read(cx).focus_handle(cx);
                            this.subtask_rows_mut(target).push(new_row);
                            window.focus(&focus, cx);
                            cx.notify();
                        },
                    )),
            )
            .when(rows.is_empty(), |col| {
                col.child(
                    div()
                        .p_2p5()
                        .rounded(px(RADIUS_INPUT_MD))
                        .border_1()
                        .border_color(t.border_subtle)
                        .bg(t.surface_panel)
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("등록된 하위 작업이 없습니다. '단계 추가'로 순차 작업(1 -> 2 -> ...)을 추가하세요."),
                )
            })
            .children(rows.iter().enumerate().map(|(idx, row)| {
                let office = self.facade.office();
                let room_names: HashMap<&str, &str> =
                    office.rooms.iter().map(|r| (r.id.as_str(), r.name.as_str())).collect();
                let assignee_options: Vec<(String, String)> = office
                    .schedules
                    .iter()
                    .map(|emp| {
                        let room_label = room_names.get(emp.room_id.as_str()).copied().unwrap_or(&emp.room_id);
                        (emp.id.clone(), format!("[{room_label}] {}", emp.name))
                    })
                    .collect();
                let assigned_display = row.assignee_employee_id.as_deref().map(|eid| {
                    assignee_options
                        .iter()
                        .find(|(id, _)| id == eid)
                        .map(|(_, label)| label.clone())
                        .unwrap_or_else(|| eid.to_string())
                });
                div()
                    .id(SharedString::from(format!("{id_prefix}-row-{idx}")))
                    .w_full()
                    .min_w_0()
                    .p_2p5()
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_panel)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(RADIUS_PILL))
                                            .bg(t.surface_strong)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_accent)
                                            .child(format!("{}단계", idx + 1)),
                                    )
                                    .when_some(assigned_display, |d, emp_label| {
                                        d.child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(RADIUS_PILL))
                                                .bg(t.surface_canvas)
                                                .text_xs()
                                                .text_color(t.text_accent)
                                                .child(format!("바통 터치: {emp_label}")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(idx > 0, |actions| {
                                        actions.child(self.btn_secondary(
                                            compact,
                                            SharedString::from(format!("{id_prefix}-up-{idx}")),
                                            "위로",
                                            cx,
                                            move |this, _, cx| {
                                                let list = this.subtask_rows_mut(target);
                                                if idx > 0 && idx < list.len() {
                                                    list.swap(idx, idx - 1);
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                    })
                                    .when(idx + 1 < total, |actions| {
                                        actions.child(self.btn_secondary(
                                            compact,
                                            SharedString::from(format!("{id_prefix}-down-{idx}")),
                                            "아래로",
                                            cx,
                                            move |this, _, cx| {
                                                let list = this.subtask_rows_mut(target);
                                                if idx + 1 < list.len() {
                                                    list.swap(idx, idx + 1);
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                    })
                                    .child(self.btn_secondary(
                                        compact,
                                        SharedString::from(format!("{id_prefix}-del-{idx}")),
                                        "삭제",
                                        cx,
                                        move |this, _, cx| {
                                            let list = this.subtask_rows_mut(target);
                                            if idx < list.len() {
                                                list.remove(idx);
                                                cx.notify();
                                            }
                                        },
                                    )),
                            ),
                    )
                    .when(!assignee_options.is_empty(), |card| {
                        card.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child("이 단계 담당 직원 (선택 시 해당 직원 매뉴얼·팀 가이드로 바통 터치)"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(self.chip(
                                            compact,
                                            format!("{id_prefix}-assignee-{idx}-self"),
                                            "본인 (기본)",
                                            row.assignee_employee_id.is_none(),
                                            cx,
                                            move |this, _, cx| {
                                                if let Some(r) = this.subtask_rows_mut(target).get_mut(idx) {
                                                    r.assignee_employee_id = None;
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .children(assignee_options.into_iter().map(|(emp_id, emp_label)| {
                                            let active = row.assignee_employee_id.as_deref() == Some(emp_id.as_str());
                                            let eid_click = emp_id.clone();
                                            self.chip(
                                                compact,
                                                format!("{id_prefix}-assignee-{idx}-{emp_id}"),
                                                &emp_label,
                                                active,
                                                cx,
                                                move |this, _, cx| {
                                                    if let Some(r) = this.subtask_rows_mut(target).get_mut(idx) {
                                                        r.assignee_employee_id = Some(eid_click.clone());
                                                        cx.notify();
                                                    }
                                                },
                                            )
                                        })),
                                ),
                        )
                    })
                    .child(self.field(&row.title, window, cx))
                    .child(self.multiline_field(
                        SharedString::from(format!("{id_prefix}-prompt-{idx}")),
                        &row.prompt,
                        window,
                        cx,
                    ))
            }))
            .into_any_element()
    }

    fn sync_employee_draft_into_hire_modal(&mut self, snap: &AppSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_hire_modal || self.hire_draft_applied {
            return;
        }
        let Some(draft) = snap.employee_draft.as_ref() else {
            return;
        };
        if draft.loading {
            return;
        }
        let suggested_name = draft.suggested_name.clone();
        let summary_prompt = draft.summary_prompt.clone();
        self.hire_name_input.update(cx, |inp, cx| inp.set_text(&suggested_name, window, cx));
        self.hire_manual_input.update(cx, |inp, cx| inp.set_text(&summary_prompt, window, cx));
        let mut rows: Vec<SubtaskDraftRow> =
            draft.subtasks.iter().enumerate().map(|(i, s)| new_subtask_row(Some(s), i, cx)).collect();
        if rows.is_empty() && !summary_prompt.trim().is_empty() {
            let fallback = EmployeeSubtaskWire {
                id: "step-1".into(),
                title: if suggested_name.trim().is_empty() {
                    "대화 기반 업무 수행".into()
                } else {
                    suggested_name.clone()
                },
                prompt: summary_prompt,
                ..Default::default()
            };
            rows.push(new_subtask_row(Some(&fallback), 0, cx));
        }
        self.hire_subtasks = rows;
        if draft.error.is_some() {
            self.hire_error = draft.error.clone();
        }
        self.hire_draft_applied = true;
    }

    fn open_hire_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = self.facade.snapshot();
        let Some(active) = snap.active_session.as_ref() else {
            self.show_toast("먼저 대화를 선택해 주세요", cx);
            return;
        };
        let suggested_fallback = active.summary.title.as_deref().unwrap_or("새 AI 직원").to_string();
        self.hire_name_input.update(cx, |inp, cx| inp.set_text(&suggested_fallback, window, cx));
        self.hire_manual_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        self.hire_cron_input.update(cx, |inp, cx| inp.set_text("0 9 * * *", window, cx));
        if self.hire_room_id.as_deref().is_none_or(|rid| !snap.office.rooms.iter().any(|r| r.id == rid)) {
            self.hire_room_id = snap.office.rooms.first().map(|r| r.id.clone());
        }
        self.hire_scheduled = false;
        self.hire_favorite = true;
        self.hire_avatar_key = default_employee_avatar_key();
        self.hire_subtasks.clear();
        self.hire_draft_applied = false;
        self.hire_error = None;
        self.show_hire_modal = true;
        self.open_select = None;
        self.show_favorites_tray = false;
        native_ios_input::hide();
        if snap.office.rooms.is_empty() && self.facade.can_read_office() {
            let _ = self.facade.dispatch(AppIntent::RefreshOffice);
        }
        if let Err(err) =
            self.facade.dispatch(AppIntent::RequestEmployeeDraftFromChat { session_id: active.summary.id })
        {
            self.hire_error = Some(localize_error_message(&err.to_string()));
        }
        window.focus(&self.hire_name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn submit_hire_employee(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = self.facade.snapshot();
        let room_id =
            self.hire_room_id.clone().or_else(|| snap.office.rooms.first().map(|r| r.id.clone())).unwrap_or_default();
        let room_name = snap.office.rooms.iter().find(|r| r.id == room_id).map(|r| r.name.clone()).unwrap_or_default();
        let employee_name = self.hire_name_input.read(cx).text().to_string();
        let mut manual_prompt = self.hire_manual_input.read(cx).text().to_string();
        let subtasks = collect_subtask_wires(&self.hire_subtasks, cx);
        if manual_prompt.trim().is_empty() && !subtasks.is_empty() {
            manual_prompt = subtasks
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}. {}", i + 1, s.title))
                .collect::<Vec<_>>()
                .join("\n");
        }
        let cron_expr = self.hire_cron_input.read(cx).text().to_string();
        let run_on_schedule = self.hire_scheduled;
        let favorite = self.hire_favorite;
        let avatar_key = Some(self.hire_avatar_key.clone());

        match self.facade.dispatch(AppIntent::HireEmployeeFromChat {
            room_id,
            room_name: room_name.clone(),
            employee_name: employee_name.clone(),
            manual_prompt,
            cron_expr,
            run_on_schedule,
            favorite,
            avatar_key,
            subtasks,
        }) {
            Ok(_) => {
                let _ = self.facade.dispatch(AppIntent::ClearEmployeeDraft);
                self.show_hire_modal = false;
                self.hire_draft_applied = false;
                self.hire_subtasks.clear();
                self.hire_error = None;
                self.hire_name_input.update(cx, |inp, cx| inp.set_text("", window, cx));
                self.hire_manual_input.update(cx, |inp, cx| inp.set_text("", window, cx));
                let target_team = if room_name.is_empty() { "AI 사무실".to_string() } else { room_name };
                let fav_note = if favorite { " (채팅 즐겨찾기 즉시 호출 등록)" } else { "" };
                self.show_toast(
                    format!("'{}' 직원을 {}에 고용했습니다{fav_note}", employee_name.trim(), target_team),
                    cx,
                );
            }
            Err(err) => {
                self.hire_error = Some(localize_error_message(&err.to_string()));
                cx.notify();
            }
        }
    }

    fn hire_employee_modal(
        &self,
        compact: bool,
        snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let current_room_id = self.hire_room_id.as_deref().or_else(|| snap.office.rooms.first().map(|r| r.id.as_str()));
        let cron_presets = [("매일 오전 9시", "0 9 * * *"), ("매주 월 오전 9시", "0 9 * * 1"), ("매시간", "0 * * * *")];
        let current_cron = self.hire_cron_input.read(cx).text().trim().to_string();
        let is_compressing = snap.employee_draft.as_ref().is_some_and(|d| d.loading);

        deferred(
            div()
                .id("hire-employee-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.45))
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("hire-employee-modal")
                        .w_full()
                        .max_w(px(620.))
                        .max_h(relative(0.9))
                        .overflow_y_scroll()
                        .p_4()
                        .rounded(px(RADIUS_CARD_XL))
                        .border_1()
                        .border_color(t.border_strong)
                        .bg(t.surface_elevated)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(avatars::pixel_employee_avatar(
                                            &self.hire_avatar_key,
                                            false,
                                            false,
                                            30.0,
                                            &t,
                                        ))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child("현재 대화를 압축해 AI 직원 고용"),
                                        ),
                                )
                                .child(self.btn_secondary(
                                    compact,
                                    "hire-modal-close",
                                    "닫기",
                                    cx,
                                    |this, _, cx| {
                                        this.show_hire_modal = false;
                                        this.hire_error = None;
                                        this.hire_draft_applied = false;
                                        let _ = this.facade.dispatch(AppIntent::ClearEmployeeDraft);
                                        cx.notify();
                                    },
                                )),
                        )
                        .child(
                            div().text_xs().text_color(t.text_secondary).child(if is_compressing {
                                "현재 대화를 압축해 순차 하위 작업(1 -> 2 -> ...)을 생성하고 있습니다..."
                            } else {
                                "현재 대화의 핵심 요구사항·톤·수정사항을 순차 하위 작업 리스트로 정리했습니다. 단계 편집 후 직원을 저장하세요."
                            }),
                        )
                        .when(is_compressing, |col| {
                            col.child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(RADIUS_INPUT_MD))
                                    .border_1()
                                    .border_color(t.border_focus)
                                    .bg(t.surface_panel)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(t.text_accent)
                                    .child(lucide_icon(LucideIcon::Activity, 14.0, t.text_accent))
                                    .child("대화 내용을 순차 하위 작업으로 압축 중..."),
                            )
                        })
                        .child(self.avatar_picker(SubtaskEditorTarget::HireModal, &self.hire_avatar_key, "hire-avatar", cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .child("소속 팀 (AI 사무실 방)"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .when(snap.office.rooms.is_empty(), |row| {
                                            row.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_muted)
                                                    .child("등록된 팀 방이 없습니다."),
                                            )
                                        })
                                        .children(snap.office.rooms.iter().map(|room| {
                                            let active = current_room_id == Some(room.id.as_str());
                                            let rid = room.id.clone();
                                            self.chip(
                                                compact,
                                                format!("hire-room-{}", room.id),
                                                &room.name,
                                                active,
                                                cx,
                                                move |this, _, cx| {
                                                    this.hire_room_id = Some(rid.clone());
                                                    cx.notify();
                                                },
                                            )
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .child("직원 이름"),
                                )
                                .child(self.field(&self.hire_name_input, window, cx)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .child("실행 방식"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1p5()
                                        .child(self.chip(
                                            compact,
                                            "hire-mode-ondemand",
                                            "수시 호출용",
                                            !self.hire_scheduled,
                                            cx,
                                            |this, _, cx| {
                                                this.hire_scheduled = false;
                                                cx.notify();
                                            },
                                        ))
                                        .child(self.chip(
                                            compact,
                                            "hire-mode-scheduled",
                                            "정기 스케줄용",
                                            self.hire_scheduled,
                                            cx,
                                            |this, _, cx| {
                                                this.hire_scheduled = true;
                                                cx.notify();
                                            },
                                        ))
                                        .child(self.chip(
                                            compact,
                                            "hire-favorite-toggle",
                                            if self.hire_favorite {
                                                "자주 쓰는 직원 (채팅 즉시 호출)"
                                            } else {
                                                "자주 쓰는 직원 해제"
                                            },
                                            self.hire_favorite,
                                            cx,
                                            |this, _, cx| {
                                                this.hire_favorite = !this.hire_favorite;
                                                cx.notify();
                                            },
                                        )),
                                )
                                .when(self.hire_scheduled, |col| {
                                    col.child(div().flex().flex_wrap().gap_1p5().children(cron_presets.into_iter().map(
                                        |(label, expr)| {
                                            let active = current_cron == expr;
                                            let expr_owned = expr.to_string();
                                            self.chip(
                                                compact,
                                                format!("hire-cron-{label}"),
                                                label,
                                                active,
                                                cx,
                                                move |this, window, cx| {
                                                    this.hire_cron_input
                                                        .update(cx, |inp, cx| inp.set_text(&expr_owned, window, cx));
                                                    cx.notify();
                                                },
                                            )
                                        },
                                    )))
                                    .child(self.field(&self.hire_cron_input, window, cx))
                                }),
                        )
                        .child(self.subtask_list_editor(
                            SubtaskEditorTarget::HireModal,
                            &self.hire_subtasks,
                            "hire-subtasks",
                            compact,
                            window,
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .child("공통 요약 지침 (전체 매뉴얼)"),
                                )
                                .child(self.multiline_field(
                                    "hire-manual-scroll",
                                    &self.hire_manual_input,
                                    window,
                                    cx,
                                )),
                        )
                        .when_some(self.hire_error.clone(), |d, err| {
                            d.child(div().text_xs().text_color(t.text_danger).child(err))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .child(self.btn_secondary(
                                    compact,
                                    "hire-modal-cancel",
                                    "취소",
                                    cx,
                                    |this, _, cx| {
                                        this.show_hire_modal = false;
                                        this.hire_error = None;
                                        this.hire_draft_applied = false;
                                        let _ = this.facade.dispatch(AppIntent::ClearEmployeeDraft);
                                        cx.notify();
                                    },
                                ))
                                .child(self.btn_primary(
                                    compact,
                                    "hire-modal-submit",
                                    "직원 저장",
                                    cx,
                                    |this, window, cx| this.submit_hire_employee(window, cx),
                                )),
                        ),
                ),
        )
        .with_priority(35)
        .into_any_element()
    }

    fn save_composer_as_favorite(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "ios")]
        let body = native_ios_input::get_text();
        #[cfg(not(target_os = "ios"))]
        let body = self.composer.read(cx).text().to_string();
        let mode = SessionMode::Orchestration;
        match self.facade.dispatch(AppIntent::SavePromptFavorite {
            id: None,
            label: String::new(),
            body,
            mode,
            pinned: true,
        }) {
            Ok(_) => {
                self.facade.set_last_error(None);
                self.show_toast("즐겨찾기에 저장됨", cx);
            }
            Err(FacadeError::EmptyMessage) => {
                self.facade.set_last_error(Some("저장할 프롬프트를 먼저 입력창에 작성하세요".into()));
                cx.notify();
            }
            Err(FacadeError::SecretInFavoriteForbidden) => {
                self.facade.set_last_error(Some(
                    "보안 정책(POL-UI-03): API 키·토큰·비밀번호가 포함된 문구는 즐겨찾기에 저장할 수 없습니다".into(),
                ));
                cx.notify();
            }
            Err(e) => {
                self.facade.set_last_error(Some(localize_error_message(&e.to_string())));
                cx.notify();
            }
        }
    }

    fn add_favorite_from_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.fav_label_input.read(cx).text().to_string();
        let body = self.fav_body_input.read(cx).text().to_string();
        match self.facade.dispatch(AppIntent::SavePromptFavorite {
            id: None,
            label,
            body,
            mode: SessionMode::Orchestration,
            pinned: true,
        }) {
            Ok(_) => {
                self.favorite_error = None;
                self.fav_label_input.update(cx, |i, cx| i.set_text("", window, cx));
                self.fav_body_input.update(cx, |i, cx| i.set_text("", window, cx));
                self.show_toast("즐겨찾기에 저장됨", cx);
            }
            Err(FacadeError::EmptyMessage) => {
                self.favorite_error = Some("저장할 프롬프트 본문을 입력하세요.".into());
                cx.notify();
            }
            Err(FacadeError::SecretInFavoriteForbidden) => {
                self.favorite_error = Some(
                    "보안 정책(POL-UI-03): sk-ant-, Bearer 토큰, password= 등 비밀 문자열은 저장할 수 없습니다.".into(),
                );
                cx.notify();
            }
            Err(e) => {
                self.favorite_error = Some(localize_error_message(&e.to_string()));
                cx.notify();
            }
        }
    }

    fn insert_into_composer(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "ios")]
        {
            let _ = window;
            native_ios_input::set_text(body);
        }
        #[cfg(not(target_os = "ios"))]
        self.composer.update(cx, |c, cx| c.set_text(body, window, cx));
        self.show_favorites_tray = false;
        if self.view == View::Settings {
            self.view = View::Chat;
            let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
        }
        #[cfg(not(target_os = "ios"))]
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
        self.show_toast("입력창에 삽입됨 (확인 후 전송하세요)", cx);
    }

    fn send_prompt_text(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some((schedule_id, emp_name)) = self.selected_employee_target.take() {
            self.show_favorites_tray = false;
            self.open_select = None;
            let extra = (!text.trim().is_empty()).then(|| text.trim().to_string());
            if let Err(err) = self.facade.dispatch(AppIntent::RunOfficeScheduleWithPrompt {
                schedule_id,
                extra_prompt: extra,
                session_id: self.facade.selected_session(),
            }) {
                self.show_toast(localize_error_message(&err.to_string()), cx);
            } else {
                self.show_toast(format!("'{emp_name}' 직원이 작업을 시작했습니다"), cx);
            }
            cx.notify();
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        self.show_favorites_tray = false;
        self.open_select = None;
        self.auto_follow_bottom = true;
        if let Some(sid) = self.facade.selected_session() {
            // Internally auto-assign whether this turn is a task or general conversation; never block sending.
            let active_mode = self.facade.session_mode(sid);
            if active_mode == SessionMode::Orchestration {
                let assigned = auto_assign_session_mode(&text);
                let _ = self.facade.dispatch(AppIntent::SetSessionMode { session_id: sid, mode: assigned });
            }
            self.last_sent_prompt = Some(text.clone());
            self.facade.set_last_error(None);
            let _ = self.facade.dispatch(AppIntent::SendMessage { text });
        } else {
            let (agent, profile_id, model, workspace) = self.resolve_draft_session_config(cx);
            let assigned = auto_assign_session_mode(&text);
            match self.facade.dispatch(AppIntent::CreateSessionAndSend {
                agent,
                profile_id,
                model,
                workspace,
                mode: assigned,
                text: text.clone(),
            }) {
                Ok(_) => {
                    self.last_sent_prompt = Some(text);
                    self.facade.set_last_error(None);
                    self.expanded_chat_prompts.clear();
                    self.view = View::Chat;
                    let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                    if self.was_compact {
                        self.aside_open = false;
                    }
                }
                Err(FacadeError::SessionCreationPending) => {
                    self.show_toast("새 세션을 생성하는 중입니다...", cx);
                    return;
                }
                Err(e) => {
                    self.facade.set_last_error(Some(localize_error_message(&e.to_string())));
                    return cx.notify();
                }
            }
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn upload_and_attach_remote_file(&mut self, local_path: PathBuf, cx: &mut Context<Self>) {
        let target_session = self.facade.selected_session();
        let display_name = display_attachment_name(&local_path);
        self.pending_uploads += 1;
        self.show_toast(format!("업로드 중: {display_name}..."), cx);
        let rx = self.facade.start_media_upload(local_path, true);
        cx.spawn(async move |this, cx| {
            let res = match rx.await {
                Ok(r) => r,
                Err(_) => Err("업로드 작업이 예기치 않게 중단되었습니다".into()),
            };
            let _ = this.update(cx, |app, cx| {
                app.pending_uploads = app.pending_uploads.saturating_sub(1);
                match res {
                    Ok(uploaded) => {
                        if app.facade.selected_session() == target_session {
                            let remote = PathBuf::from(uploaded.file_path);
                            if !app.attached_files.contains(&remote) {
                                app.attached_files.push(remote);
                            }
                            app.show_toast(format!("업로드 완료: {display_name}"), cx);
                        } else {
                            app.show_toast(
                                format!("업로드 완료됨 ({display_name}) — 세션이 전환되어 자동 첨부되지 않았습니다"),
                                cx,
                            );
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        app.show_toast(format!("업로드 실패: {err}"), cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "ios")]
        {
            native_ios_input::blur();
            if !native_ios_picker::present_media_picker() {
                self.show_toast("사진·동영상 선택창을 열지 못했습니다", cx);
            }
        }
        #[cfg(not(target_os = "ios"))]
        {
            let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("첨부할 이미지·영상 선택".into()),
            });
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(Some(paths))) = rx.await {
                    let _ = this.update(cx, |app, cx| {
                        let mut added = 0usize;
                        for path in paths {
                            if !app.attached_files.contains(&path) {
                                app.attached_files.push(path);
                                added += 1;
                            }
                        }
                        if added > 0 {
                            app.show_toast(format!("파일 {added}개 첨부됨"), cx);
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "ios")]
        let draft = native_ios_input::get_text();
        #[cfg(not(target_os = "ios"))]
        let draft = self.composer.read(cx).text().to_string();
        if draft.trim().is_empty() && self.attached_files.is_empty() {
            return;
        }
        if self.facade.selected_session().is_none() {
            if !self.facade.snapshot().connected {
                self.facade.set_last_error(Some("호스트에 연결되지 않았습니다".into()));
                return cx.notify();
            }
            if self.facade.is_creating_session() {
                self.show_toast("새 세션을 생성하는 중입니다...", cx);
                return;
            }
        }
        if self.pending_uploads > 0 {
            self.show_toast("파일 업로드가 완료된 뒤 전송해 주세요", cx);
            return;
        }
        let mut sanitized_attachments = Vec::with_capacity(self.attached_files.len());
        for p in &self.attached_files {
            match pao_client::media_upload::sanitize_attachment_path(p) {
                Ok(safe) => sanitized_attachments.push(safe),
                Err(e) => {
                    self.show_toast(format!("첨부 파일 경로 오류: {e}"), cx);
                    return;
                }
            }
        }
        #[cfg(target_os = "ios")]
        let raw_text = {
            let _ = window;
            native_ios_input::take_text()
        };
        #[cfg(not(target_os = "ios"))]
        let raw_text = self.composer.update(cx, |c, cx| c.take(window, cx));
        self.attached_files.clear();
        let text = if sanitized_attachments.is_empty() {
            raw_text
        } else {
            let mut header = String::from("[첨부 파일]\n");
            for safe_path in &sanitized_attachments {
                header.push_str("- ");
                header.push_str(safe_path);
                header.push('\n');
            }
            if raw_text.trim().is_empty() {
                header.push_str("\n위 첨부 파일을 확인하고 처리해 주세요.");
            } else {
                header.push('\n');
                header.push_str(&raw_text);
            }
            header
        };
        self.send_prompt_text(text, cx);
    }

    fn respond(&mut self, req: &ApprovalRequest, response: ApprovalResponse) {
        if !self.facade.snapshot().connected {
            return;
        }
        let _ = self.facade.dispatch(AppIntent::RespondApproval {
            approval_id: req.approval_id,
            action_hash: req.action_hash.clone(),
            response,
        });
    }

    fn open_admin(&mut self, tab: AdminTab, cx: &mut Context<Self>) {
        self.view = View::Admin;
        self.admin_tab = tab;
        self.open_select = None;
        self.facade.set_admin_error(None);
        let _ = self.facade.dispatch(AppIntent::SelectSection(AppSection::Admin));
        match tab {
            AdminTab::Providers => {
                if !self.facade.providers_loading() {
                    let _ = self.facade.dispatch(AppIntent::RefreshProviderQuotas);
                }
            }
            AdminTab::Devices => {
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Devices));
            }
            AdminTab::Accounts => {
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Accounts));
            }
            AdminTab::Skills => {
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Skills));
            }
            AdminTab::Stats => {
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Stats));
            }
            AdminTab::Workflows | AdminTab::Audit => {}
        }
        cx.notify();
    }

    fn connect_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let already_attached = self.facade.has_transport();
        let Some(mut text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            let msg = "클립보드가 비어 있습니다".to_string();
            self.onboarding_error = Some(msg.clone());
            if already_attached {
                self.facade.set_last_error(Some(msg));
            }
            return cx.notify();
        };
        let result = match &self.connector {
            Some(connect) => connect(text.trim()),
            None => Err("this build cannot pair".into()),
        };
        pao_client::zeroize_string(&mut text);
        match result {
            Ok((conn, events)) => {
                self.onboarding_error = None;
                self.facade.set_last_error(None);
                self.attach(conn, events, cx);
                if already_attached {
                    self.show_toast("새 초대 코드로 재연결 시도 중...", cx);
                }
            }
            Err(e) => {
                let msg = format!("초대를 읽을 수 없습니다: {}", localize_error_message(&e));
                self.onboarding_error = Some(msg.clone());
                if already_attached {
                    self.facade.set_last_error(Some(msg));
                }
            }
        }
        cx.notify();
    }

    fn save_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.account_form else { return };
        let v = |name: &str| {
            form.fields
                .iter()
                .find(|(l, _)| *l == name)
                .map(|(_, i)| i.read(cx).text().trim().to_string())
                .unwrap_or_default()
        };
        let origins: Vec<String> =
            v(F_ORIGIN).split([',', ' ']).filter(|s| !s.is_empty()).map(pao_client::normalize_origin_input).collect();
        let account = AccountInfo {
            id: v(F_ID),
            service: v(F_SERVICE),
            alias: v(F_ALIAS),
            purpose: v(F_PURPOSE),
            allowed_origins: origins,
        };
        let mut password = v(F_PASSWORD);
        if account.id.is_empty() || account.allowed_origins.is_empty() || (!form.editing && password.is_empty()) {
            pao_client::zeroize_string(&mut password);
            self.facade.set_admin_error(Some("ID, 사이트 주소, 비밀번호(새 계정)는 꼭 필요합니다".into()));
            return cx.notify();
        }
        let username = v(F_USERNAME);
        // Clear the password field right away; nothing keeps it in the UI.
        if let Some((_, input)) = form.fields.iter().find(|(l, _)| *l == F_PASSWORD) {
            input.update(cx, |i, cx| i.set_text("", window, cx));
        }
        let password_opt = if password.is_empty() {
            pao_client::zeroize_string(&mut password);
            None
        } else {
            Some(password)
        };
        let _ = self.facade.dispatch(AppIntent::SaveAccount { account, username, password: password_opt });
        self.account_form = None;
        cx.notify();
    }

    // ------------------------------------------------------------ Coinbase semantic widgets

    fn copy_button(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        text: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3())
            .when(!compact, |d| d.px_2().py_1())
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(t.border_subtle)
            .bg(t.surface_strong)
            .text_xs()
            .text_color(t.text_muted)
            .cursor_pointer()
            .hover(move |s| s.border_color(t.border_focus).text_color(t.text_accent))
            .active(|s| s.opacity(0.72))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                this.show_toast("복사됨", cx);
            }))
            .child("복사")
    }

    /// Two-step inline destructive confirmation control (`UX-A05`, Apple HIG Alerts/GenAI).
    #[allow(clippy::too_many_arguments)]
    fn confirm_danger_btn(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        confirm_label: &str,
        action: ConfirmAction,
        cx: &mut Context<Self>,
        on_confirm: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let id = id.into();
        if self.pending_confirm.as_ref() == Some(&action) {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(self.btn_danger_outline(
                    compact,
                    format!("{id}-ok"),
                    confirm_label,
                    cx,
                    move |this, window, cx| {
                        this.pending_confirm = None;
                        on_confirm(this, window, cx);
                    },
                ))
                .child(self.btn_secondary(compact, format!("{id}-cancel"), "취소", cx, |this, _, cx| {
                    this.pending_confirm = None;
                    cx.notify();
                }))
                .into_any_element()
        } else {
            self.btn_danger_outline(compact, id, label, cx, move |this, _, cx| {
                this.pending_confirm = Some(action.clone());
                cx.notify();
            })
            .into_any_element()
        }
    }

    /// Signature Coinbase Blue pill CTA (`accent_primary` + `RADIUS_PILL`).
    fn btn_primary(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .px_4()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
            .when(!compact, |d| d.py_1())
            .rounded(px(RADIUS_PILL))
            .bg(t.accent_primary)
            .text_color(t.text_inverse)
            .font_weight(FontWeight::SEMIBOLD)
            .text_sm()
            .cursor_pointer()
            .hover(move |s| s.bg(t.accent_active))
            .active(|s| s.opacity(0.75))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    /// Neutral secondary pill (`button-secondary-light` / `button-secondary-dark`).
    fn btn_secondary(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .px_3()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
            .when(!compact, |d| d.py_1())
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(t.border_subtle)
            .bg(t.surface_strong)
            .text_color(t.text_primary)
            .font_weight(FontWeight::MEDIUM)
            .text_sm()
            .cursor_pointer()
            .hover(move |s| s.border_color(t.border_strong))
            .active(|s| s.opacity(0.72))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    /// Destructive/reject outline pill (`border_strong` + `text_danger` text; never red fill).
    fn btn_danger_outline(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .px_3()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
            .when(!compact, |d| d.py_1())
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_elevated)
            .text_color(t.text_danger)
            .font_weight(FontWeight::SEMIBOLD)
            .text_sm()
            .cursor_pointer()
            .hover(move |s| s.border_color(t.text_danger))
            .active(|s| s.opacity(0.72))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    /// Single selectable row inside an open select-box dropdown list.
    fn select_option(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        selected: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_shrink_0()
            .w_full()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
            .when(!compact, |d| d.py_1p5())
            .rounded(px(RADIUS_INPUT_MD))
            .bg(if selected { t.surface_strong } else { t.surface_elevated })
            .text_sm()
            .text_color(if selected { t.text_accent } else { t.text_primary })
            .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
            .cursor_pointer()
            .hover(move |s| s.bg(t.surface_strong))
            .active(|s| s.opacity(0.75))
            .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
            .when(selected, |d| d.child(div().flex_none().text_xs().text_color(t.text_accent).child("선택됨")))
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    /// Status alert pill with a semantic dot indicator and neutral surface (never status-filled).
    fn btn_status_pill(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        dot_color: Hsla,
        label: &str,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
            .when(!compact, |d| d.py_1())
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_elevated)
            .text_color(t.text_primary)
            .font_weight(FontWeight::MEDIUM)
            .text_sm()
            .cursor_pointer()
            .hover(move |s| s.border_color(t.border_focus))
            .active(|s| s.opacity(0.72))
            .child(div().size_2().flex_none().rounded_full().bg(dot_color))
            .child(div().min_w_0().truncate().child(label.to_string()))
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    fn chip(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        active: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3().py_2())
            .when(!compact, |d| d.px_3().py_1())
            .rounded(px(RADIUS_PILL))
            .text_sm()
            .cursor_pointer()
            .border_1()
            .border_color(if active { t.border_focus } else { t.border_strong })
            .bg(if active { t.surface_strong } else { t.surface_elevated })
            .text_color(if active { t.text_accent } else { t.text_primary })
            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
            .hover(move |s| s.border_color(t.border_focus))
            .active(|s| s.opacity(0.72))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    /// Reusable floating dropdown select control for any selection group with 3+ options (`UX-A04`).
    /// Renders options in a deferred absolute popover so opening never shifts surrounding layout,
    /// closes on outside click/tap, scrolls cleanly on small viewports, and enters with an iOS spring.
    #[allow(clippy::too_many_arguments)]
    fn select_dropdown<T: Clone + 'static>(
        &self,
        compact: bool,
        key: &'static str,
        prefix_label: &str,
        current_label: &str,
        options: Vec<(String, bool, T)>,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        let t = self.theme;
        let is_open = self.open_select == Some(key);
        let trigger_text = if prefix_label.is_empty() {
            current_label.to_string()
        } else {
            format!("{prefix_label}: {current_label}")
        };
        div()
            .relative()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .id(SharedString::from(format!("select-{key}")))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
                    .when(!compact, |d| d.py_1())
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(if is_open { t.border_focus } else { t.border_strong })
                    .bg(t.surface_elevated)
                    .text_sm()
                    .text_color(t.text_primary)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(t.border_focus))
                    .active(|s| s.opacity(0.78))
                    .child(div().flex_1().min_w_0().truncate().child(trigger_text))
                    .child(lucide_icon(
                        if is_open { LucideIcon::ChevronUp } else { LucideIcon::ChevronDown },
                        14.0,
                        t.text_secondary,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_select = if this.open_select == Some(key) { None } else { Some(key) };
                        cx.notify();
                    })),
            )
            .when(is_open, |d| {
                let menu = div()
                    .id(SharedString::from(format!("select-menu-{key}")))
                    .w_full()
                    .min_w(px(180.))
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .p_1()
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .shadow_md()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                        if this.open_select == Some(key) {
                            this.open_select = None;
                            cx.notify();
                        }
                    }))
                    .children(options.into_iter().enumerate().map(|(idx, (opt_label, active, val))| {
                        let cb = on_select.clone();
                        div()
                            .id(SharedString::from(format!("select-{key}-opt-{idx}")))
                            .flex_shrink_0()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .when(compact, |el| el.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
                            .when(!compact, |el| el.py_1())
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(if active { t.surface_strong } else { t.surface_elevated })
                            .text_sm()
                            .text_color(if active { t.text_accent } else { t.text_primary })
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_strong))
                            .active(|s| s.opacity(0.75))
                            .child(div().flex_1().min_w_0().truncate().child(opt_label))
                            .when(active, |el| el.child(div().text_xs().text_color(t.text_accent).child("선택됨")))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_select = None;
                                cb(this, val.clone(), window, cx);
                            }))
                    }))
                    .with_spring(
                        SharedString::from(format!("select-spring-{key}")),
                        motion::spring_popover(),
                        |el, v| {
                            let op = v.clamp(0.0, 1.0);
                            el.opacity(op).mt(px(4.0 - (1.0 - op) * 6.0))
                        },
                    );
                d.child(deferred(div().absolute().top_full().left_0().right_0().child(menu)).with_priority(20))
            })
            .into_any_element()
    }

    fn offline_banner(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let can_re_pair = self.connector.is_some();
        div()
            .flex_none()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(t.border_strong)
            .bg(t.surface_panel)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size_2().flex_none().rounded_full().bg(t.status_warn).with_animation(
                        "offline-dot-pulse",
                        motion::reconnect_pulse(),
                        |el, d| el.opacity(d),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .text_color(t.text_primary)
                            .child("호스트와 재연결 중… (보낸 메시지는 중복 없이 자동 전달됩니다)"),
                    ),
            )
            .when(can_re_pair, |d| {
                d.child(self.btn_secondary(
                    compact,
                    "reconnect-paste-invite",
                    "초대 붙여넣기",
                    cx,
                    |this, _, cx| this.connect_from_clipboard(cx),
                ))
            })
    }

    fn in_app_alert_banner(&self, compact: bool, alert: &InAppAlertVm, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let accent = match alert.kind {
            SessionAlertKind::NeedsInput | SessionAlertKind::NeedsApproval => t.status_warn,
            SessionAlertKind::Completed => t.status_ok,
            SessionAlertKind::Failed => t.status_danger,
        };
        let sid = alert.session_id;
        let dismiss_id = alert.id.clone();
        let jump_dismiss_id = alert.id.clone();
        let is_dismissing = self.dismissing_alerts.contains(&alert.id);
        let anim_id = SharedString::from(format!("in-app-alert-anim-{}", alert.id));
        let card = div()
            .id(SharedString::from(format!("in-app-alert-{}", alert.id)))
            .w_full()
            .max_w(px(460.))
            .min_w_0()
            .overflow_hidden()
            .px_3p5()
            .py_2()
            .rounded(px(RADIUS_CARD_LG))
            .border_1()
            .border_color(accent)
            .bg(t.surface_elevated)
            .shadow_lg()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_none().child(lucide_icon(LucideIcon::Activity, 14.0, accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(accent)
                                    .child(alert.title.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(alert.message.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(self.btn_primary(
                        compact,
                        SharedString::from(format!("alert-open-{}", alert.id)),
                        "열기",
                        cx,
                        move |this, _, cx| {
                            let _ = this.facade.dispatch(AppIntent::SelectSession(sid));
                            let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                            this.dismissing_alerts.remove(&jump_dismiss_id);
                            this.alert_auto_dismiss_scheduled.remove(&jump_dismiss_id);
                            let _ = this.facade.dispatch(AppIntent::DismissAlertBanner { id: jump_dismiss_id.clone() });
                            this.view = View::Chat;
                            this.auto_follow_bottom = true;
                            cx.notify();
                        },
                    ))
                    .child(self.btn_secondary(
                        compact,
                        SharedString::from(format!("alert-dismiss-{}", alert.id)),
                        "닫기",
                        cx,
                        move |this, _, cx| {
                            this.dismissing_alerts.remove(&dismiss_id);
                            this.alert_auto_dismiss_scheduled.remove(&dismiss_id);
                            let _ = this.facade.dispatch(AppIntent::DismissAlertBanner { id: dismiss_id.clone() });
                            cx.notify();
                        },
                    )),
            );
        if is_dismissing {
            card.with_animation(SharedString::from(format!("{anim_id}-out")), motion::toast_slide_up(), |el, d| {
                let op = (1.0 - d).clamp(0.0, 1.0);
                el.opacity(op).mt(px(-28.0 * d))
            })
            .into_any_element()
        } else {
            card.with_spring(anim_id, motion::spring_toast(), |el, v| {
                let op = v.clamp(0.0, 1.0);
                el.opacity(op).mt(px(-28.0 * (1.0 - op)))
            })
            .into_any_element()
        }
    }

    fn toast_banner(&self, msg: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let seq = self.toast_seq;
        let card = div()
            .id(SharedString::from(format!("toast-banner-{seq}")))
            .flex()
            .items_center()
            .gap_2()
            .max_w(px(420.))
            .px_3p5()
            .py_2()
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_elevated)
            .shadow_lg()
            .text_xs()
            .text_color(t.text_primary)
            .cursor_pointer()
            .active(|s| s.opacity(0.78))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toast = None;
                this.toast_dismissing = false;
                cx.notify();
            }))
            .child(div().size_2().flex_none().rounded_full().bg(t.status_ok))
            .child(div().flex_1().min_w_0().child(msg.to_string()))
            .child(div().flex_none().text_color(t.text_secondary).child("닫기"));
        if self.toast_dismissing {
            card.with_animation(SharedString::from(format!("toast-exit-{seq}")), motion::toast_slide_up(), |el, d| {
                let op = (1.0 - d).clamp(0.0, 1.0);
                el.opacity(op).mt(px(-28.0 * d))
            })
            .into_any_element()
        } else {
            card.with_spring(SharedString::from(format!("toast-spring-{seq}")), motion::spring_toast(), |el, v| {
                let op = v.clamp(0.0, 1.0);
                el.opacity(op).mt(px(-28.0 * (1.0 - op)))
            })
            .into_any_element()
        }
    }

    fn read_only_owner_hint(&self) -> impl IntoElement {
        let t = self.theme;
        div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded(px(RADIUS_INPUT_MD))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_panel)
            .text_sm()
            .text_color(t.text_secondary)
            .child("기기·계정·스킬 추가 및 변경은 Mac 호스트에서만 가능합니다")
    }

    pub(crate) fn field(&self, input: &Entity<TextInput>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let sel_bg = t.selection_bg();
        input.update(cx, |inp, _| inp.set_theme_colors(t.accent_primary, sel_bg));
        let focused = input.read(cx).is_focused(window);
        div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_1()
            .rounded(px(RADIUS_INPUT_MD))
            .when(focused, |d| d.border_2().border_color(t.border_focus))
            .when(!focused, |d| d.border_1().border_color(t.border_strong))
            .bg(t.surface_canvas)
            .text_sm()
            .text_color(t.text_primary)
            .overflow_hidden()
            .child(input.clone())
    }

    pub(crate) fn multiline_field(
        &self,
        id: impl Into<SharedString>,
        input: &Entity<TextInput>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let sel_bg = t.selection_bg();
        input.update(cx, |inp, _| inp.set_theme_colors(t.accent_primary, sel_bg));
        let focused = input.read(cx).is_focused(window);
        div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded(px(RADIUS_INPUT_MD))
            .when(focused, |d| d.border_2().border_color(t.border_focus))
            .when(!focused, |d| d.border_1().border_color(t.border_strong))
            .bg(t.surface_canvas)
            .text_sm()
            .text_color(t.text_primary)
            .child(
                div()
                    .id(id.into())
                    .w_full()
                    .min_w_0()
                    .min_h(px(56.))
                    .child(input.clone()),
            )
    }

    // ------------------------------------------------------------ navigation & sidebar

    fn nav_pills(&self, compact: bool, id: &'static str, badge_count: usize, cx: &mut Context<Self>) -> AnyElement {
        let office_badge = self.facade.overview().office_pending_review_count as usize;
        let office_label =
            if office_badge > 0 { format!("AI 사무실 {office_badge}") } else { "AI 사무실".to_string() };
        let approvals_label =
            if badge_count > 0 { format!("승인함 {badge_count}") } else { "승인함".to_string() };
        let current_label = match self.view {
            View::Home => "홈".to_string(),
            View::Chat => "대화".to_string(),
            View::Office => office_label.clone(),
            View::Approvals => approvals_label.clone(),
            View::BrowserView => "브라우저 관전".to_string(),
            View::Artifacts => "결과물".to_string(),
            View::Admin => "AI 관리".to_string(),
            View::Settings => "내 설정".to_string(),
        };
        let options = vec![
            ("홈".to_string(), self.view == View::Home, View::Home),
            ("대화".to_string(), self.view == View::Chat, View::Chat),
            (office_label, self.view == View::Office, View::Office),
            (approvals_label, self.view == View::Approvals, View::Approvals),
            ("브라우저 관전".to_string(), self.view == View::BrowserView, View::BrowserView),
            ("결과물".to_string(), self.view == View::Artifacts, View::Artifacts),
            ("AI 관리".to_string(), self.view == View::Admin, View::Admin),
            ("내 설정".to_string(), self.view == View::Settings, View::Settings),
        ];
        self.select_dropdown(compact, id, "화면", &current_label, options, cx, |this, target, _, cx| match target {
            View::Home => this.open_home(cx),
            View::Chat => {
                this.view = View::Chat;
                this.open_select = None;
                let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                cx.notify();
            }
            View::Office => this.open_office(cx),
            View::Approvals => this.open_approvals(cx),
            View::BrowserView => this.open_browser_view(cx),
            View::Artifacts => this.open_artifacts(cx),
            View::Admin => {
                let tab = this.admin_tab;
                this.open_admin(tab, cx);
            }
            View::Settings => this.open_settings(cx),
        })
    }

    /// Subtle pill toggle button for 2-line collapsible previews (`UX-09`, shared across Chat & Office).
    pub(crate) fn expand_collapse_toggle(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        expanded: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3())
            .when(!compact, |d| d.px_2().py_1())
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(t.border_subtle)
            .bg(t.surface_elevated)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_accent)
            .cursor_pointer()
            .hover(move |s| s.border_color(t.border_focus))
            .active(|s| s.opacity(0.72))
            .child(if expanded { "접기" } else { "더 보기" })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    // ------------------------------------------------------------ chat

    #[allow(clippy::too_many_arguments)]
    fn item(
        &self,
        compact: bool,
        connected: bool,
        session_id: SessionId,
        i: usize,
        item: &Item,
        route: Option<&RouteAttributionWire>,
        metrics: Option<&TurnMetrics>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let sel_bg = t.selection_bg();
        let md = markdown::Colors {
            code_bg: t.surface_code,
            border: t.border_subtle,
            muted: t.text_muted,
            text: t.text_primary,
            selection_bg: sel_bg,
            mono: MONO,
        };
        match item {
            Item::User(text) => {
                let text_copy = text.clone();
                let text_resend = text.clone();
                let (preview, is_truncated) = preview_two_lines(text, if compact { 38 } else { 72 });
                let is_expanded = self.expanded_chat_prompts.contains(&i);
                let display_text = if is_truncated && !is_expanded { preview } else { text.clone() };
                let selectable = selectable_text_fit(
                    SharedString::from(format!("sel-user-{session_id}-{i}")),
                    display_text,
                    vec![],
                    sel_bg,
                    window,
                    cx,
                );
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(relative(0.85))
                                    .flex_shrink_0()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(RADIUS_CARD_LG))
                                    .bg(t.surface_user_bubble)
                                    .line_height(relative(1.5))
                                    .text_color(t.text_primary)
                                    .child(selectable),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .when(is_truncated, |row| {
                                        row.child(self.expand_collapse_toggle(
                                            compact,
                                            format!("chat-prompt-toggle-{i}"),
                                            is_expanded,
                                            cx,
                                            move |this, _, cx| {
                                                if !this.expanded_chat_prompts.remove(&i) {
                                                    this.expanded_chat_prompts.insert(i);
                                                }
                                                cx.notify();
                                            },
                                        ))
                                    })
                                    .child(self.copy_button(
                                        compact,
                                        format!("copy-user-{session_id}-{i}"),
                                        text_copy,
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("resend-user-{session_id}-{i}")))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3())
                                            .when(!compact, |d| d.px_2().py_1())
                                            .rounded(px(RADIUS_PILL))
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .bg(t.surface_elevated)
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .cursor_pointer()
                                            .hover(move |s| s.border_color(t.border_focus).text_color(t.text_accent))
                                            .active(|s| s.opacity(0.72))
                                            .child("재전송")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.send_prompt_text(text_resend.clone(), cx);
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            Item::Assistant(text) => {
                let display_md = chat_format::strip_code_blocks_for_chat(text);
                let text_copy = display_md.clone();
                let blocks = markdown::render_selectable_compact(
                    &format!("sel-asst-{session_id}-{i}"),
                    &display_md,
                    &md,
                    compact,
                    window,
                    cx,
                );
                let retry_prompt = self.last_sent_prompt.clone();
                let route_badge = route.map(format_route_badge_label);
                let metrics_label = metrics.and_then(format_turn_metrics_compact);
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(760.))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .line_height(relative(1.5))
                    .when_some(route_badge, |d, badge| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("assistant-route-{session_id}-{i}")))
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .bg(t.surface_panel)
                                        .text_size(px(11.))
                                        .text_color(t.text_secondary)
                                        .child(badge),
                                ),
                        )
                    })
                    .children(blocks)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(self.copy_button(
                                        compact,
                                        format!("copy-assistant-{session_id}-{i}"),
                                        text_copy,
                                        cx,
                                    ))
                                    .when_some(retry_prompt, |d, prompt| {
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!("regen-assistant-{session_id}-{i}")))
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .when(compact, |el| el.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3())
                                                .when(!compact, |el| el.px_2().py_1())
                                                .rounded(px(RADIUS_PILL))
                                                .border_1()
                                                .border_color(t.border_subtle)
                                                .bg(t.surface_elevated)
                                                .text_xs()
                                                .text_color(t.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.border_color(t.border_focus).text_color(t.text_accent)
                                                })
                                                .active(|s| s.opacity(0.72))
                                                .child("다시 생성")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.send_prompt_text(prompt.clone(), cx);
                                                })),
                                        )
                                    }),
                            )
                            .when_some(metrics_label, |d, label| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("assistant-metrics-{session_id}-{i}")))
                                        .flex_none()
                                        .min_w_0()
                                        .text_size(px(11.))
                                        .text_color(t.text_muted)
                                        .child(label),
                                )
                            }),
                    )
                    .into_any_element()
            }
            Item::Notice(text) => {
                let localized = localize_error_message(text);
                let selectable = selectable_text(
                    SharedString::from(format!("sel-notice-{session_id}-{i}")),
                    localized,
                    vec![],
                    sel_bg,
                    window,
                    cx,
                );
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .pl_3()
                    .py_1()
                    .border_l_2()
                    .border_color(t.border_strong)
                    .line_height(relative(1.5))
                    .text_sm()
                    .text_color(t.text_secondary)
                    .child(selectable)
                    .into_any_element()
            }
            Item::Tool { name, input, result, .. } => {
                let dot_color = match result {
                    None => t.status_info,
                    Some((true, _)) => t.status_ok,
                    Some((false, _)) => t.status_danger,
                };
                let status_label = chat_format::friendly_tool_status(name, input, result.as_ref().map(|(ok, _)| *ok));
                let image_path = item_image(item);
                let image = image_path.as_ref().and_then(|p| self.images.get(p).cloned().map(|im| (p.clone(), im)));
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2p5()
                            .py_1()
                            .rounded(px(RADIUS_PILL))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_panel)
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child(div().size_1p5().flex_none().rounded_full().bg(dot_color))
                            .child(div().min_w_0().truncate().child(status_label)),
                    )
                    .when_some(image, |d, (path, im)| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("img{i}")))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.artifact = Some(path.clone());
                                    this.view = View::Artifacts;
                                    cx.notify();
                                }))
                                .child(sized_img(im, px(480.))),
                        )
                    })
                    .into_any_element()
            }
            Item::Approval { req, resolution } => {
                let risk_color = match req.risk {
                    Risk::Low => t.status_ok,
                    Risk::Medium => t.status_warn,
                    Risk::High => t.status_danger,
                };
                let risk_label = match req.risk {
                    Risk::Low => "위험도 낮음",
                    Risk::Medium => "위험도 보통",
                    Risk::High => "위험도 높음",
                };
                let (title, target) = friendly_approval_title(req);
                let expanded = self.expanded_approvals.contains(&req.approval_id);
                let aid = req.approval_id;
                let hash_prefix: String = req.action_hash.chars().take(12).collect();
                let ttl_hint = resolution.is_none().then(|| approval_ttl_hint(req.expires_at)).flatten();
                let session_allowed = allows_session_approval(req);
                let warning_text = req.warning.clone();

                let card = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .min_w_0()
                            .child(div().size_2().flex_none().rounded_full().bg(risk_color))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().text_xs().text_color(risk_color).child(risk_label))
                            .when_some(ttl_hint, |d, hint| {
                                d.child(div().text_xs().text_color(t.text_muted).child(hint))
                            }),
                    )
                    .when_some(warning_text, |d, warn| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.status_warn)
                                .bg(t.surface_panel)
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(t.text_primary)
                                .child(lucide_icon(LucideIcon::ShieldCheck, 13.0, t.status_warn))
                                .child(warn),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .text_sm()
                            .font_family(MONO)
                            .child(target),
                    )
                    .child(div().flex().flex_wrap().items_center().gap_2().min_w_0().child(self.chip(
                        compact,
                        format!("approval-detail-{i}"),
                        if expanded { "기술 상세 ▴" } else { "기술 상세 ▾" },
                        expanded,
                        cx,
                        move |this, _, cx| {
                            if !this.expanded_approvals.remove(&aid) {
                                this.expanded_approvals.insert(aid);
                            }
                            cx.notify();
                        },
                    )))
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .bg(t.surface_code)
                                .text_xs()
                                .font_family(MONO)
                                .text_color(t.text_secondary)
                                .child(format!("tool: {}", req.tool))
                                .child(format!("hash: {hash_prefix}"))
                                .child(format!("{:#}", req.input)),
                        )
                    });
                match resolution {
                    Some(r) => card
                        .child(
                            div()
                                .text_sm()
                                .text_color(if matches!(r, Resolution::Expired) {
                                    t.status_warn
                                } else {
                                    t.text_secondary
                                })
                                .child(match r {
                                    Resolution::Approved => "승인됨".to_string(),
                                    Resolution::ApprovedForSession => "이 세션 동안 승인됨".into(),
                                    Resolution::Rejected { .. } => "거절됨".into(),
                                    Resolution::Expired => "시간 만료됨 — 다시 요청하세요".into(),
                                    Resolution::Abandoned => "작업 종료로 무효화됨".into(),
                                }),
                        )
                        .into_any_element(),
                    None if !connected => card
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.border_strong)
                                .bg(t.surface_panel)
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .text_color(t.text_primary)
                                .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                                .child("오프라인 상태에서는 승인할 수 없습니다 (재연결 대기 중)"),
                        )
                        .into_any_element(),
                    None => {
                        let (r1, r2, r3) = (req.clone(), req.clone(), req.clone());
                        card.when(!session_allowed, |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child("보안상 이 작업은 1회 승인만 허용됩니다."),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .min_w_0()
                                .child(self.btn_primary(compact, format!("ok{i}"), "승인", cx, move |this, _, _| {
                                    this.respond(&r1, ApprovalResponse::ApproveOnce)
                                }))
                                .when(session_allowed, |d| {
                                    d.child(self.btn_secondary(
                                        compact,
                                        format!("ses{i}"),
                                        "이 세션 동안 승인",
                                        cx,
                                        move |this, _, _| this.respond(&r2, ApprovalResponse::ApproveForSession),
                                    ))
                                })
                                .child(self.btn_danger_outline(
                                    compact,
                                    format!("no{i}"),
                                    "거절",
                                    cx,
                                    move |this, _, _| this.respond(&r3, ApprovalResponse::Reject { reason: None }),
                                )),
                        )
                        .into_any_element()
                    }
                }
            }
            Item::WorkflowPlan {
                plan_id,
                title,
                steps,
                requires_confirmation,
                resolution,
                batch_approval_notice,
                representative_skill,
            } => {
                let status_dot = match resolution {
                    Some(true) => t.status_ok,
                    Some(false) => t.text_muted,
                    None if *requires_confirmation => t.status_info,
                    None => t.status_ok,
                };
                let rep_skill =
                    representative_skill.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                let batch_notice =
                    batch_approval_notice.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                let mut card = div()
                    .id(SharedString::from(format!("workflow-plan-{session_id}-{i}")))
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().size_2().flex_none().rounded_full().bg(status_dot))
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child("작업 계획표"),
                            )
                            .when_some(rep_skill, |row, skill| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_focus)
                                        .bg(t.surface_panel)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_accent)
                                        .child(format!("대표 스킬: {skill}")),
                                )
                            })
                            .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                            .child(div().text_xs().text_color(t.text_muted).child(format!("총 {}단계", steps.len()))),
                    )
                    .when_some(batch_notice, |col, notice| {
                        col.child(
                            div()
                                .id(SharedString::from(format!("workflow-plan-batch-notice-{session_id}-{i}")))
                                .w_full()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.border_focus)
                                .bg(t.surface_panel)
                                .flex()
                                .items_start()
                                .gap_2()
                                .child(div().mt_1p5().size_2().flex_none().rounded_full().bg(t.status_info))
                                .child(div().flex_1().min_w_0().text_xs().text_color(t.text_primary).child(notice)),
                        )
                    })
                    .children(steps.iter().map(|step| {
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .font_family(MONO)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(step.id.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(RADIUS_PILL))
                                            .bg(t.surface_strong)
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .child(format!("Wave {}", step.parallel_group)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .child(format!("{} · {} · {}", step.role_label, step.tier, step.model)),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(t.text_primary)
                                    .child(step.summary.clone()),
                            )
                            .when(!step.depends_on.is_empty(), |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child(format!("선행 단계: {}", step.depends_on.join(", "))),
                                )
                            })
                    }));
                card = match resolution {
                    Some(true) => card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(t.status_ok)
                            .child(div().size_2().flex_none().rounded_full().bg(t.status_ok))
                            .child("승인되어 실행됨"),
                    ),
                    Some(false) => card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(div().size_2().flex_none().rounded_full().bg(t.text_muted))
                            .child("취소됨"),
                    ),
                    None if *requires_confirmation && !connected => card.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.surface_panel)
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .text_color(t.text_primary)
                            .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                            .child("오프라인 상태에서는 계획을 실행할 수 없습니다 (재연결 대기 중)"),
                    ),
                    None if *requires_confirmation => {
                        let pid_ok = plan_id.clone();
                        let pid_no = plan_id.clone();
                        card.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .min_w_0()
                                .child(self.btn_primary(
                                    compact,
                                    format!("plan-approve-{i}"),
                                    "실행",
                                    cx,
                                    move |this, _, cx| {
                                        let _ = this.facade.dispatch(AppIntent::RespondWorkflowPlan {
                                            plan_id: pid_ok.clone(),
                                            approve: true,
                                        });
                                        this.show_toast("작업 계획 실행을 승인했습니다", cx);
                                    },
                                ))
                                .child(self.btn_secondary(
                                    compact,
                                    format!("plan-cancel-{i}"),
                                    "취소",
                                    cx,
                                    move |this, _, cx| {
                                        let _ = this.facade.dispatch(AppIntent::RespondWorkflowPlan {
                                            plan_id: pid_no.clone(),
                                            approve: false,
                                        });
                                        this.show_toast("작업 계획을 취소했습니다", cx);
                                    },
                                )),
                        )
                    }
                    None => card.child(div().text_xs().text_color(t.text_muted).child("자동 실행 계획")),
                };
                card.into_any_element()
            }
        }
    }

    fn header(
        &self,
        compact: bool,
        keyboard_open: bool,
        session: Option<&ActiveSessionVm>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let title = match (self.view, session) {
            (View::Home, _) => "홈 · 진행 대시보드".to_string(),
            (View::Office, _) => "AI 사무실".to_string(),
            (View::Approvals, _) => "승인함 · Uncertain 복구".to_string(),
            (View::BrowserView, _) => "브라우저 관전 (수신 전용)".to_string(),
            (View::Settings, _) => "내 설정 (Personal Settings)".to_string(),
            (View::Admin, _) => "AI 관리 (Owner Console)".to_string(),
            (_, Some(s)) if compact => {
                format!("{} · {}", session_display_name(&s.summary), session_provider_display_label(&s.summary))
            }
            (_, Some(s)) => format!(
                "{} · {}{} · ${:.3}",
                session_display_name(&s.summary),
                session_provider_display_label(&s.summary),
                s.summary.model.as_ref().map(|m| format!(" ({})", model_display_label(Some(m)))).unwrap_or_default(),
                s.summary.cost_usd
            ),
            (_, None) if compact => "메시지 전송 시 선택한 AI로 자동 시작".into(),
            (_, None) => "세션이 없습니다. 메시지를 보내면 채팅에서 선택한 AI로 새 세션이 자동 생성됩니다.".into(),
        };
        let running = session.is_some_and(|s| s.summary.busy);
        let overview = self.facade.overview();
        let pending = overview.pending_approvals.len();
        let inbox_badge = pending + self.facade.uncertain_publishes().len();
        let session_id = session.map(|s| s.summary.id);
        let artifacts = session.map(|s| s.summary.artifact_count).unwrap_or(0);
        let admin = self.view == View::Admin;
        let settings = self.view == View::Settings;
        let in_session_view = matches!(self.view, View::Chat | View::Artifacts);

        div()
            .flex_none()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .when(compact, |d| d.px_3().py_2())
            .when(!compact, |d| d.px_4().py_2())
            .border_b_1()
            .border_color(t.border_subtle)
            .bg(t.surface_canvas)
            .text_sm()
            .text_color(t.text_secondary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("toggle-aside")
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(compact, |d| d.w(px(TOUCH_TARGET_MIN_COMPACT)).h(px(TOUCH_TARGET_MIN_COMPACT)))
                            .when(!compact, |d| d.p_1())
                            .rounded(px(RADIUS_INPUT_MD))
                            .cursor_pointer()
                            .hover(|s| s.bg(t.surface_strong))
                            .active(|s| s.opacity(0.72))
                            .child(lucide_icon(LucideIcon::Menu, 18.0, t.text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.aside_open = !this.aside_open;
                                this.open_select = None;
                                cx.notify();
                            })),
                    )
                    .when(compact, |d| {
                        d.child(div().size_2().flex_none().rounded_full().bg(if overview.connected {
                            t.status_ok
                        } else {
                            t.status_warn
                        }))
                    })
                    .child(
                        div()
                            .id("header-title-btn")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.text_primary)
                            .font_weight(FontWeight::MEDIUM)
                            .when(compact, |d| {
                                d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                    this.aside_open = true;
                                    this.open_select = None;
                                    cx.notify();
                                }))
                            })
                            .child(title),
                    )
                    .when(compact && inbox_badge > 0, |d| {
                        d.child(self.btn_status_pill(
                            compact,
                            "inbox-c",
                            t.status_warn,
                            &format!("승인 {inbox_badge}"),
                            cx,
                            |this, _, cx| this.open_approvals(cx),
                        ))
                    })
                    .when(!settings && !compact, |d| {
                        d.child(self.chip(compact, "header-settings", "내 설정", false, cx, |this, _, cx| {
                            this.open_settings(cx)
                        }))
                    })
                    .when(settings, |d| {
                        d.child(self.btn_secondary(compact, "close-settings", "닫기", cx, |this, _, cx| {
                            this.close_settings(cx)
                        }))
                    })
                    .when(running && in_session_view && !compact, |d| {
                        d.child(self.btn_danger_outline(compact, "cancel", "생성 중지", cx, move |this, _, cx| {
                            this.stop_active_generation(cx);
                        }))
                    }),
            )
            .when(compact && !keyboard_open, |d| d.child(self.nav_pills(compact, "top-nav", inbox_badge, cx)))
            .when_some(session_id.filter(|_| in_session_view && !(compact && keyboard_open)), |d, sid| {
                let session_agent = session.map(|s| s.summary.agent).unwrap_or(self.draft_agent);
                let loaded_providers_header = self.facade.admin_panel().providers.as_ref().map(|list| list.to_vec());
                let active_pid_header = session
                    .and_then(|s| s.summary.profile_id.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| default_profile_id_for_agent(session_agent));
                let active_provider_header =
                    loaded_providers_header.as_deref().and_then(|list| list.iter().find(|p| p.id == active_pid_header));
                let session_model = sanitized_model_for_chat(
                    session.and_then(|s| s.summary.model.as_deref()),
                    active_provider_header,
                    session_agent,
                );
                let model_pill = format!(
                    "{} · {} {}",
                    active_provider_header
                        .map(provider_display_name)
                        .unwrap_or_else(|| profile_display_label(Some(active_pid_header), session_agent)),
                    model_display_label(session_model),
                    if self.show_model_picker { "▴" } else { "▾" }
                );
                let show_picker = self.show_model_picker && !compact;
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .items_center()
                        .min_w_0()
                        .child(self.chip(compact, "tab-chat", "대화", self.view == View::Chat, cx, |this, _, cx| {
                            this.view = View::Chat;
                            this.open_select = None;
                            let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                            cx.notify();
                        }))
                        .child(self.chip(
                            compact,
                            "tab-art",
                            &format!("결과물 {artifacts}"),
                            self.view == View::Artifacts,
                            cx,
                            |this, _, cx| this.open_artifacts(cx),
                        ))
                        .when(!compact, |row| {
                            row.child(self.chip(
                                compact,
                                "toggle-model-picker",
                                &model_pill,
                                self.show_model_picker,
                                cx,
                                |this, _, cx| {
                                    this.show_model_picker = !this.show_model_picker;
                                    if !this.show_model_picker {
                                        this.open_select = None;
                                    }
                                    cx.notify();
                                },
                            ))
                        })
                        .when(self.facade.can_manage_office(), |row| {
                            row.child(self.chip(
                                compact,
                                "open-hire-modal",
                                "직원으로 고용",
                                self.show_hire_modal,
                                cx,
                                |this, window, cx| this.open_hire_modal(window, cx),
                            ))
                        })
                        .child(div().flex_1().min_w_0())
                        .child(self.confirm_danger_btn(
                            compact,
                            "close-session",
                            "세션 종료",
                            "정말 종료",
                            ConfirmAction::CloseSession(sid),
                            cx,
                            move |this, _, cx| {
                                let _ = this.facade.dispatch(AppIntent::CloseSession(sid));
                                this.view = View::Chat;
                                this.show_model_picker = false;
                                cx.notify();
                            },
                        )),
                )
                .when(show_picker, |d| {
                    let loaded_providers = self.facade.admin_panel().providers.as_ref().map(|list| list.to_vec());
                    let header_picker_dropdown: AnyElement = if let Some(all_providers) = loaded_providers {
                        let connected_list = selectable_providers(&all_providers);
                        if connected_list.is_empty() {
                            div()
                                .w_full()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.border_subtle)
                                .bg(t.surface_panel)
                                .text_xs()
                                .text_color(t.text_muted)
                                .child("연결된 AI 플랫폼이 없습니다 (AI 관리 > 프로바이더 확인)")
                                .into_any_element()
                        } else {
                            let active_pid = session.and_then(|s| s.summary.profile_id.as_deref());
                            let current_pid = active_pid.map(str::to_string).unwrap_or_else(|| {
                                match session_agent {
                                    AgentKind::Claude | AgentKind::Mock => "claude-cli",
                                    AgentKind::Agy => "agy-cli",
                                    AgentKind::Codex => "codex-cli",
                                }
                                .to_string()
                            });
                            type ProviderModelChoice = (String, AgentKind, String, String);
                            let active_provider = connected_list
                                .iter()
                                .copied()
                                .find(|p| p.id == current_pid)
                                .or_else(|| {
                                    connected_list.iter().copied().find(|p| provider_agent_kind(p) == session_agent)
                                })
                                .or_else(|| connected_list.first().copied());
                            let (dropdown_title, options): (String, Vec<(String, bool, ProviderModelChoice)>) =
                                if let Some(p) = active_provider {
                                    let pname = provider_display_name(p).to_string();
                                    let agent = provider_agent_kind(p);
                                    let opts = provider_model_options(p)
                                        .into_iter()
                                        .filter(|m| m.verification != "failed")
                                        .map(|m| {
                                            let is_selected = current_pid == p.id
                                                && ((is_auto_model(&m.model_id)
                                                    && session_model.is_some_and(is_auto_model))
                                                    || session_model == Some(m.model_id.as_str()));
                                            let label = format!("{pname} · {}", m.label);
                                            (label, is_selected, (p.id.clone(), agent, m.model_id, m.label))
                                        })
                                        .collect();
                                    (format!("{pname} · 모델"), opts)
                                } else {
                                    ("연결 AI · 모델".to_string(), Vec::new())
                                };
                            let cur_pid_for_cb = current_pid.clone();
                            self.select_dropdown(
                                compact,
                                "header-model",
                                &dropdown_title,
                                &model_display_label(session_model),
                                options,
                                cx,
                                move |this, (profile_id, agent, model_id, label), window, cx| {
                                    let opt_model = (!model_id.is_empty()).then_some(model_id.clone());
                                    this.draft_agent = agent;
                                    this.draft_profile_id = Some(profile_id.clone());
                                    this.draft_model = opt_model.clone();
                                    let mut prefs = this.facade.user_preferences().clone();
                                    prefs.default_agent = agent;
                                    prefs.default_model = opt_model.clone();
                                    let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(prefs));
                                    this.model_input.update(cx, |input, cx| {
                                        input.set_text(opt_model.as_deref().unwrap_or(""), window, cx);
                                    });
                                    if this.facade.selected_session().is_some() {
                                        if cur_pid_for_cb == profile_id {
                                            let _ = this.facade.dispatch(AppIntent::SetModel { model: opt_model });
                                        } else {
                                            let _ = this
                                                .facade
                                                .dispatch(AppIntent::SwitchProvider { profile_id, model: opt_model });
                                        }
                                    }
                                    this.show_toast(format!("모델 변경: {label}"), cx);
                                },
                            )
                        }
                    } else {
                        self.select_dropdown(
                            compact,
                            "header-model",
                            &format!("{} 모델", agent_display_label(session_agent)),
                            &model_display_label(session_model),
                            models_for_agent(session_agent)
                                .iter()
                                .map(|&(label, m)| {
                                    let active = session_model == m
                                        || (m.is_some_and(is_auto_model) && session_model.is_some_and(is_auto_model));
                                    (label.to_string(), active, (label, m))
                                })
                                .collect(),
                            cx,
                            |this, (label, m), window, cx| {
                                let val = m.unwrap_or("");
                                this.model_input.update(cx, |input, cx| {
                                    input.set_text(val, window, cx);
                                });
                                let model = m.map(String::from);
                                let _ = this.facade.dispatch(AppIntent::SetModel { model });
                                this.show_toast(format!("모델 변경: {label}"), cx);
                            },
                        )
                    };
                    d.child(
                        div().w_full().min_w_0().flex().flex_col().gap_2().mt_1().child(header_picker_dropdown).child(
                            div()
                                .flex()
                                .gap_2()
                                .items_center()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .px_3()
                                        .py_1()
                                        .rounded(px(RADIUS_INPUT_MD))
                                        .border_1()
                                        .border_color(t.border_strong)
                                        .bg(t.surface_panel)
                                        .text_color(t.text_primary)
                                        .child(self.model_input.clone()),
                                )
                                .child(self.btn_primary(compact, "save-model", "저장", cx, move |this, _, cx| {
                                    this.apply_custom_session_model(cx);
                                })),
                        ),
                    )
                })
            })
            .when(admin, |d| {
                let current_admin_label = ADMIN_TABS
                    .iter()
                    .find_map(|&(tab, _, label)| (tab == self.admin_tab).then_some(label))
                    .unwrap_or("기기");
                d.child(self.select_dropdown(
                    compact,
                    "admin-tab",
                    "관리 항목",
                    current_admin_label,
                    ADMIN_TABS.iter().map(|&(tab, _, label)| (label.to_string(), self.admin_tab == tab, tab)).collect(),
                    cx,
                    |this, tab, _, cx| this.open_admin(tab, cx),
                ))
            })
    }

    /// Collapsible live unified workflow progress card rendered inside the parent chat (`ORCH-12`, `ORCH-13`).
    fn unified_workflow_card(&self, compact: bool, wf: &UnifiedWorkflowCardVm, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let wf_id = wf.workflow_id;
        let status_dot = if wf.awaiting_review {
            t.status_warn
        } else if wf.finished {
            t.status_ok
        } else {
            t.status_info
        };
        let status_text = if wf.awaiting_review {
            "확인 대기"
        } else if wf.finished {
            "완료"
        } else {
            "진행 중"
        };
        let progress_pill = format!("{}/{} · {}", wf.completed_steps, wf.total_steps, status_text);
        let overall_summary = wf
            .finished
            .then(|| wf.summary.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
            .flatten();

        div()
            .id(SharedString::from(format!("unified-workflow-{wf_id}")))
            .w_full()
            .min_w_0()
            .max_w(px(760.))
            .flex_shrink_0()
            .p_3()
            .rounded(px(RADIUS_CARD_LG))
            .border_1()
            .border_color(if wf.awaiting_review { t.status_warn } else { t.border_strong })
            .bg(t.surface_elevated)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().size_2().flex_none().rounded_full().bg(status_dot))
                            .child(
                                div()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(wf.name.clone()),
                            )
                            .when(wf.batch_approved, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_focus)
                                        .bg(t.surface_panel)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_accent)
                                        .child("일괄 승인"),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(if wf.awaiting_review { t.text_warn } else { t.text_secondary })
                                    .child(progress_pill),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("toggle-unified-workflow-{wf_id}")))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3())
                            .when(!compact, |d| d.px_2().py_1())
                            .rounded(px(RADIUS_PILL))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_strong)
                            .text_xs()
                            .text_color(t.text_secondary)
                            .cursor_pointer()
                            .hover(move |s| s.border_color(t.border_focus).text_color(t.text_primary))
                            .active(|s| s.opacity(0.75))
                            .child(if wf.collapsed { "펼치기" } else { "접기" })
                            .child(lucide_icon(
                                if wf.collapsed { LucideIcon::ChevronDown } else { LucideIcon::ChevronUp },
                                13.0,
                                t.text_secondary,
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.facade.dispatch(AppIntent::ToggleWorkflowCardCollapsed(wf_id));
                                cx.notify();
                            })),
                    ),
            )
            .when(!wf.collapsed, |col| {
                col.child(div().w_full().min_w_0().flex().flex_col().gap_1p5().children(wf.steps.iter().map(|step| {
                    let step_dot = if step.is_failed {
                        t.status_danger
                    } else if step.is_done {
                        t.status_ok
                    } else if step.is_running {
                        t.status_info
                    } else {
                        t.text_muted
                    };
                    let bounded_summary = step
                        .summary
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| truncate_chars(s, 220));
                    div()
                        .w_full()
                        .min_w_0()
                        .px_2p5()
                        .py_2()
                        .rounded(px(RADIUS_INPUT_MD))
                        .bg(t.surface_panel)
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .child(div().size_1p5().flex_none().rounded_full().bg(step_dot))
                                .when_some(step.role_id.clone(), |row, role| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .px_2()
                                            .py_0p5()
                                            .rounded(px(RADIUS_PILL))
                                            .bg(t.surface_strong)
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .child(role),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_primary)
                                        .child(step.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .bg(t.surface_elevated)
                                        .text_xs()
                                        .text_color(if step.is_failed {
                                            t.text_danger
                                        } else if step.is_done {
                                            t.status_ok
                                        } else {
                                            t.text_secondary
                                        })
                                        .child(step.state_label.clone()),
                                ),
                        )
                        .when_some(bounded_summary, |row, sum| {
                            row.child(div().w_full().min_w_0().text_xs().text_color(t.text_secondary).child(sum))
                        })
                        .when(!step.artifact_ids.is_empty(), |row| {
                            row.child(div().flex().flex_wrap().items_center().gap_1().children(
                                step.artifact_ids.iter().map(|art| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .bg(t.surface_elevated)
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .child(lucide_icon(LucideIcon::FileText, 11.0, t.text_accent))
                                        .child(art.clone())
                                }),
                            ))
                        })
                })))
                .when_some(overall_summary, |body, sum| {
                    body.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_strong)
                            .text_xs()
                            .text_color(t.text_primary)
                            .child(sum),
                    )
                })
            })
            .when(wf.awaiting_review, |card| {
                card.child(
                    div()
                        .id(SharedString::from(format!("unified-workflow-review-actions-{wf_id}")))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .pt_1()
                        .child(self.btn_primary(
                            compact,
                            format!("wf-review-confirm-{wf_id}"),
                            "확인",
                            cx,
                            move |this, _, cx| {
                                let _ = this.facade.dispatch(AppIntent::ResolveWorkflowReview { workflow_id: wf_id });
                                this.show_toast("확인 완료 처리했습니다", cx);
                            },
                        ))
                        .child(self.btn_secondary(
                            compact,
                            format!("wf-review-ask-{wf_id}"),
                            "질문하기",
                            cx,
                            move |this, window, cx| {
                                let _ = this.facade.dispatch(AppIntent::ResolveWorkflowReview { workflow_id: wf_id });
                                this.auto_follow_bottom = true;
                                this.scroll.scroll_to_bottom();
                                #[cfg(not(target_os = "ios"))]
                                window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                                #[cfg(target_os = "ios")]
                                let _ = window;
                                this.show_toast("완료 처리됨 · 이어서 질문이나 수정 요청을 입력하세요", cx);
                            },
                        )),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn chat(
        &self,
        compact: bool,
        keyboard_open: bool,
        connected: bool,
        syncing_history: bool,
        session: Option<&ActiveSessionVm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let sel_bg = t.selection_bg();
        let md = markdown::Colors {
            code_bg: t.surface_code,
            border: t.border_subtle,
            muted: t.text_muted,
            text: t.text_primary,
            selection_bg: sel_bg,
            mono: MONO,
        };
        let items: Vec<AnyElement> = session
            .map(|s| {
                let sid = s.summary.id;
                let base_idx = s.total_items.saturating_sub(s.items.len());
                s.items
                    .iter()
                    .enumerate()
                    .map(|(i, it)| {
                        let abs_idx = base_idx + i;
                        let route = s.assistant_routes.get(&abs_idx);
                        let metrics = s.assistant_metrics.get(&abs_idx);
                        self.item(compact, connected, sid, abs_idx, it, route, metrics, window, cx)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let streaming_blocks: Vec<AnyElement> = session
            .filter(|s| !s.streaming.is_empty())
            .map(|s| {
                let clean_stream = chat_format::strip_code_blocks_for_chat(&s.streaming);
                markdown::render_selectable_compact(
                    &format!("sel-streaming-{}", s.summary.id),
                    &clean_stream,
                    &md,
                    compact,
                    window,
                    cx,
                )
            })
            .unwrap_or_default();
        let unified_cards: Vec<AnyElement> = session
            .map(|s| s.unified_workflows.iter().map(|wf| self.unified_workflow_card(compact, wf, cx)).collect())
            .unwrap_or_default();
        let running = session.is_some_and(|s| s.summary.busy);
        let agent_name = session.map(|s| session_provider_display_label(&s.summary)).unwrap_or("에이전트");
        let empty = session.is_none_or(|s| {
            s.items.is_empty() && s.unified_workflows.is_empty() && s.streaming.is_empty() && !s.summary.busy
        });
        let has_more_history = session.is_some_and(|s| s.has_more_history);
        let active_sid = session.map(|s| s.summary.id);
        let offset = self.scroll.offset();
        let max_offset = self.scroll.max_offset();
        let scrolled_up = !self.auto_follow_bottom || (max_offset.y > px(0.) && (max_offset.y + offset.y) > px(24.));
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("messages")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.dismiss_overlays_and_blur(window, cx)),
                    )
                    .px_4()
                    .when(compact && keyboard_open, |d| d.py_2())
                    .when(!(compact && keyboard_open), |d| d.py_4())
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(has_more_history, |d| {
                        d.child(
                            div()
                                .id("load-older-messages")
                                .w_full()
                                .flex()
                                .justify_center()
                                .py_1()
                                .text_xs()
                                .text_color(t.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.text_color(t.text_primary))
                                .child("이전 대화 불러오기...")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(sid) = active_sid {
                                        let _ = this.facade.dispatch(AppIntent::LoadOlderMessages {
                                            session_id: sid,
                                            step: DEFAULT_CHAT_PAGE_SIZE,
                                        });
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .when(empty, |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(px(640.))
                                .p_4()
                                .rounded(px(RADIUS_CARD_LG))
                                .border_1()
                                .border_color(t.border_subtle)
                                .bg(t.surface_panel)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(if syncing_history {
                                            "최신 대화 불러오는 중…"
                                        } else {
                                            "작업 지시 또는 질문을 시작하세요"
                                        }),
                                )
                                .child(div().text_sm().text_color(t.text_secondary).child(if syncing_history {
                                    "호스트에서 최신 대화 상태를 동기화하고 있습니다. 잠시만 기다려 주세요."
                                } else {
                                    "질문이나 작업 지시를 자유롭게 입력하면 내부에서 대화와 작업을 자동으로 판단해 처리합니다. 모델 셀렉트에서 CLI 런타임(Claude · agy · Codex)과 모델을 바로 전환할 수 있습니다."
                                })),
                        )
                    })
                    .children(items)
                    .children(unified_cards)
                    .when(!streaming_blocks.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(px(760.))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .children(streaming_blocks),
                        )
                    })
                    .when(running, |d| {
                        let status_text = if session.is_some_and(|s| s.streaming.is_empty()) {
                            format!("{agent_name} 응답 생성 중… (Esc 또는 하단 '중지'로 멈춤)")
                        } else {
                            format!("{agent_name} 계속 생성 중…")
                        };
                        let active_work = session.map(format_active_work_status);
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .max_w(px(760.))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .text_sm()
                                        .text_color(t.text_secondary)
                                        .child(
                                            div().size_2().flex_none().rounded_full().bg(t.status_info).with_animation(
                                                "thinking-dot-pulse",
                                                motion::thinking_pulse(),
                                                |el, opacity| el.opacity(opacity),
                                            ),
                                        )
                                        .child(div().min_w_0().child(status_text)),
                                )
                                .when_some(active_work, |col, (model_info, activity_info)| {
                                    col.child(
                                        div()
                                            .id("active-work-status")
                                            .w_full()
                                            .min_w_0()
                                            .pl_4()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(px(11.))
                                            .text_color(t.text_muted)
                                            .child(div().min_w_0().text_color(t.text_secondary).child(model_info))
                                            .child(div().flex_none().text_color(t.text_muted).child("·"))
                                            .child(div().min_w_0().child(activity_info)),
                                    )
                                }),
                        )
                    }),
            )
            .when(scrolled_up, |d| {
                let fab_size = if compact { TOUCH_TARGET_MIN_COMPACT } else { 36.0 };
                d.child(
                    div()
                        .id("scroll-to-bottom")
                        .absolute()
                        .right_4()
                        .bottom_3()
                        .w(px(fab_size))
                        .h(px(fab_size))
                        .rounded_full()
                        .bg(t.surface_elevated)
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.surface_strong))
                        .active(|s| s.opacity(0.75))
                        .child(lucide_icon(LucideIcon::ArrowDown, 16.0, t.text_primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.auto_follow_bottom = true;
                            this.scroll.scroll_to_bottom();
                            cx.notify();
                        }))
                        .with_spring("scroll-fab-spring", motion::spring_subtle(), |el, v| {
                            let op = v.clamp(0.0, 1.0);
                            el.opacity(op).mb(px(-8.0 * (1.0 - op)))
                        }),
                )
            })
    }

    fn composer(
        &self,
        compact: bool,
        keyboard_open: bool,
        session_busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let line = window.line_height();
        let focused = self.composer.read(cx).is_focused(window) || native_ios_input::is_focused();
        let selected_sid = self.facade.selected_session();
        let active_session = self.facade.active_session();
        let loaded_providers: Option<Vec<ProviderStatusWire>> =
            self.facade.admin_panel().providers.as_ref().map(|list| list.to_vec());
        let (active_agent, active_profile_id) = resolve_composer_provider(
            active_session.map(|s| (s.agent, s.profile_id.as_deref())),
            self.draft_agent,
            self.draft_profile_id.as_deref(),
            loaded_providers.as_deref(),
        );
        let active_provider_wire =
            loaded_providers.as_deref().and_then(|list| list.iter().find(|p| p.id == active_profile_id));
        let raw_active_model = match active_session {
            Some(s) => s.model.as_deref(),
            None => self.draft_model.as_deref().or_else(|| self.facade.user_preferences().default_model.as_deref()),
        };
        let active_model = sanitized_model_for_chat(raw_active_model, active_provider_wire, active_agent);
        let active_model_label = model_display_label(active_model);
        let active_provider_short = active_provider_wire
            .map(|p| provider_display_name(p).to_string())
            .unwrap_or_else(|| profile_display_label(Some(&active_profile_id), active_agent).to_string());
        let selector_badge_label = format!("{active_provider_short} · {active_model_label}");

        // Favorite employees launch sequential subtask runs immediately (`ORCH-18`);
        // Prompt & skill favorites insert into the composer (`POL-UI-03`).
        let needs_input_sessions: HashSet<SessionId> = self
            .facade
            .snapshot()
            .sessions
            .into_iter()
            .filter(|s| s.notification == Some(SessionNotificationBadge::NeedsInput) || s.pending_approvals > 0)
            .map(|s| s.id)
            .collect();
        let mut emp_chips: Vec<AnyElement> = Vec::new();
        let mut active_employee_bars: Vec<AnyElement> = Vec::new();
        for emp in &self.facade.office().schedules {
            let needs_input = emp.active_session_id.is_some_and(|sid| needs_input_sessions.contains(&sid));
            let is_paused = emp.last_status.as_deref() == Some("paused");
            if should_show_running_employee_in_session(emp, selected_sid) {
                let emp_name = emp.name.clone();
                let step_label = emp.active_step_title.clone().unwrap_or_else(|| "순차 작업 진행 중".into());
                let active_sid = emp.active_session_id;
                let done = emp.completed_steps;
                let total = emp.total_steps.max(1);
                let status_label = running_employee_bar_label(&emp_name, &step_label, is_paused, needs_input);
                let highlight_warn = is_paused || needs_input;
                active_employee_bars.push(
                    div()
                        .id(SharedString::from(format!("running-emp-bar-{}", emp.id)))
                        .w_full()
                        .min_w_0()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(RADIUS_INPUT_MD))
                        .border_1()
                        .border_color(if highlight_warn { t.status_warn } else { t.border_focus })
                        .bg(t.surface_elevated)
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(active_sid.is_some(), |el| el.cursor_pointer().hover(|s| s.bg(t.surface_strong)))
                        .child(avatars::pixel_employee_avatar(&emp.avatar_key, !is_paused, highlight_warn, 26.0, &t))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div().flex().items_center().justify_between().gap_2().child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if highlight_warn { t.status_warn } else { t.text_primary })
                                            .truncate()
                                            .child(status_label),
                                    ),
                                )
                                .child(render_progress_gauge(done, total, &t)),
                        )
                        .when_some(active_sid, |bar, cancel_sid| {
                            let cancel_emp_id = emp.id.clone();
                            let cancel_emp_name = emp.name.clone();
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("cancel-emp-run-{cancel_emp_id}")))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .bg(t.surface_panel)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(|s| s.border_color(t.text_danger).text_color(t.text_danger))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        match this.facade.dispatch(AppIntent::CancelEmployeeRun {
                                            session_id: cancel_sid,
                                        }) {
                                            Ok(_) => this.show_toast(
                                                format!("'{cancel_emp_name}' 직원 작업을 종료했습니다"),
                                                cx,
                                            ),
                                            Err(err) => {
                                                this.show_toast(localize_error_message(&err.to_string()), cx);
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child("종료"),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(sid) = active_sid {
                                let _ = this.facade.dispatch(AppIntent::SelectSession(sid));
                                let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                                this.view = View::Chat;
                                this.auto_follow_bottom = true;
                                cx.notify();
                            }
                        }))
                        .into_any_element(),
                );
            }
            if !emp.favorite {
                continue;
            }
            let emp_id = emp.id.clone();
            let emp_name = emp.name.clone();
            let active_sid = emp.active_session_id;
            let is_running = emp.is_running;
            let done = emp.completed_steps;
            let total = emp.total_steps.max(emp.subtasks.len() as u32).max(1);
            let avatar_key = emp.avatar_key.clone();
            let sub_label = if is_running {
                format!("작업 중 ({done}/{total})")
            } else if !emp.subtasks.is_empty() {
                format!("{}단계 실행", emp.subtasks.len())
            } else {
                "즉시 실행".to_string()
            };
            emp_chips.push(
                div()
                    .id(SharedString::from(format!("fav-emp-{}", emp.id)))
                    .min_w(px(148.))
                    .max_w(px(230.))
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(if is_running { t.border_focus } else { t.border_subtle })
                    .bg(if is_running { t.surface_strong } else { t.surface_panel })
                    .flex()
                    .flex_col()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.border_color(t.border_focus).bg(t.surface_strong))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_favorites_tray = false;
                        if is_running && let Some(sid) = active_sid {
                            let _ = this.facade.dispatch(AppIntent::SelectSession(sid));
                            let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                            this.view = View::Chat;
                            cx.notify();
                            return;
                        }
                        this.selected_employee_target = Some((emp_id.clone(), emp_name.clone()));
                        if this.view != View::Chat {
                            this.view = View::Chat;
                            let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                        }
                        #[cfg(not(target_os = "ios"))]
                        window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                        let _ = window;
                        this.show_toast(format!("'{emp_name}' 직원 선택됨 — 추가 지시사항 입력 후 전송하세요"), cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(avatars::pixel_employee_avatar(&avatar_key, is_running, needs_input, 24.0, &t))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .truncate()
                                            .child(emp.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if is_running { t.text_accent } else { t.text_muted })
                                            .truncate()
                                            .child(sub_label),
                                    ),
                            ),
                    )
                    .when(is_running, |card| card.child(render_progress_gauge(done, total, &t)))
                    .into_any_element(),
            );
        }

        let mut fav_chips: Vec<AnyElement> = Vec::new();
        for fav in self.facade.prompt_favorites() {
            if fav.label.starts_with("[직원:") {
                continue;
            }
            let body = fav.body.clone();
            let id = format!("fav-chip-{}", fav.id);
            fav_chips.push(
                self.chip(compact, id, &fav.label, false, cx, move |this, window, cx| {
                    this.insert_into_composer(&body, window, cx);
                })
                .into_any_element(),
            );
        }

        for s in self.facade.admin_panel().skills.iter().flatten().filter(|s| self.favorite_skills.contains(&s.id)) {
            let cmd = format!("/{} ", s.id);
            let label = format!("/{}", s.id);
            if self.facade.prompt_favorites().iter().any(|f| f.label == label) {
                continue;
            }
            fav_chips.push(
                self.chip(compact, format!("skill-{}", s.id), &label, false, cx, move |this, window, cx| {
                    this.insert_into_composer(&cmd, window, cx);
                })
                .into_any_element(),
            );
        }
        fav_chips.push(
            self.btn_secondary(compact, "save-current-draft", "현재 입력 저장", cx, |this, _, cx| {
                this.save_composer_as_favorite(cx)
            })
            .into_any_element(),
        );

        let favorites_tray = self.show_favorites_tray.then(|| {
            deferred(
                div()
                    .id("composer-favorites-tray")
                    .occlude()
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .right_0()
                    .mb_2()
                    .max_h(px(210.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .when(!emp_chips.is_empty(), |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .px_1()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_accent)
                                        .child("자주 쓰는 직원 호출"),
                                )
                                .child(div().flex().flex_wrap().items_center().gap_1().children(emp_chips)),
                        )
                    })
                    .child(div().flex().flex_wrap().items_center().gap_1().children(fav_chips))
                    .with_spring("anim-favorites-tray", motion::spring_popover(), |el, v| {
                        let op = v.clamp(0.0, 1.0);
                        el.opacity(op).mb(px(8.0 - 6.0 * (1.0 - op)))
                    }),
            )
            .with_priority(20)
        });
        let composer_model_open = self.open_select == Some("composer-model");
        let model_menu = composer_model_open.then(|| {
            let provider_groups: Vec<AnyElement> = if let Some(all_providers) = &loaded_providers {
                let connected_providers = selectable_providers(all_providers);
                if connected_providers.is_empty() {
                    vec![
                        div()
                            .id("composer-no-connected-providers")
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child("연결된 AI 플랫폼이 없습니다 (AI 관리 > 프로바이더 확인)")
                            .into_any_element(),
                    ]
                } else {
                    let selected_pid = self.model_menu_profile_id.as_deref().unwrap_or(&active_profile_id);
                    let selected_provider = connected_providers
                        .iter()
                        .copied()
                        .find(|p| p.id == selected_pid)
                        .or_else(|| {
                            connected_providers.iter().copied().find(|p| provider_agent_kind(p) == active_agent)
                        })
                        .unwrap_or(connected_providers[0]);
                    let mut out: Vec<AnyElement> = Vec::new();
                    if connected_providers.len() > 1 {
                        let tab_chips: Vec<AnyElement> = connected_providers
                            .iter()
                            .enumerate()
                            .map(|(p_idx, p)| {
                                let pid = p.id.clone();
                                let active_tab = p.id == selected_provider.id;
                                self.chip(
                                    compact,
                                    format!("composer-platform-tab-{p_idx}"),
                                    provider_display_name(p),
                                    active_tab,
                                    cx,
                                    move |this, _, cx| {
                                        this.model_menu_profile_id = Some(pid.clone());
                                        cx.notify();
                                    },
                                )
                                .into_any_element()
                            })
                            .collect();
                        out.push(
                            div()
                                .flex_shrink_0()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .pb_1p5()
                                .mb_1()
                                .border_b_1()
                                .border_color(t.border_subtle)
                                .children(tab_chips)
                                .into_any_element(),
                        );
                    }
                    let p = selected_provider;
                    let display_name = provider_display_name(p).to_string();
                    let header_text = format!("{display_name} · {}", p.billing);
                    let mapped_agent = provider_agent_kind(p);
                    let models = provider_model_options(p);
                    out.push(
                        div()
                            .flex_shrink_0()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child(header_text),
                            )
                            .children(models.into_iter().enumerate().map(|(m_idx, m)| {
                                let is_failed = m.verification == "failed";
                                let row_label =
                                    if is_failed { format!("{} (검증 실패)", m.label) } else { m.label.clone() };
                                let is_selected = active_profile_id == p.id
                                    && ((is_auto_model(&m.model_id) && active_model.is_some_and(is_auto_model))
                                        || active_model == Some(m.model_id.as_str()));
                                let profile_id = p.id.clone();
                                let profile_name = display_name.clone();
                                let model_id = m.model_id.clone();
                                let model_label = m.label.clone();
                                let failure_reason = m.failure_reason.clone();
                                let current_profile_id = active_profile_id.clone();
                                self.select_option(
                                    compact,
                                    format!("composer-provider-0-{m_idx}"),
                                    &row_label,
                                    is_selected,
                                    cx,
                                    move |this, window, cx| {
                                        if is_failed {
                                            this.show_toast(
                                                format!(
                                                    "{model_label} 모델 검증 실패: {}",
                                                    failure_reason.as_deref().unwrap_or("실패 상태")
                                                ),
                                                cx,
                                            );
                                            return;
                                        }
                                        let opt_model = (!model_id.is_empty()).then_some(model_id.clone());
                                        let badge_label = if is_auto_model(&model_id) {
                                            "Auto".to_string()
                                        } else {
                                            model_label.clone()
                                        };
                                        this.draft_agent = mapped_agent;
                                        this.draft_profile_id = Some(profile_id.clone());
                                        this.draft_model = opt_model.clone();
                                        let mut prefs = this.facade.user_preferences().clone();
                                        prefs.default_agent = mapped_agent;
                                        prefs.default_model = opt_model.clone();
                                        let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(prefs));
                                        this.model_input.update(cx, |inp, cx| {
                                            inp.set_text(opt_model.as_deref().unwrap_or(""), window, cx)
                                        });
                                        this.open_select = None;
                                        this.model_menu_profile_id = None;
                                        if selected_sid.is_some() {
                                            if current_profile_id == profile_id {
                                                let _ = this.facade.dispatch(AppIntent::SetModel { model: opt_model });
                                                this.show_toast(
                                                    format!("{profile_name} · {badge_label} (다음 턴부터 적용)"),
                                                    cx,
                                                );
                                            } else {
                                                let _ = this.facade.dispatch(AppIntent::SwitchProvider {
                                                    profile_id: profile_id.clone(),
                                                    model: opt_model,
                                                });
                                                this.show_toast(
                                                    format!("{profile_name} · {badge_label} 전환 요청됨"),
                                                    cx,
                                                );
                                            }
                                        } else {
                                            this.show_toast(format!("{profile_name} · {badge_label}"), cx);
                                        }
                                    },
                                )
                            }))
                            .into_any_element(),
                    );
                    out
                }
            } else {
                let agent = active_agent;
                let agent_label = agent_display_label(agent);
                let short = agent_short_label(agent);
                let presets = models_for_agent(agent);
                vec![
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .px_2()
                                .pt_1()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_muted)
                                .child(agent_label),
                        )
                        .children(presets.iter().enumerate().map(|(m_idx, &(label, val))| {
                            let is_selected = active_model == val
                                || (val.is_none() && active_model.is_none())
                                || (val.is_some_and(is_auto_model) && active_model.is_some_and(is_auto_model));
                            self.select_option(
                                compact,
                                format!("composer-model-0-{m_idx}"),
                                label,
                                is_selected,
                                cx,
                                move |this, window, cx| {
                                    this.draft_agent = agent;
                                    this.draft_profile_id = None;
                                    this.draft_model = val.map(str::to_string);
                                    let mut prefs = this.facade.user_preferences().clone();
                                    prefs.default_agent = agent;
                                    prefs.default_model = val.map(str::to_string);
                                    let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(prefs));
                                    this.model_input.update(cx, |inp, cx| inp.set_text(val.unwrap_or(""), window, cx));
                                    this.open_select = None;
                                    this.model_menu_profile_id = None;
                                    let toast_label = if val.is_some_and(is_auto_model) { "Auto" } else { label };
                                    if selected_sid.is_some() {
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::SetModel { model: val.map(str::to_string) });
                                        this.show_toast(format!("{short} · {toast_label}"), cx);
                                    } else {
                                        this.show_toast(format!("{short} · {toast_label}"), cx);
                                    }
                                },
                            )
                        }))
                        .into_any_element(),
                ]
            };
            deferred(
                div()
                    .id("composer-model-menu")
                    .occlude()
                    .absolute()
                    .bottom_full()
                    .left_0()
                    .right_0()
                    .mb_2()
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .children(provider_groups)
                    .with_spring("anim-composer-model", motion::spring_popover(), |el, v| {
                        let op = v.clamp(0.0, 1.0);
                        el.opacity(op).mb(px(8.0 - 6.0 * (1.0 - op)))
                    }),
            )
            .with_priority(20)
        });

        let input_max_h = if compact && keyboard_open {
            line * 3. + px(12.)
        } else if compact {
            line * 5. + px(16.)
        } else {
            line * 6. + px(16.)
        };

        let action_btn: AnyElement = if session_busy {
            div()
                .id("stop-generation")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap_1p5()
                .when(compact, |d| d.px_3().min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
                .when(!compact, |d| d.px_4().py_1())
                .rounded(px(RADIUS_PILL))
                .border_1()
                .border_color(t.text_danger)
                .bg(t.surface_elevated)
                .text_color(t.text_danger)
                .font_weight(FontWeight::SEMIBOLD)
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(t.surface_strong))
                .active(|s| s.opacity(0.75))
                .child(lucide_icon(LucideIcon::StopSquare, 13.0, t.text_danger))
                .child("중지")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.stop_active_generation(cx);
                }))
                .into_any_element()
        } else {
            self.btn_primary(compact, "send", "전송", cx, |this, window, cx| this.send_message(window, cx))
                .into_any_element()
        };

        let is_dark = self.theme.is_dark;
        let show_native_composer = self.should_show_native_composer();
        let composer_input_slot: AnyElement = {
            #[cfg(target_os = "ios")]
            {
                let _ = input_max_h;
                let h = if keyboard_open { px(52.) } else { px(42.) };
                div()
                    .id("composer")
                    .w_full()
                    .min_w_0()
                    .h(h)
                    .child(
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds, _, _, _| {
                                native_ios_input::sync(
                                    show_native_composer,
                                    f64::from(bounds.origin.x),
                                    f64::from(bounds.origin.y),
                                    f64::from(bounds.size.width),
                                    f64::from(bounds.size.height),
                                    "메시지 또는 작업 지시 입력",
                                    is_dark,
                                );
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element()
            }
            #[cfg(not(target_os = "ios"))]
            {
                let _ = (is_dark, show_native_composer);
                div()
                    .id("composer")
                    .w_full()
                    .min_w_0()
                    .min_h(px(28.))
                    .max_h(input_max_h)
                    .overflow_y_scroll()
                    .track_scroll(&self.composer_scroll)
                    .px_1()
                    .py_0p5()
                    .text_color(t.text_primary)
                    .child(self.composer.clone())
                    .into_any_element()
            }
        };

        div()
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .when(compact, |d| d.px_3().py_2())
            .when(!compact, |d| d.px_4().py_3())
            .bg(t.surface_canvas)
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_3()
                    .py_2p5()
                    .rounded(px(18.))
                    .when(focused, |d| d.border_2().border_color(t.border_focus))
                    .when(!focused, |d| d.border_1().border_color(t.border_strong))
                    .bg(t.surface_panel)
                    .children(favorites_tray)
                    .children(model_menu)
                    .when(!active_employee_bars.is_empty(), |col| {
                        col.child(div().w_full().min_w_0().flex().flex_col().gap_1().children(active_employee_bars))
                    })
                    .when(!self.attached_files.is_empty(), |col| {
                        col.child(
                            div()
                                .id("composer-attachments")
                                .w_full()
                                .min_w_0()
                                .max_h(px(if keyboard_open {
                                    40.
                                } else if compact {
                                    76.
                                } else {
                                    104.
                                }))
                                .overflow_y_scroll()
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .children(self.attached_files.iter().enumerate().map(|(idx, path)| {
                                    let name = display_attachment_name(path);
                                    let path_for_remove = path.clone();
                                    div()
                                        .id(SharedString::from(format!("attached-file-{idx}")))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .max_w(px(if compact { 160. } else { 240. }))
                                        .overflow_hidden()
                                        .px_2p5()
                                        .py_1()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_focus)
                                        .bg(t.surface_elevated)
                                        .text_xs()
                                        .text_color(t.text_primary)
                                        .child(lucide_icon(LucideIcon::FileText, 12.0, t.text_secondary))
                                        .child(div().flex_1().min_w_0().overflow_hidden().truncate().child(name))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("remove-attached-{idx}")))
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .min_w(px(22.))
                                                .min_h(px(22.))
                                                .rounded(px(RADIUS_PILL))
                                                .text_color(t.text_muted)
                                                .cursor_pointer()
                                                .hover(|s| s.text_color(t.text_danger))
                                                .child(lucide_icon(LucideIcon::X, 12.0, t.text_muted))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.attached_files.retain(|p| p != &path_for_remove);
                                                    cx.notify();
                                                })),
                                        )
                                })),
                        )
                    })
                    .when_some(self.selected_employee_target.clone(), |bar, (target_id, target_name)| {
                        let run_id = target_id.clone();
                        let run_name = target_name.clone();
                        bar.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.border_focus)
                                .bg(t.surface_strong)
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_accent)
                                        .truncate()
                                        .child(format!("대상 직원: {target_name} · 추가 프롬프트 입력 후 전송")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            div()
                                                .id("run-selected-emp-now")
                                                .px_2()
                                                .py_0p5()
                                                .rounded(px(RADIUS_PILL))
                                                .border_1()
                                                .border_color(t.border_focus)
                                                .bg(t.surface_elevated)
                                                .text_xs()
                                                .text_color(t.text_primary)
                                                .cursor_pointer()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.selected_employee_target = None;
                                                    let draft = this.composer.read(cx).text().trim().to_string();
                                                    if !draft.is_empty() {
                                                        this.composer.update(cx, |inp, cx| inp.set_text("", window, cx));
                                                    }
                                                    let extra = (!draft.is_empty()).then_some(draft);
                                                    if let Err(err) =
                                                        this.facade.dispatch(AppIntent::RunOfficeScheduleWithPrompt {
                                                            schedule_id: run_id.clone(),
                                                            extra_prompt: extra,
                                                            session_id: this.facade.selected_session(),
                                                        })
                                                    {
                                                        this.show_toast(localize_error_message(&err.to_string()), cx);
                                                    } else {
                                                        this.show_toast(
                                                            format!("'{run_name}' 직원이 작업을 시작했습니다"),
                                                            cx,
                                                        );
                                                    }
                                                    cx.notify();
                                                }))
                                                .child("바로 실행"),
                                        )
                                        .child(
                                            div()
                                                .id("clear-selected-emp")
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded(px(RADIUS_PILL))
                                                .text_xs()
                                                .text_color(t.text_muted)
                                                .cursor_pointer()
                                                .hover(|s| s.text_color(t.text_danger))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.selected_employee_target = None;
                                                    cx.notify();
                                                }))
                                                .child("해제"),
                                        ),
                                ),
                        )
                    })
                    .child(composer_input_slot)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .when(compact, |d| d.gap_1p5())
                            .when(!compact, |d| d.gap_2())
                            .child(
                                div()
                                    .id("toggle-favorites-tray")
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_2p5())
                                    .when(!compact, |d| d.px_2p5().py_1())
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(if self.show_favorites_tray {
                                        t.border_focus
                                    } else {
                                        t.border_subtle
                                    })
                                    .bg(if self.show_favorites_tray { t.surface_strong } else { t.surface_elevated })
                                    .text_xs()
                                    .text_color(if self.show_favorites_tray { t.text_accent } else { t.text_secondary })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.surface_strong))
                                    .active(|s| s.opacity(0.75))
                                    .child("도구")
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_favorites_tray = !this.show_favorites_tray;
                                        if this.show_favorites_tray {
                                            this.open_select = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("attach-media-btn")
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_2p5())
                                    .when(!compact, |d| d.px_2p5().py_1())
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(if !self.attached_files.is_empty() {
                                        t.border_focus
                                    } else {
                                        t.border_subtle
                                    })
                                    .bg(if !self.attached_files.is_empty() {
                                        t.surface_strong
                                    } else {
                                        t.surface_elevated
                                    })
                                    .text_xs()
                                    .text_color(if !self.attached_files.is_empty() {
                                        t.text_accent
                                    } else {
                                        t.text_secondary
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.surface_strong))
                                    .active(|s| s.opacity(0.75))
                                    .child(if self.attached_files.is_empty() {
                                        "+ 첨부".to_string()
                                    } else {
                                        format!("+ 첨부 ({})", self.attached_files.len())
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_attachments(cx);
                                    })),
                            )
                            .when(!compact, |row| row.child(div().flex_1().min_w_0()))
                            .child(
                                div()
                                    .id("composer-model-select")
                                    .when(compact, |d| d.flex_1().min_w_0())
                                    .when(!compact, |d| d.flex_none().max_w(px(220.)))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_2p5())
                                    .when(!compact, |d| d.px_2p5().py_1())
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(if composer_model_open { t.border_focus } else { t.border_subtle })
                                    .bg(t.surface_elevated)
                                    .text_xs()
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.surface_strong))
                                    .active(|s| s.opacity(0.75))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .truncate()
                                            .child(selector_badge_label),
                                    )
                                    .child(div().flex_none().child(lucide_icon(
                                        if composer_model_open {
                                            LucideIcon::ChevronUp
                                        } else {
                                            LucideIcon::ChevronDown
                                        },
                                        12.0,
                                        t.text_secondary,
                                    )))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.open_select == Some("composer-model") {
                                            this.open_select = None;
                                        } else {
                                            this.open_select = Some("composer-model");
                                            this.model_menu_profile_id = None;
                                            this.show_favorites_tray = false;
                                            if this.facade.admin_panel().providers.is_none() {
                                                let _ = this
                                                    .facade
                                                    .dispatch(AppIntent::RefreshAdmin(AdminResource::Providers));
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(action_btn),
                    ),
            )
    }

    // ------------------------------------------------------------ S2 Home Dashboard

    fn home_view(&self, compact: bool, snap: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let filtered_sessions = self.facade.filtered_sessions();
        let pending_count = snap.pending_approvals.len();
        let uncertain_count = snap.uncertain_publishes.len();
        let has_urgent = pending_count > 0 || uncertain_count > 0;

        let card_xl = || {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(t.border_strong)
                .bg(t.surface_elevated)
        };

        let urgent_banner = has_urgent.then(|| {
            let headline = match (uncertain_count, pending_count) {
                (u, p) if u > 0 && p > 0 => format!("긴급 확인 필요: 결과 불명 발행 {u}건 · 승인 대기 {p}건"),
                (u, _) if u > 0 => format!("긴급 확인 필요: 결과 불명 발행 {u}건 — 자동 재발행 금지"),
                (_, p) => format!("승인 대기 {p}건이 확인을 기다리고 있습니다"),
            };
            let dot = if uncertain_count > 0 { t.status_danger } else { t.status_warn };
            div()
                .id("home-urgent-banner")
                .w_full()
                .min_w_0()
                .p_4()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(if uncertain_count > 0 { t.status_danger } else { t.status_warn })
                .bg(t.surface_elevated)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.open_approvals(cx)))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(div().size_2().flex_none().rounded_full().bg(dot))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(headline))
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.text_secondary)
                                .child("눌러서 승인함(S5)으로 이동해 항목을 확인하세요."),
                        ),
                )
                .child(self.btn_primary(compact, "home-open-approvals", "승인함 열기", cx, |this, _, cx| {
                    this.open_approvals(cx)
                }))
        });

        let quick_actions = card_xl()
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child("빠른 시작"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(self.btn_primary(compact, "home-new-chat", "+ 새 세션 시작", cx, |this, _, cx| {
                        this.create_session(cx);
                    }))
                    .child(self.btn_secondary(
                        compact,
                        "home-open-browser",
                        "브라우저 관전",
                        cx,
                        |this, _, cx| {
                            this.open_browser_view(cx);
                        },
                    ))
                    .child(self.btn_secondary(compact, "home-open-settings", "내 설정", cx, |this, _, cx| {
                        this.open_settings(cx);
                    })),
            );

        let sessions_card = card_xl()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(format!("활성 세션 ({})", filtered_sessions.len())),
                    )
                    .child(div().text_xs().text_color(t.text_muted).child(format!("전체 {}개", snap.sessions.len()))),
            )
            .when(filtered_sessions.is_empty(), |d| {
                d.child(
                    div()
                        .py_2()
                        .text_sm()
                        .text_color(t.text_muted)
                        .child("표시할 세션이 없습니다. 위 버튼이나 왼쪽 메뉴에서 새 세션을 시작하세요."),
                )
            })
            .children(filtered_sessions.iter().rev().map(|s| {
                let id = s.id;
                let name = session_display_name(s);
                let (state_text, state_color) = if s.pending_approvals > 0 {
                    (format!("승인 대기 {}건", s.pending_approvals), t.status_warn)
                } else if s.busy {
                    ("실행 중".to_string(), t.status_info)
                } else {
                    ("대기".to_string(), t.status_ok)
                };
                div()
                    .id(SharedString::from(format!("home-session-{id}")))
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_panel)
                    .cursor_pointer()
                    .hover(move |st| st.border_color(t.border_focus))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::SelectSession(id));
                        this.expanded_chat_prompts.clear();
                        this.view = View::Chat;
                        let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(profile_short_label(s.profile_id.as_deref(), s.agent)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .truncate()
                                    .child(name),
                            )
                            .child(div().size_2().flex_none().rounded_full().bg(state_color))
                            .child(div().text_xs().text_color(state_color).child(state_text)),
                    )
                    .child(div().text_xs().text_color(t.text_muted).truncate().child(format!(
                        "모델: {} · 결과물 {}개 · 비용 ${:.3}",
                        model_display_label(s.model.as_deref()),
                        s.artifact_count,
                        s.cost_usd
                    )))
            }));

        let workflows_card = card_xl()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child(format!("워크플로 현황 ({})", snap.workflows.len())),
                    )
                    .child(self.btn_secondary(compact, "home-open-workflows", "전체 보기", cx, |this, _, cx| {
                        this.open_admin(AdminTab::Workflows, cx);
                    })),
            )
            .when(snap.workflows.is_empty(), |d| {
                d.child(
                    div()
                        .py_2()
                        .text_sm()
                        .text_color(t.text_muted)
                        .child("진행 중이거나 최근 완료된 멀티 에이전트 워크플로가 없습니다."),
                )
            })
            .children(snap.workflows.iter().rev().take(5).map(|w| {
                let (status_label, status_color) = match &w.finished {
                    None => ("진행 중".to_string(), t.status_info),
                    Some((true, _)) => ("완료".to_string(), t.status_ok),
                    Some((false, reason)) => {
                        (format!("중단: {}", reason.as_deref().unwrap_or("오류")), t.status_danger)
                    }
                };
                div()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_panel)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().size_2().flex_none().rounded_full().bg(status_color))
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).truncate().child(w.name.clone()))
                    .child(div().text_xs().text_color(t.text_muted).child(format!("단계 {}개", w.steps.len())))
                    .child(div().text_xs().text_color(status_color).child(status_label))
            }));

        div()
            .id("home-view")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .when_some(urgent_banner, |d, b| d.child(b))
            .child(quick_actions)
            .child(sessions_card)
            .child(workflows_card)
            .into_any_element()
    }

    // ------------------------------------------------------------ S5 Approvals & Uncertain Publish Recovery

    fn approvals_view(&self, compact: bool, snap: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let connected = snap.connected;

        let uncertain_section = (!snap.uncertain_publishes.is_empty()).then(|| {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(t.status_warn)
                .bg(t.status_uncertain)
                .text_color(t.text_inverse)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("결과 불명 — 자동 재발행 금지, 원격 확인 필요"),
                        ),
                )
                .child(div().text_xs().text_color(t.text_inverse).child(
                    "발행 요청 후 응답이 끊겼습니다. 중복 게시를 막기 위해 자동 재시도하지 않습니다. 원격 채널에서 게시 여부를 직접 확인한 뒤 해제하세요.",
                ))
                .children(snap.uncertain_publishes.iter().enumerate().map(|(idx, u)| {
                    let uid = u.id.clone();
                    let rev_short: String = u.revision_hash.chars().take(12).collect();
                    div()
                        .w_full()
                        .min_w_0()
                        .p_3()
                        .rounded(px(RADIUS_CARD_LG))
                        .border_1()
                        .border_color(t.border_strong)
                        .bg(t.surface_elevated)
                        .text_color(t.text_primary)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!("{} · {}", u.channel, u.account_alias)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(MONO)
                                        .text_color(t.text_muted)
                                        .child(format!("rev:{rev_short}")),
                                ),
                        )
                        .child(div().text_sm().text_color(t.text_secondary).child(u.summary.clone()))
                        .child(div().flex().flex_wrap().gap_2().min_w_0().child(self.btn_secondary(
                            compact,
                            format!("uncertain-resolve-{idx}"),
                            "원격 확인 완료 (목록에서 해제)",
                            cx,
                            move |this, _, cx| {
                                this.facade.resolve_uncertain_publish(&uid);
                                this.show_toast("결과 불명 항목을 확인 완료 처리했습니다", cx);
                            },
                        )))
                }))
        });

        let pending_cards: Vec<AnyElement> = snap
            .pending_approvals
            .iter()
            .enumerate()
            .map(|(idx, card)| {
                let req = &card.request;
                let risk_color = match req.risk {
                    Risk::Low => t.status_ok,
                    Risk::Medium => t.status_warn,
                    Risk::High => t.status_danger,
                };
                let risk_label = match req.risk {
                    Risk::Low => "위험도 낮음",
                    Risk::Medium => "위험도 보통",
                    Risk::High => "위험도 높음",
                };
                let (title, target) = friendly_approval_title(req);
                let aid = req.approval_id;
                let expanded = self.expanded_approvals.contains(&aid);
                let ttl_hint = approval_ttl_hint(req.expires_at);
                let always_ask = !allows_session_approval(req);
                let warning_text = req.warning.clone();
                let sid = card.session_id;
                let (r1, r2, r3) = (req.clone(), req.clone(), req.clone());

                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded(px(RADIUS_CARD_XL))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().size_2().flex_none().rounded_full().bg(risk_color))
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(title))
                            .child(div().text_xs().text_color(risk_color).child(risk_label))
                            .when_some(ttl_hint, |d, hint| {
                                d.child(div().text_xs().text_color(t.text_muted).child(hint))
                            })
                            .child(div().flex_1().min_w_0())
                            .child(self.chip(
                                compact,
                                format!("s5-open-session-{idx}"),
                                "세션 보기",
                                false,
                                cx,
                                move |this, _, cx| {
                                    let _ = this.facade.dispatch(AppIntent::SelectSession(sid));
                                    this.expanded_chat_prompts.clear();
                                    this.view = View::Chat;
                                    let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                                    this.scroll.scroll_to_bottom();
                                    cx.notify();
                                },
                            )),
                    )
                    .when_some(warning_text, |d, warn| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.status_warn)
                                .bg(t.surface_panel)
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .text_color(t.text_primary)
                                .child(lucide_icon(LucideIcon::ShieldCheck, 14.0, t.status_warn))
                                .child(warn),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .text_sm()
                            .font_family(MONO)
                            .text_color(t.text_primary)
                            .child(target),
                    )
                    .child(div().flex().flex_wrap().items_center().gap_2().min_w_0().child(self.chip(
                        compact,
                        format!("s5-detail-toggle-{idx}"),
                        if expanded { "기술 상세 접기 ▴" } else { "기술 상세 보기 ▾" },
                        expanded,
                        cx,
                        move |this, _, cx| {
                            if !this.expanded_approvals.remove(&aid) {
                                this.expanded_approvals.insert(aid);
                            }
                            cx.notify();
                        },
                    )))
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_3()
                                .rounded(px(RADIUS_INPUT_MD))
                                .bg(t.surface_code)
                                .text_xs()
                                .font_family(MONO)
                                .text_color(t.text_secondary)
                                .child(format!("approval_id: {}", req.approval_id))
                                .child(format!("tool: {}", req.tool))
                                .child(format!("action_hash: {}", req.action_hash))
                                .child(format!("{:#}", req.input)),
                        )
                    })
                    .when(always_ask, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(t.text_muted)
                                .child("보안 정책상 이 작업은 1회 승인만 허용됩니다 (세션 동안 승인 불가)."),
                        )
                    })
                    .when(!connected, |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px_3()
                                .py_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.border_strong)
                                .bg(t.surface_panel)
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_sm()
                                .text_color(t.text_primary)
                                .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                                .child("오프라인 상태에서는 승인할 수 없습니다 (재연결 대기 중)"),
                        )
                    })
                    .when(connected, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .min_w_0()
                                .child(self.btn_primary(
                                    compact,
                                    format!("s5-ok-{idx}"),
                                    "1회 승인",
                                    cx,
                                    move |this, _, _| this.respond(&r1, ApprovalResponse::ApproveOnce),
                                ))
                                .when(!always_ask, |row| {
                                    row.child(self.btn_secondary(
                                        compact,
                                        format!("s5-ses-{idx}"),
                                        "세션 동안 승인",
                                        cx,
                                        move |this, _, _| this.respond(&r2, ApprovalResponse::ApproveForSession),
                                    ))
                                })
                                .child(self.btn_danger_outline(
                                    compact,
                                    format!("s5-no-{idx}"),
                                    "거절",
                                    cx,
                                    move |this, _, _| this.respond(&r3, ApprovalResponse::Reject { reason: None }),
                                )),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .id("approvals-view")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .when_some(uncertain_section, |d, u| d.child(u))
            .when(pending_cards.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .p_4()
                        .rounded(px(RADIUS_CARD_XL))
                        .border_1()
                        .border_color(t.border_subtle)
                        .bg(t.surface_panel)
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_primary)
                                .child("대기 중인 승인 요청이 없습니다"),
                        )
                        .child(div().text_sm().text_color(t.text_secondary).child(
                            "로그인 자동 입력, 블로그 최종 발행, 민감 도구 실행 등 사람 확인이 필요한 작업이 발생하면 이곳에 모입니다.",
                        )),
                )
            })
            .children(pending_cards)
            .into_any_element()
    }

    // ------------------------------------------------------------ S6 Live Browser Spectator

    /// Decodes a new frame once and frees the previous one from the GPU atlas, so a
    /// 4 frames/s stream doesn't pile up decoded images (`UX-10@1`).
    // ponytail: decodes on the UI thread (~ms per 960px JPEG); move off-thread if it janks.
    fn sync_live_frame(&mut self, mv: &MediaViewVm, window: &mut Window, cx: &mut Context<Self>) {
        let want = mv.frame.as_ref().map(|_| mv.frame_seq);
        if self.live_frame.as_ref().map(|f| f.0) == want {
            return;
        }
        if let Some((_, old, _)) = self.live_frame.take() {
            cx.drop_image(old, Some(window));
        }
        let Some(b64) = &mv.frame else { return };
        use base64::Engine as _;
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) else { return };
        let ratio = aspect_ratio(&bytes);
        if let Ok(im) = Image::from_bytes(ImageFormat::Jpeg, bytes).to_image_data(cx.svg_renderer()) {
            self.live_frame = Some((mv.frame_seq, im, ratio));
        }
    }

    fn browser_view(&self, compact: bool, snap: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let mv = &snap.media_view;
        let frame = self.live_frame.as_ref().filter(|_| mv.state == MediaViewState::Streaming);
        let state_dot = match (mv.state, frame) {
            (MediaViewState::Streaming, Some(_)) => t.status_ok,
            (MediaViewState::Connecting, _) | (MediaViewState::Streaming, None) => t.status_info,
            (MediaViewState::Idle, _) => t.text_muted,
        };
        let tab_label = if mv.tab_label.is_empty() { "관전 중인 탭 없음" } else { mv.tab_label.as_str() };

        let header_card = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded(px(RADIUS_CARD_XL))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_elevated)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(div().size_2().flex_none().rounded_full().bg(state_dot))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(mv.state.label()))
                    .child(
                        div()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .rounded(px(RADIUS_PILL))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_strong)
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child("보기 전용"),
                    ),
            )
            .child(
                div().min_w_0().text_sm().text_color(t.text_primary).truncate().child(format!("작업 탭: {tab_label}")),
            )
            .when(!mv.url.is_empty(), |d| {
                d.child(div().min_w_0().text_xs().text_color(t.text_muted).truncate().child(mv.url.clone()))
            });

        let stage: AnyElement = match (mv.state, frame) {
            (MediaViewState::Streaming, Some((_, im, ratio))) => div()
                .w_full()
                .min_w_0()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(t.border_strong)
                .overflow_hidden()
                .child(sized_img((im.clone(), *ratio), px(1280.)))
                .into_any_element(),
            (MediaViewState::Idle, _) => div()
                .w_full()
                .min_w_0()
                .min_h(px(240.))
                .p_6()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(t.border_subtle)
                .bg(t.surface_panel)
                .flex()
                .flex_col()
                .justify_center()
                .gap_3()
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child("관전 중인 탭 없음"))
                .child(div().text_sm().text_color(t.text_secondary).child(
                    "에이전트가 웹(ego-browser) 작업을 시작하면 그 작업 탭 화면이 여기에 보기 전용으로 표시됩니다.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .min_w_0()
                        .child(self.btn_primary(
                            compact,
                            "s6-start-web",
                            "+ 새 웹 작업 시작",
                            cx,
                            |this, _, cx| {
                                this.create_session_with_mode(SessionMode::BrowserTask, cx);
                            },
                        ))
                        .child(self.btn_secondary(
                            compact,
                            "s6-go-chat",
                            "대화로 돌아가기",
                            cx,
                            |this, _, cx| {
                                this.view = View::Chat;
                                let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                                cx.notify();
                            },
                        )),
                )
                .into_any_element(),
            _ => div()
                .w_full()
                .min_w_0()
                .min_h(px(240.))
                .p_6()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(t.border_subtle)
                .bg(t.surface_panel)
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(t.text_secondary)
                .child("작업 탭 화면을 불러오는 중")
                .into_any_element(),
        };

        div()
            .id("browser-view")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .child(header_card)
            .child(stage)
            .into_any_element()
    }

    // ------------------------------------------------------------ Personal Settings Sheet

    fn settings_view(&self, compact: bool, connected: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let prefs = self.facade.user_preferences().clone();
        let overview = self.facade.overview();
        let admin = self.facade.admin_panel();
        let favorites = self.facade.prompt_favorites();

        let card_box = || {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .when(compact, |d| d.p_3())
                .when(!compact, |d| d.p_4())
                .rounded(px(RADIUS_CARD_LG))
                .border_1()
                .border_color(t.border_strong)
                .bg(t.surface_elevated)
        };

        // 1. 화면 · 알림
        let appearance_card = {
            let p_notif = prefs.clone();
            card_box()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("1. 화면 · 알림"))
                .child(
                    self.select_dropdown(
                        compact,
                        "pref-theme",
                        "화면 테마",
                        prefs.appearance.label(),
                        [AppearanceMode::System, AppearanceMode::Light, AppearanceMode::Dark]
                            .into_iter()
                            .map(|mode| (mode.label().to_string(), prefs.appearance == mode, mode))
                            .collect(),
                        cx,
                        |this, mode, window, cx| {
                            this.set_appearance(mode, window, cx);
                            this.show_toast(format!("화면 테마: {}", mode.label()), cx);
                        },
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(div().text_sm().text_color(t.text_secondary).child("승인·완료 알림:"))
                        .child(self.chip(
                            compact,
                            "pref-notif-toggle",
                            if prefs.notifications_enabled { "알림 켜짐" } else { "알림 꺼짐" },
                            prefs.notifications_enabled,
                            cx,
                            move |this, _, cx| {
                                let mut next = p_notif.clone();
                                next.notifications_enabled = !next.notifications_enabled;
                                let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(next));
                                cx.notify();
                            },
                        ))
                        .child(self.btn_secondary(
                            compact,
                            "pref-test-notif",
                            "테스트 알림 보내기",
                            cx,
                            |this, _, cx| {
                                native_notifications::send_local_notification(
                                    "PAO 테스트 알림",
                                    "승인 및 작업 완료 알림이 정상 동작합니다.",
                                );
                                this.show_toast("테스트 알림 전송됨", cx);
                            },
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("앱 활성/로컬 알림 한정 (백그라운드 APNs/FCM 미지원)"),
                )
        };

        // Auto 모델 라우팅 설정 (`ORCH-09`, `ORCH-10`)
        let routing_card = {
            let routing_base = prefs.routing_preferences();
            let routing_for_plan = routing_base.clone();
            let routing_for_compact = routing_base.clone();
            let routing_for_threshold = routing_base.clone();
            let routing_for_cross = routing_base.clone();
            let connected_providers: Vec<(String, String)> = self
                .facade
                .connected_providers()
                .into_iter()
                .map(|p| (p.id.clone(), provider_display_name(p).to_string()))
                .collect();
            let priority_snapshot = routing_base.cross_platform_priority.clone();
            let priority_len = priority_snapshot.len();
            let priority_rows: Vec<AnyElement> = if prefs.cross_platform_fallback {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (rank, pid) in priority_snapshot.iter().enumerate() {
                    let pname = connected_providers
                        .iter()
                        .find(|(id, _)| id == pid)
                        .map(|(_, name)| name.clone())
                        .unwrap_or_else(|| pid.clone());
                    let r_remove = routing_base.clone();
                    let r_up = routing_base.clone();
                    let r_down = routing_base.clone();
                    let pid_remove = pid.clone();
                    let pid_up = pid.clone();
                    let pid_down = pid.clone();
                    rows.push(
                        div()
                            .id(SharedString::from(format!("fallback-priority-row-{rank}")))
                            .w_full()
                            .min_w_0()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_accent)
                                    .child(format!("#{}", rank + 1)),
                            )
                            .child(div().flex_1().min_w_0().text_sm().text_color(t.text_primary).child(pname))
                            .when(rank > 0, |row| {
                                row.child(self.btn_secondary(
                                    compact,
                                    format!("fallback-up-{rank}"),
                                    "위로",
                                    cx,
                                    move |this, _, cx| {
                                        let mut next = r_up.clone();
                                        next.cross_platform_priority =
                                            reorder_fallback_priority(&next.cross_platform_priority, &pid_up, true);
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                        cx.notify();
                                    },
                                ))
                            })
                            .when(rank + 1 < priority_len, |row| {
                                row.child(self.btn_secondary(
                                    compact,
                                    format!("fallback-down-{rank}"),
                                    "아래로",
                                    cx,
                                    move |this, _, cx| {
                                        let mut next = r_down.clone();
                                        next.cross_platform_priority =
                                            reorder_fallback_priority(&next.cross_platform_priority, &pid_down, false);
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(self.chip(
                                compact,
                                format!("fallback-remove-{rank}"),
                                "제외",
                                true,
                                cx,
                                move |this, _, cx| {
                                    let mut next = r_remove.clone();
                                    next.cross_platform_priority =
                                        toggle_fallback_priority(&next.cross_platform_priority, &pid_remove);
                                    let _ =
                                        this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                    cx.notify();
                                },
                            ))
                            .into_any_element(),
                    );
                }
                for (c_idx, (cid, cname)) in connected_providers.iter().enumerate() {
                    if priority_snapshot.iter().any(|p| p == cid) {
                        continue;
                    }
                    let r_add = routing_base.clone();
                    let cid_add = cid.clone();
                    rows.push(
                        div()
                            .id(SharedString::from(format!("fallback-candidate-row-{c_idx}")))
                            .w_full()
                            .min_w_0()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_elevated)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().text_sm().text_color(t.text_secondary).child(cname.clone()))
                            .child(self.chip(
                                compact,
                                format!("fallback-add-{c_idx}"),
                                "허용 추가",
                                false,
                                cx,
                                move |this, _, cx| {
                                    let mut next = r_add.clone();
                                    next.cross_platform_priority =
                                        toggle_fallback_priority(&next.cross_platform_priority, &cid_add);
                                    let _ =
                                        this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                    cx.notify();
                                },
                            ))
                            .into_any_element(),
                    );
                }
                if rows.is_empty() {
                    rows.push(
                        div()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child("연결 및 게이트 검증을 통과한 AI 플랫폼이 없습니다 (AI 관리 > 프로바이더 확인)")
                            .into_any_element(),
                    );
                }
                rows
            } else {
                Vec::new()
            };

            card_box()
                .id("settings-routing-card")
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Auto 모델 라우팅 설정"))
                .child(div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2().child(self.chip(
                    compact,
                    "pref-complex-plan-confirm",
                    if prefs.complex_plan_confirm {
                        "복합 작업 실행 전 계획표 확인: 켜짐"
                    } else {
                        "복합 작업 실행 전 계획표 확인: 꺼짐"
                    },
                    prefs.complex_plan_confirm,
                    cx,
                    move |this, _, cx| {
                        let mut next = routing_for_plan.clone();
                        next.complex_plan_confirm = !next.complex_plan_confirm;
                        let _ = this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("복합 요청 시 단계·역할·모델 계획표를 먼저 표시하고 실행 승인을 받습니다 (기본 켜짐)."),
                )
                .child(div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2().child(self.chip(
                    compact,
                    "pref-auto-compact-enabled",
                    if prefs.auto_compact_enabled {
                        "긴 대화 자동 70% 압축: 켜짐"
                    } else {
                        "긴 대화 자동 70% 압축: 꺼짐"
                    },
                    prefs.auto_compact_enabled,
                    cx,
                    move |this, _, cx| {
                        let mut next = routing_for_compact.clone();
                        next.auto_compact_enabled = !next.auto_compact_enabled;
                        let _ = this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                        cx.notify();
                    },
                )))
                .when(prefs.auto_compact_enabled, |col| {
                    let presets: &[(&str, u32)] = &[
                        ("16,000자 (빠름)", 16_000),
                        ("24,000자 (기본)", 24_000),
                        ("40,000자 (여유)", 40_000),
                    ];
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .child(div().text_xs().text_color(t.text_secondary).child("압축 임계치:"))
                            .children(presets.iter().map(|&(label, chars)| {
                                let active = prefs.auto_compact_threshold_chars == chars;
                                let base = routing_for_threshold.clone();
                                self.chip(
                                    compact,
                                    format!("pref-auto-compact-threshold-{chars}"),
                                    label,
                                    active,
                                    cx,
                                    move |this, _, cx| {
                                        let mut next = base.clone();
                                        next.auto_compact_threshold_chars = chars;
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                        cx.notify();
                                    },
                                )
                            })),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("임계치 초과 시 중간 대화 핵심을 구조화해 맨 앞에 고정하고 최근 6개 메시지는 원문 유지합니다. 완료 시 상단 알림으로 안내합니다."),
                )
                .child(div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2().child(self.chip(
                    compact,
                    "pref-cross-platform-fallback",
                    if prefs.cross_platform_fallback {
                        "플랫폼 소진 시 교차 AI 자동 폴백 (Opt-in): 켜짐"
                    } else {
                        "플랫폼 소진 시 교차 AI 자동 폴백 (Opt-in): 꺼짐"
                    },
                    prefs.cross_platform_fallback,
                    cx,
                    move |this, _, cx| {
                        let mut next = routing_for_cross.clone();
                        next.cross_platform_fallback = !next.cross_platform_fallback;
                        let _ = this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(if prefs.cross_platform_fallback { t.text_warn } else { t.text_muted })
                        .child(
                            "기본 꺼짐 · 켠 경우에만 선택한 우선순위의 다른 승인·연결 AI로 맥락을 이어받아 전환합니다",
                        ),
                )
                .when(prefs.cross_platform_fallback, |card| {
                    card.child(
                        div()
                            .id("cross-platform-priority-list")
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_secondary)
                                    .child("교차 폴백 허용 플랫폼 우선순위"),
                            )
                            .children(priority_rows),
                    )
                })
        };

        // 2-B. AI API 키 설정 (클로드 · 제미나이 · Raon · 코덱스/OpenAI Direct API)
        let api_keys_card = {
            let is_owner = self.facade.is_owner();
            let providers_snap = self
                .facade
                .admin_panel()
                .providers
                .as_ref()
                .map(|list| list.to_vec())
                .unwrap_or_default();
            let api_specs: &[(&'static str, &'static str, &'static str)] = &[
                ("anthropic-direct", "클로드 API (Anthropic)", "ANTHROPIC_API_KEY"),
                ("google-direct", "제미나이 API (Google Gemini)", "GOOGLE_API_KEY"),
                ("raon-direct", "Raon API (Krafton)", "RAON_API_KEY"),
                ("openai-direct", "코덱스 API (OpenAI)", "OPENAI_API_KEY"),
            ];
            let mut rows: Vec<AnyElement> = Vec::with_capacity(api_specs.len());
            for &(profile_id, label, env_hint) in api_specs {
                let prov = providers_snap.iter().find(|p| p.id == profile_id);
                let is_configured = prov.is_some_and(|p| p.connected);
                let status_text = prov
                    .and_then(|p| p.connection_reason.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if is_configured { "설정됨" } else { "미설정" })
                    .to_string();
                let input_entity = self.api_key_inputs.get(profile_id).cloned();
                let mut row = div()
                    .id(SharedString::from(format!("settings-api-key-row-{profile_id}")))
                    .w_full()
                    .min_w_0()
                    .p_2p5()
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(if is_configured { t.border_focus } else { t.border_subtle })
                    .bg(t.surface_panel)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(label))
                                    .child(div().text_xs().text_color(t.text_muted).child(env_hint)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_configured { t.text_accent } else { t.text_muted })
                                    .child(if is_configured {
                                        format!("연결됨 · {status_text}")
                                    } else {
                                        format!("미설정 · {status_text}")
                                    }),
                            ),
                    );
                if is_owner
                    && let Some(input) = input_entity
                {
                    let input_for_save = input.clone();
                    row = row.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(self.field(&input, window, cx)))
                            .child(self.btn_primary(
                                compact,
                                format!("settings-api-key-save-{profile_id}"),
                                "저장",
                                cx,
                                move |this, window, cx| {
                                    let key = input_for_save.read(cx).text().trim().to_string();
                                    if key.is_empty() {
                                        this.show_toast("API 키를 입력해 주세요", cx);
                                        return;
                                    }
                                    match this.facade.dispatch(AppIntent::SaveProviderApiKey {
                                        profile_id: profile_id.to_string(),
                                        api_key: key,
                                    }) {
                                        Ok(_) => {
                                            input_for_save.update(cx, |inp, cx| inp.set_text("", window, cx));
                                            this.show_toast(format!("{label} 키를 암호화 볼트에 저장했습니다"), cx);
                                        }
                                        Err(err) => this.show_toast(localize_error_message(&err.to_string()), cx),
                                    }
                                    cx.notify();
                                },
                            ))
                            .when(is_configured, |bar| {
                                bar.child(self.btn_secondary(
                                    compact,
                                    format!("settings-api-key-delete-{profile_id}"),
                                    "삭제",
                                    cx,
                                    move |this, _, cx| {
                                        match this.facade.dispatch(AppIntent::SaveProviderApiKey {
                                            profile_id: profile_id.to_string(),
                                            api_key: String::new(),
                                        }) {
                                            Ok(_) => this.show_toast(format!("{label} 키를 삭제했습니다"), cx),
                                            Err(err) => this.show_toast(localize_error_message(&err.to_string()), cx),
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                    );
                }
                rows.push(row.into_any_element());
            }
            card_box()
                .id("settings-api-keys-card")
                .child(div().font_weight(FontWeight::SEMIBOLD).child("AI API 키 설정"))
                .child(div().text_xs().text_color(t.text_muted).child(if is_owner {
                    "클로드 · 제미나이 · Raon · 코덱스(OpenAI) API 키를 암호화 볼트에 안전하게 저장합니다. 저장 즉시 모델 선택 메뉴에 연결됩니다."
                } else {
                    "보안상 API 키 등록·삭제는 Mac 본체 앱의 내 설정에서만 가능합니다."
                }))
                .children(rows)
        };

        // 3. 내 저장 프롬프트 (`PromptFavorite`) 관리
        let favorites_card = card_box()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("3. 내 저장 프롬프트 (PromptFavorite) 관리"))
            .child(div().text_xs().text_color(t.text_secondary).child(
                "POL-UI-03: API 키(sk-ant-), Bearer 토큰, 비밀번호(password=) 등 비밀은 저장할 수 없으며, 즐겨찾기 클릭 시 자동 전송하지 않고 입력창에만 삽입합니다.",
            ))
            .when(!connected, |d| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_INPUT_MD))
                        .border_1()
                        .border_color(t.border_strong)
                        .bg(t.surface_panel)
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(t.text_primary)
                        .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                        .child("오프라인 상태 주의: 현재 변경 사항은 이 기기에만 임시 유지되며 호스트 재연결 전까지 동기화되지 않습니다."),
                )
            })
            .when_some(self.favorite_error.clone(), |d, err| {
                d.child(div().text_xs().text_color(t.text_danger).child(err))
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(RADIUS_INPUT_MD))
                    .bg(t.surface_panel)
                    .child(div().text_xs().text_color(t.text_muted).child("새 프롬프트 추가"))
                    .child(self.field(&self.fav_label_input, window, cx))
                    .child(self.multiline_field(
                        "fav-body-scroll",
                        &self.fav_body_input,
                        window,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().flex_1().min_w_0())
                            .child(self.btn_secondary(
                                compact,
                                "fav-pull-composer",
                                "현재 입력창 초안 가져오기",
                                cx,
                                |this, window, cx| {
                                    #[cfg(target_os = "ios")]
                                    let draft = native_ios_input::get_text();
                                    #[cfg(not(target_os = "ios"))]
                                    let draft = this.composer.read(cx).text().to_string();
                                    this.fav_body_input.update(cx, |i, cx| i.set_text(&draft, window, cx));
                                    cx.notify();
                                },
                            ))
                            .child(self.btn_primary(
                                compact,
                                "fav-add-submit",
                                "+ 프롬프트 추가",
                                cx,
                                |this, window, cx| this.add_favorite_from_settings(window, cx),
                            )),
                    ),
            )
            .children(favorites.into_iter().map(|fav| {
                let (id_pin, id_del, body_ins) = (fav.id.clone(), fav.id.clone(), fav.body.clone());
                let pin_badge = if fav.pinned { "[고정] " } else { "" };
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_2()
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{pin_badge}{}", fav.label)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(self.chip(
                                        compact,
                                        format!("fav-insert-{}", fav.id),
                                        "입력창에 넣기",
                                        false,
                                        cx,
                                        move |this, window, cx| {
                                            this.insert_into_composer(&body_ins, window, cx);
                                        },
                                    ))
                                    .child(
                                        div()
                                            .id(format!("fav-pin-{}", fav.id))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(compact, |d| {
                                                d.w(px(TOUCH_TARGET_MIN_COMPACT)).h(px(TOUCH_TARGET_MIN_COMPACT))
                                            })
                                            .when(!compact, |d| d.p_1())
                                            .rounded(px(RADIUS_PILL))
                                            .border_1()
                                            .border_color(if fav.pinned { t.accent_primary } else { t.border_strong })
                                            .bg(if fav.pinned { t.surface_strong } else { t.surface_panel })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.surface_strong))
                                            .active(|s| s.opacity(0.72))
                                            .child(lucide_icon(
                                                if fav.pinned { LucideIcon::Pin } else { LucideIcon::PinOff },
                                                14.0,
                                                if fav.pinned { t.text_accent } else { t.text_secondary },
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let intent = AppIntent::TogglePromptFavoritePin { id: id_pin.clone() };
                                                let _ = this.facade.dispatch(intent);
                                                cx.notify();
                                            })),
                                    )
                                    .child(self.confirm_danger_btn(
                                        compact,
                                        format!("fav-del-{}", fav.id),
                                        "삭제",
                                        "정말 삭제",
                                        ConfirmAction::DeleteFavorite(fav.id.clone()),
                                        cx,
                                        move |this, _, cx| {
                                            let intent = AppIntent::DeletePromptFavorite { id: id_del.clone() };
                                            let _ = this.facade.dispatch(intent);
                                            this.show_toast("즐겨찾기에서 삭제됨", cx);
                                        },
                                    )),
                            ),
                    )
                    .child(div().w_full().min_w_0().text_xs().text_color(t.text_secondary).child(fav.body))
            }));

        // 4. 브라우저 관전(S6) 데이터 절약
        let cellular_card = {
            let p_cell = prefs.clone();
            card_box()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("4. 브라우저 관전(S6) 데이터 절약"),
                )
                .child(div().w_full().flex().flex_wrap().items_center().gap_2().min_w_0().child(self.chip(
                    compact,
                    "pref-cellular-fallback",
                    if prefs.cellular_preview_fallback {
                        "셀룰러 데이터 절약: 켜짐"
                    } else {
                        "셀룰러 데이터 절약: 꺼짐"
                    },
                    prefs.cellular_preview_fallback,
                    cx,
                    move |this, _, cx| {
                        let mut next = p_cell.clone();
                        next.cellular_preview_fallback = !next.cellular_preview_fallback;
                        let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(next));
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("셀룰러 연결 시 저대역폭 암호화 프리뷰로 트래픽을 절약합니다."),
                )
        };

        // 5. 연결 · 허용 계정 요약 (읽기 전용)
        let role_summary = if IS_REMOTE_IOS {
            "원격 기기 (Role::Device · Noise IK 종단간 암호화)"
        } else {
            "데스크톱 클라이언트 (Mac Host 연결)"
        };
        let conn_label = if overview.connected {
            "연결됨".to_string()
        } else if overview.status.is_empty() {
            "연결 대기 중".to_string()
        } else {
            format!("오프라인/재연결 중 ({})", overview.status)
        };
        let accounts_list: Vec<AnyElement> = match admin.accounts {
            Some(accs) if !accs.is_empty() => accs
                .iter()
                .map(|acc| {
                    div()
                        .id(SharedString::from(format!("settings-account-row-{}", acc.id)))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .py_1p5()
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("{} · {}", acc.service, acc.alias)),
                        )
                        .child(div().w_full().min_w_0().text_xs().text_color(t.text_muted).child(format!(
                            "용도: {} · 허용 Origin: {}",
                            acc.purpose,
                            acc.allowed_origins.join(", ")
                        )))
                        .into_any_element()
                })
                .collect(),
            _ => vec![
                div()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child("등록된 허용 계정 별칭이 없거나 아직 조회되지 않았습니다.")
                    .into_any_element(),
            ],
        };

        let connection_card = card_box()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("5. 연결 · 허용 계정 요약 (읽기 전용)"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().size_2().flex_none().rounded_full().bg(if overview.connected {
                        t.status_ok
                    } else {
                        t.status_warn
                    }))
                    .child(format!("연결 상태: {conn_label}")),
            )
            .child(div().text_xs().text_color(t.text_secondary).child(format!("현재 실행 권한: {role_summary}")))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .when(compact, |d| d.flex_col().items_stretch())
                    .when(!compact, |d| d.items_center())
                    .gap_2()
                    .mt_1()
                    .child(
                        div()
                            .when(compact, |d| d.w_full())
                            .when(!compact, |d| d.flex_1())
                            .min_w_0()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(
                                "허용 계정 별칭 (비밀번호는 Mac Host vault.enc에만 보관되며 단말에 노출되지 않습니다)",
                            ),
                    )
                    .child(
                        self.btn_secondary(
                            compact,
                            "refresh-settings-accounts",
                            "계정 새로고침",
                            cx,
                            |this, _, _| {
                                let _ = this.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Accounts));
                            },
                        )
                        .when(compact, |b| b.w_full()),
                    ),
            )
            .children(accounts_list);

        div()
            .id("settings")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(22.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(t.text_primary)
                            .child("내 설정"),
                    )
                    .child(self.btn_secondary(
                        compact,
                        "settings-top-close",
                        "이전 화면으로 돌아가기",
                        cx,
                        |this, _, cx| this.close_settings(cx),
                    )),
            )
            .child(appearance_card)
            .child(routing_card)
            .child(api_keys_card)
            .child(favorites_card)
            .child(cellular_card)
            .child(connection_card)
            .into_any_element()
    }

    // ------------------------------------------------------------ artifacts

    fn artifacts(
        &self,
        compact: bool,
        session: &ActiveSessionVm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let sel_bg = t.selection_bg();
        let sid = session.summary.id;
        let agent_name = agent_display_label(session.summary.agent);
        let shown = self.artifact.clone();
        let content = self.facade.admin_panel().artifact.as_ref();
        let viewer: AnyElement = match &shown {
            None => div().text_color(t.text_muted).child("목록에서 결과물을 고르세요.").into_any_element(),
            Some(p) => match self.images.get(p) {
                Some(im) => sized_img(im.clone(), px(1600.)).into_any_element(),
                None => match content {
                    Some(c) if c.text.is_some() => {
                        let full_text = c.text.clone().unwrap_or_default();
                        let copy_text = full_text.clone();
                        let text_sel = selectable_text(
                            SharedString::from(format!("sel-artifact-viewer-{}", p.display())),
                            full_text,
                            vec![],
                            sel_bg,
                            window,
                            cx,
                        );
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .when(c.truncated, |d| {
                                        d.child(
                                            div()
                                                .text_xs()
                                                .text_color(t.text_warn)
                                                .child("앞부분만 표시합니다 (256KB)"),
                                        )
                                    })
                                    .child(div().flex_1().min_w_0())
                                    .child(self.copy_button(compact, "copy-artifact-text", copy_text, cx)),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(RADIUS_INPUT_MD))
                                    .bg(t.surface_code)
                                    .text_sm()
                                    .font_family(MONO)
                                    .child(text_sel),
                            )
                            .into_any_element()
                    }
                    Some(c) if c.truncated => {
                        div().text_color(t.text_warn).child("이미지가 너무 커서 미리 볼 수 없습니다").into_any_element()
                    }
                    _ => match self.facade.admin_panel().error {
                        Some(e) => div()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(t.text_danger)
                            .child(localize_error_message(e))
                            .into_any_element(),
                        None => div().text_color(t.text_muted).child("불러오는 중…").into_any_element(),
                    },
                },
            },
        };
        let mut list = vec![];
        for (i, p) in session.artifacts.iter().rev().enumerate() {
            let path = p.clone();
            let active = shown.as_ref() == Some(p);
            let confirming = self.confirm_delete.as_ref() == Some(p);
            let (del, ask) = (p.clone(), p.clone());
            let row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(RADIUS_INPUT_MD))
                .text_sm()
                .when(active, |d| d.bg(t.surface_strong))
                .child(
                    div()
                        .id(SharedString::from(format!("art{i}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .when(compact, |d| d.flex_col().gap_0p5())
                        .when(!compact, |d| d.gap_2())
                        .cursor_pointer()
                        .child(div().min_w_0().truncate().child(file_name(p)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(t.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_start()
                                .child(p.display().to_string()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.artifact = Some(path.clone());
                            this.confirm_delete = None;
                            this.facade.clear_admin_artifact();
                            if image_format(&path).is_some() {
                                this.request_image(sid, &path);
                            } else {
                                let _ = this
                                    .facade
                                    .dispatch(AppIntent::ReadArtifact { session_id: sid, path: path.clone() });
                            }
                            cx.notify();
                        })),
                );
            // Deleting removes the real file: ask once more before sending.
            let row = if confirming {
                row.child(self.btn_danger_outline(
                    compact,
                    format!("art-del-ok{i}"),
                    "정말 삭제",
                    cx,
                    move |this, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::DeleteArtifact { session_id: sid, path: del.clone() });
                        this.confirm_delete = None;
                        cx.notify();
                    },
                ))
                .child(self.btn_secondary(
                    compact,
                    format!("art-del-no{i}"),
                    "취소",
                    cx,
                    |this, _, cx| {
                        this.confirm_delete = None;
                        cx.notify();
                    },
                ))
            } else {
                row.child(self.chip(compact, format!("art-del{i}"), "삭제", false, cx, move |this, _, cx| {
                    this.confirm_delete = Some(ask.clone());
                    cx.notify();
                }))
            };
            list.push(row);
        }
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(session.artifacts.is_empty(), |d| {
                        d.child(div().text_sm().text_color(t.text_muted).child(format!(
                            "아직 결과물이 없습니다. {agent_name}가 만든 파일과 브라우저 스크린샷이 여기에 모입니다."
                        )))
                    })
                    .children(list),
            )
            .child(div().id("viewer").flex_1().min_w_0().min_h_0().overflow_y_scroll().child(viewer))
    }

    // ------------------------------------------------------------ admin

    fn admin(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let body: AnyElement = match self.admin_tab {
            AdminTab::Devices => self.devices_view(compact, cx),
            AdminTab::Providers => self.providers_view(compact, cx),
            AdminTab::Workflows => self.workflows_view(compact, cx),
            AdminTab::Accounts => self.accounts_view(compact, window, cx),
            AdminTab::Skills => div()
                .flex()
                .flex_col()
                .gap_3()
                .min_w_0()
                .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
                // Skill installation form (Mac Owner only; ADR-019)
                .when(!IS_REMOTE_IOS, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .rounded(px(RADIUS_CARD_LG))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.surface_panel)
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("스킬 추가"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child("skill.toml과 SKILL.md가 있는 폴더 경로를 입력하세요"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .px_3()
                                            .py_1()
                                            .rounded(px(RADIUS_INPUT_MD))
                                            .border_1()
                                            .border_color(t.border_strong)
                                            .bg(t.surface_canvas)
                                            .child(self.skill_path_input.clone()),
                                    )
                                    .child(self.btn_primary(compact, "install-skill", "설치", cx, |this, _, cx| {
                                        let path = this.skill_path_input.read(cx).text();
                                        if !path.trim().is_empty() {
                                            let _ = this
                                                .facade
                                                .dispatch(AppIntent::InstallSkill(PathBuf::from(path.trim())));
                                        }
                                    })),
                            ),
                    )
                })
                // Skill list
                .child(div().font_weight(FontWeight::SEMIBOLD).mt_2().child("설치된 스킬"))
                .children(a.skills.iter().flatten().map(|s| {
                    let sid = s.id.clone();
                    let is_fav = self.favorite_skills.contains(&s.id);
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .py_2()
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(s.id.clone()))
                                .child(div().text_sm().text_color(t.text_muted).child(format!(
                                    "v{} · {}",
                                    s.version,
                                    if s.builtin { "기본" } else { "설치됨" }
                                )))
                                .child(self.chip(
                                    compact,
                                    format!("fav-{}", s.id),
                                    if is_fav { "즐겨찾기 해제" } else { "즐겨찾기" },
                                    is_fav,
                                    cx,
                                    move |this, _, cx| {
                                        if !this.favorite_skills.remove(&sid) {
                                            this.favorite_skills.insert(sid.clone());
                                        }
                                        cx.notify();
                                    },
                                )),
                        )
                        .child(div().text_sm().text_color(t.text_secondary).child(s.description.clone()))
                        .child(div().text_xs().text_color(t.text_muted).font_family(MONO).child(
                            if s.allowed_tools.is_empty() {
                                "도구 없음".into()
                            } else {
                                s.allowed_tools.join(", ")
                            },
                        ))
                }))
                .into_any_element(),
            AdminTab::Stats => self.stats_view(compact),
            AdminTab::Audit => div()
                .flex()
                .flex_col()
                .gap_1()
                .text_sm()
                .font_family(MONO)
                .min_w_0()
                .children(self.facade.admin_panel().audit.iter().rev().take(300).map(|e| {
                    let secs = (e.at / 1000) % 86_400;
                    div()
                        .flex()
                        .when(compact, |d| d.flex_col().gap_0p5().py_1().border_b_1().border_color(t.border_subtle))
                        .when(!compact, |d| d.gap_3())
                        .min_w_0()
                        .child(div().flex_none().text_xs().text_color(t.text_secondary).child(format!(
                            "#{:<5} {:02}:{:02}:{:02}Z",
                            e.seq,
                            secs / 3600,
                            secs / 60 % 60,
                            secs % 60
                        )))
                        .child(div().flex_1().min_w_0().when(!compact, |d| d.truncate()).child(event_label(&e.body)))
                }))
                .into_any_element(),
        };
        div()
            .id("admin")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(a.error.clone(), |d, e| {
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .text_color(t.text_danger)
                        .child(localize_error_message(&e)),
                )
            })
            .child(body)
            .into_any_element()
    }

    fn devices_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let is_owner = self.facade.is_owner();
        let access_levels = [OfficeAccessLevel::Off, OfficeAccessLevel::ReadOnly, OfficeAccessLevel::Manage];
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
            .when(!IS_REMOTE_IOS, |d| {
                d.child(self.btn_primary(
                    compact,
                    "invite",
                    "+ 기기 추가 (페어링 초대 만들기)",
                    cx,
                    |this, _, cx| {
                        this.facade.clear_admin_invite();
                        let _ = this.facade.dispatch(AppIntent::CreateInvite);
                        cx.notify();
                    },
                ))
                .when_some(a.invite.clone(), |d, json| {
                    let copy = json.clone();
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_4()
                            .rounded(px(RADIUS_CARD_LG))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.surface_elevated)
                            .min_w_0()
                            .child(qr(&json, compact))
                            .child(div().text_sm().text_color(t.text_secondary).child(
                                "iPhone 앱 첫 화면에서 '붙여넣기로 연결'을 누르세요. 5분 안에, 한 번만 쓸 수 있습니다.",
                            ))
                            .child(self.btn_secondary(
                                compact,
                                "copy-invite",
                                "초대 복사",
                                cx,
                                move |this, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                                    this.show_toast("초대 JSON 복사됨", cx);
                                },
                            )),
                    )
                })
            })
            .child(div().font_weight(FontWeight::SEMIBOLD).child("페어링된 기기"))
            .children(a.devices.iter().flatten().map(|d| {
                let id = d.id.clone();
                let access = d.office_access;
                let access_dot = match access {
                    OfficeAccessLevel::Manage => t.status_ok,
                    OfficeAccessLevel::ReadOnly => t.status_info,
                    OfficeAccessLevel::Off => t.text_muted,
                };
                div()
                    .id(SharedString::from(format!("device-card-{}", d.id)))
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_panel)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().flex_1().min_w_0().child(format!("{} ({})", d.name, d.id)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(div().size_1p5().flex_none().rounded_full().bg(access_dot))
                                    .child(format!("AI 사무실: {}", office_access_label(access))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(div().size_1p5().flex_none().rounded_full().bg(if d.local_cli_control {
                                        t.status_ok
                                    } else {
                                        t.text_muted
                                    }))
                                    .child(if d.local_cli_control {
                                        "로컬 CLI: 허용"
                                    } else {
                                        "로컬 CLI: 전용 폴더"
                                    }),
                            )
                            .when(!IS_REMOTE_IOS, |row| {
                                row.child(self.confirm_danger_btn(
                                    compact,
                                    format!("revoke-{}", d.id),
                                    "폐기",
                                    "정말 폐기",
                                    ConfirmAction::RevokeDevice(d.id.clone()),
                                    cx,
                                    move |this, _, cx| {
                                        let _ = this.facade.dispatch(AppIntent::RevokeDevice(id.clone()));
                                        this.show_toast("기기 신뢰를 폐기했습니다", cx);
                                    },
                                ))
                            }),
                    )
                    .when(!IS_REMOTE_IOS && is_owner, |col| {
                        col.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .child(div().text_xs().text_color(t.text_secondary).child("AI 사무실 권한"))
                                .children(access_levels.into_iter().map(|level| {
                                    let active = access == level;
                                    let dev_id = d.id.clone();
                                    let level_label = office_access_label(level);
                                    self.chip(
                                        compact,
                                        format!("device-office-access-{}-{level:?}", d.id),
                                        level_label,
                                        active,
                                        cx,
                                        move |this, _, cx| match this.facade.dispatch(
                                            AppIntent::SetDeviceOfficeAccess { id: dev_id.clone(), access: level },
                                        ) {
                                            Ok(_) => {
                                                this.facade.set_admin_error(None);
                                                this.show_toast(
                                                    format!("AI 사무실 권한을 '{level_label}'(으)로 변경했습니다"),
                                                    cx,
                                                );
                                            }
                                            Err(err) => {
                                                this.facade
                                                    .set_admin_error(Some(localize_error_message(&err.to_string())));
                                                cx.notify();
                                            }
                                        },
                                    )
                                })),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .child(div().text_xs().text_color(t.text_secondary).child("로컬 CLI 제어 (Mac 폴더)"))
                                .children(
                                    [(false, "차단 (전용 폴더)"), (true, "허용 (Mac 프로젝트)")].into_iter().map(
                                        |(enabled_opt, opt_label)| {
                                            let active = d.local_cli_control == enabled_opt;
                                            let dev_id = d.id.clone();
                                            self.chip(
                                                compact,
                                                format!("device-local-cli-{}-{}", d.id, enabled_opt),
                                                opt_label,
                                                active,
                                                cx,
                                                move |this, _, cx| match this.facade.dispatch(
                                                    AppIntent::SetDeviceLocalCliControl {
                                                        id: dev_id.clone(),
                                                        enabled: enabled_opt,
                                                    },
                                                ) {
                                                    Ok(_) => {
                                                        this.facade.set_admin_error(None);
                                                        let msg = if enabled_opt {
                                                            "이 기기의 Mac 로컬 CLI 제어를 허용했습니다"
                                                        } else {
                                                            "로컬 CLI 제어를 차단하고 활성 세션을 종료했습니다"
                                                        };
                                                        this.show_toast(msg, cx);
                                                    }
                                                    Err(err) => {
                                                        this.facade.set_admin_error(Some(localize_error_message(
                                                            &err.to_string(),
                                                        )));
                                                        cx.notify();
                                                    }
                                                },
                                            )
                                        },
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1p5()
                                .child(div().text_xs().text_color(t.text_secondary).child("계정 접근 (AI관리 > 계정)"))
                                .children(
                                    [(false, "차단"), (true, "허용 (등록 계정 사용)")].into_iter().map(
                                        |(enabled_opt, opt_label)| {
                                            let active = d.account_access == enabled_opt;
                                            let dev_id = d.id.clone();
                                            self.chip(
                                                compact,
                                                format!("device-account-access-{}-{}", d.id, enabled_opt),
                                                opt_label,
                                                active,
                                                cx,
                                                move |this, _, cx| match this.facade.dispatch(
                                                    AppIntent::SetDeviceAccountAccess {
                                                        id: dev_id.clone(),
                                                        enabled: enabled_opt,
                                                    },
                                                ) {
                                                    Ok(_) => {
                                                        this.facade.set_admin_error(None);
                                                        let msg = if enabled_opt {
                                                            "이 기기의 등록 계정 접근을 허용했습니다"
                                                        } else {
                                                            "이 기기의 등록 계정 접근을 차단했습니다"
                                                        };
                                                        this.show_toast(msg, cx);
                                                    }
                                                    Err(err) => {
                                                        this.facade.set_admin_error(Some(localize_error_message(
                                                            &err.to_string(),
                                                        )));
                                                        cx.notify();
                                                    }
                                                },
                                            )
                                        },
                                    ),
                                ),
                        )
                    })
            }))
            .into_any_element()
    }

    fn providers_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let loading = a.providers_loading;
        let rows: Vec<AnyElement> = match a.providers {
            Some(list) if !list.is_empty() => list
                .iter()
                .enumerate()
                .map(|(p_idx, p)| {
                    let display_name = provider_display_name(p).to_string();
                    let conn_dot = if p.connected { t.status_ok } else { t.text_muted };
                    let conn_label = if p.connected { "연결됨" } else { "미연결" };
                    let conn_text_color = if p.connected { t.status_ok } else { t.text_muted };
                    let gate_text = if p.gate_ready {
                        "게이트 통과 (사용 가능)".to_string()
                    } else {
                        format!("POL-AUTH-04 격리 검증 대기 ({})", p.gate_reason.as_deref().unwrap_or("Unverified"))
                    };
                    let conn_reason = (!p.connected)
                        .then_some(p.connection_reason.as_deref())
                        .flatten()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let quota_panel: AnyElement = if let Some(q) = &p.quota {
                        let note_text = q.note.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                        let usage_line = format_pao_usage_line(q);
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .when(q.supported, |box_el| {
                                let summary = if q.summary.trim().is_empty() {
                                    "실측 잔여량 조회됨".to_string()
                                } else {
                                    q.summary.clone()
                                };
                                box_el
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .child(summary),
                                    )
                                    .children(q.buckets.iter().enumerate().map(|(b_idx, b)| {
                                        let gauge = quota_bucket_gauge(b.remaining_percent);
                                        let pct_text = gauge
                                            .map(|(used, remaining, _)| {
                                                format!("사용 {used}% / 100% · 잔여 {remaining}%")
                                            })
                                            .unwrap_or_else(|| "잔여량 확인 불가".to_string());
                                        let (pct_color, fill_color) = match gauge {
                                            Some((used, _, _)) if used >= 85 => (t.text_danger, t.status_danger),
                                            Some((used, _, _)) if used >= 65 => (t.text_warn, t.status_warn),
                                            _ => (t.text_primary, t.accent_primary),
                                        };
                                        let reset_text = b
                                            .reset_at
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .map(|r| format!("리셋 {r}"));
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1()
                                                    .text_xs()
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .text_color(t.text_secondary)
                                                            .child(format!("{} ({})", b.label, b.window)),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_wrap()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
                                                            .child(
                                                                div()
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .text_color(pct_color)
                                                                    .child(pct_text),
                                                            )
                                                            .when_some(reset_text, |row, r| {
                                                                row.child(div().text_color(t.text_muted).child(r))
                                                            }),
                                                    ),
                                            )
                                            .when_some(gauge, |col, (_, _, ratio)| {
                                                col.child(
                                                    div()
                                                        .id(SharedString::from(format!("quota-gauge-{p_idx}-{b_idx}")))
                                                        .w_full()
                                                        .h(px(7.))
                                                        .rounded_full()
                                                        .bg(t.surface_strong)
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .h_full()
                                                                .w(relative(ratio))
                                                                .rounded_full()
                                                                .bg(fill_color),
                                                        ),
                                                )
                                            })
                                    }))
                            })
                            .when(!q.supported, |box_el| {
                                box_el.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_secondary)
                                        .child("잔여량 조회 미지원"),
                                )
                            })
                            .when_some(note_text, |box_el, note| {
                                box_el.child(div().w_full().min_w_0().text_xs().text_color(t.text_muted).child(note))
                            })
                            .child(div().w_full().min_w_0().text_xs().text_color(t.text_muted).child(usage_line))
                            .when_some(
                                pao_token_output_gauge(q.pao_input_tokens, q.pao_output_tokens),
                                |box_el, (total_tokens, out_pct, out_ratio)| {
                                    box_el.child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .pt_0p5()
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1()
                                                    .text_xs()
                                                    .child(div().text_color(t.text_secondary).child("총량 대비 출력"))
                                                    .child(
                                                        div()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .child(format!(
                                                                "출력 {} / 총 {} ({out_pct}%)",
                                                                format_count_with_commas(q.pao_output_tokens),
                                                                format_count_with_commas(total_tokens),
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("pao-output-gauge-{p_idx}")))
                                                    .w_full()
                                                    .h(px(6.))
                                                    .rounded_full()
                                                    .bg(t.surface_strong)
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(relative(out_ratio))
                                                            .rounded_full()
                                                            .bg(t.accent_primary),
                                                    ),
                                            ),
                                    )
                                },
                            )
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .min_w_0()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(if loading {
                                "잔여량 조회 중..."
                            } else {
                                "잔여량 정보 없음 (새로고침으로 조회)"
                            })
                            .into_any_element()
                    };

                    div()
                        .id(SharedString::from(format!("provider-card-{p_idx}")))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .p_3()
                        .rounded(px(RADIUS_CARD_LG))
                        .border_1()
                        .border_color(t.border_subtle)
                        .bg(t.surface_elevated)
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .min_w_0()
                                        .child(div().size_2().flex_none().rounded_full().bg(conn_dot))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child(display_name),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.text_muted)
                                                .font_family(MONO)
                                                .child(format!("{} · {} · {}", p.id, p.runtime, p.billing)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .bg(t.surface_panel)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(conn_text_color)
                                        .child(conn_label),
                                ),
                        )
                        .when_some(conn_reason, |card, reason| {
                            card.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(format!("연결 사유: {reason}")),
                            )
                        })
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .text_color(if p.gate_ready { t.status_ok } else { t.text_warn })
                                .child(format!("{gate_text} · 데이터 유출 정책: {}", p.egress)),
                        )
                        .child(quota_panel)
                        .into_any_element()
                })
                .collect(),
            _ => vec![
                div()
                    .text_sm()
                    .text_color(t.text_muted)
                    .child(if loading {
                        "잔여량 조회 중..."
                    } else {
                        "런타임·프로바이더 레지스트리를 불러오는 중입니다…"
                    })
                    .into_any_element(),
            ],
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_sm().text_color(t.text_secondary).child(
                        "Host ProviderRegistry에 등록된 AI 플랫폼 연결 상태, 보안 격리 게이트, 잔여량 및 PAO 누적 사용량입니다.",
                    ))
                    .child(
                        self.btn_secondary(
                            compact,
                            "refresh-providers",
                            if loading { "잔여량 조회 중..." } else { "새로고침" },
                            cx,
                            |this, _, cx| {
                                if !this.facade.providers_loading() {
                                    let _ = this.facade.dispatch(AppIntent::RefreshProviderQuotas);
                                    cx.notify();
                                }
                            },
                        )
                        .when(loading, |b| b.opacity(0.65)),
                    ),
            )
            .children(rows)
            .into_any_element()
    }

    fn workflows_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .when(self.facade.admin_panel().workflows.is_empty(), |d| {
                d.child(div().text_color(t.text_muted).child(
                    "실행한 워크플로가 없습니다. 에이전트가 workflow_run으로 제안하고 승인하면 여기에 보입니다.",
                ))
            })
            .children(self.facade.admin_panel().workflows.iter().rev().map(|w| {
                let wid = w.id;
                let (status, color) = match &w.finished {
                    None => ("진행 중".to_string(), t.status_info),
                    Some((true, _)) => ("완료".to_string(), t.status_ok),
                    Some((false, r)) => (format!("중단: {}", r.clone().unwrap_or_default()), t.status_danger),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(w.name.clone()))
                            .child(div().text_sm().text_color(color).child(status))
                            .child(div().flex_1().min_w_0())
                            .when(w.finished.is_none(), |d| {
                                d.child(self.btn_danger_outline(
                                    compact,
                                    format!("wfc{wid}"),
                                    "취소",
                                    cx,
                                    move |this, _, _| {
                                        let _ = this.facade.dispatch(AppIntent::CancelWorkflow(wid));
                                    },
                                ))
                            }),
                    )
                    .children(w.steps.iter().map(|(id, st)| {
                        let (label, color) = match st {
                            StepState::Pending => ("대기".to_string(), t.text_muted),
                            StepState::Running { .. } => ("실행 중".to_string(), t.status_info),
                            StepState::Done => ("완료".to_string(), t.status_ok),
                            StepState::Failed { reason } => (format!("실패: {reason}"), t.status_danger),
                            StepState::Skipped { reason } => (format!("건너뜀: {reason}"), t.status_warn),
                        };
                        div()
                            .flex()
                            .when(compact, |d| d.flex_col().gap_0p5())
                            .when(!compact, |d| d.flex_wrap().gap_2())
                            .text_sm()
                            .min_w_0()
                            .child(
                                div()
                                    .when(!compact, |d| d.w(px(120.)).flex_none())
                                    .min_w_0()
                                    .truncate()
                                    .font_family(MONO)
                                    .child(id.clone()),
                            )
                            .child(div().flex_1().min_w_0().text_color(color).child(label))
                    }))
            }))
            .into_any_element()
    }

    fn stats_view(&self, compact: bool) -> AnyElement {
        let t = self.theme;
        let Some(s) = self.facade.admin_panel().stats else {
            return div().text_color(t.text_muted).child("불러오는 중…").into_any_element();
        };
        let row = |left: &str, right: String| {
            div()
                .flex()
                .when(compact, |d| d.flex_col().gap_0p5())
                .when(!compact, |d| d.gap_3())
                .py_1()
                .border_b_1()
                .border_color(t.border_subtle)
                .child(
                    div()
                        .when(!compact, |d| d.flex_none().w(px(120.)))
                        .text_xs()
                        .text_color(t.text_secondary)
                        .child(left.to_string()),
                )
                .child(div().flex_1().min_w_0().font_family(MONO).child(right))
        };
        let ended = s.completed + s.failed + s.cancelled;
        let rate = if ended == 0 { "-".into() } else { format!("{:.0}%", 100.0 * s.completed as f64 / ended as f64) };
        div()
            .flex()
            .flex_col()
            .child(row(
                "작업",
                format!(
                    "{} (완료 {}, 실패 {}, 취소 {}, 중단 {})",
                    s.tasks, s.completed, s.failed, s.cancelled, s.interrupted
                ),
            ))
            .child(row("성공률", rate))
            .child(row("도구 실행", s.tool_calls.to_string()))
            .child(row("사람 승인", format!("{}회 요청, {}회 거절", s.approvals_asked, s.approvals_rejected)))
            .child(row("정책 차단", s.policy_denials.to_string()))
            .child(row("비용", format!("${:.4}", s.cost_usd)))
            .child(row(
                "평균 소요",
                s.mean_latency_ms.map(|m| format!("{:.1}초", m as f64 / 1000.0)).unwrap_or_else(|| "-".into()),
            ))
            .into_any_element()
    }

    fn accounts_view(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(div().text_sm().text_color(t.text_secondary).child(
                "비밀번호는 암호화된 금고(vault.enc, 열쇠는 Keychain)에 저장됩니다. AI 에이전트는 비밀번호를 볼 수 없고, \
                 허용된 사이트 주소에서만 Host가 직접 입력합니다. 추가·수정은 Mac에서만 됩니다.",
            ))
            .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
            .when(!IS_REMOTE_IOS && self.account_form.is_none(), |d| {
                d.child(self.btn_primary(compact, "acc-new", "+ 계정 추가", cx, |this, _, cx| {
                    this.account_form = Some(AccountForm::new(None, cx));
                    cx.notify();
                }))
            })
            .when(!IS_REMOTE_IOS, |d| {
                d.when_some(self.account_form.as_ref(), |d, form| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_4()
                            .rounded(px(RADIUS_CARD_LG))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.surface_elevated)
                            .min_w_0()
                            .children(form.fields.iter().map(|(label, input)| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.text_muted).child(*label))
                                    .child(self.field(input, window, cx))
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .min_w_0()
                                    .child(self.btn_primary(compact, "acc-save", "저장", cx, |this, window, cx| {
                                        this.save_account(window, cx)
                                    }))
                                    .child(self.btn_secondary(compact, "acc-cancel", "취소", cx, |this, _, cx| {
                                        this.account_form = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                })
            })
            .children(a.accounts.iter().flatten().map(|acc| {
                let (edit, del) = (acc.clone(), acc.id.clone());
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(FontWeight::MEDIUM).child(format!("{} · {}", acc.service, acc.alias)))
                            .child(div().text_xs().text_color(t.text_muted).truncate().child(format!(
                                "{} · {} · {}",
                                acc.id,
                                acc.allowed_origins.join(", "),
                                acc.purpose
                            ))),
                    )
                    .when(!IS_REMOTE_IOS, |row| {
                        row.child(self.btn_secondary(
                            compact,
                            format!("acc-edit-{}", acc.id),
                            "수정",
                            cx,
                            move |this, _, cx| {
                                this.account_form = Some(AccountForm::new(Some(&edit), cx));
                                cx.notify();
                            },
                        ))
                        .child(self.confirm_danger_btn(
                            compact,
                            format!("acc-del-{}", acc.id),
                            "삭제",
                            "정말 삭제",
                            ConfirmAction::DeleteAccount(acc.id.clone()),
                            cx,
                            move |this, _, cx| {
                                let _ = this.facade.dispatch(AppIntent::DeleteAccount(del.clone()));
                                this.show_toast("계정을 삭제했습니다", cx);
                            },
                        ))
                    })
            }))
            .into_any_element()
    }

    // ------------------------------------------------------------ onboarding (phone)

    fn onboarding(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .when(compact, |d| d.p_4())
            .when(!compact, |d| d.p_6())
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(560.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .when(compact, |d| d.p_4())
                    .when(!compact, |d| d.p_6())
                    .rounded(px(RADIUS_CARD_XL))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_elevated)
                    .child(div().text_size(px(28.)).font_weight(FontWeight::NORMAL).child("Personal Agent OS 연결"))
                    .child(div().text_sm().text_color(t.text_secondary).child(
                        "이 앱은 명령과 승인만 전송하며, 계정 비밀번호는 Mac Host 금고에만 안전하게 보관됩니다.",
                    ))
                    .child(div().child("1. Mac의 Agent OS에서 AI 관리 → 기기 → '기기 추가'를 누릅니다."))
                    .child(div().child("2. '초대 복사'를 누르면 같은 Apple 계정의 iPhone 클립보드로 넘어옵니다."))
                    .child(div().child("3. 아래 버튼을 누르세요. 연결은 Noise IK 종단간 암호화됩니다."))
                    .child(self.btn_primary(compact, "paste-invite", "붙여넣기로 연결", cx, |this, _, cx| {
                        this.connect_from_clipboard(cx)
                    }))
                    .when_some(self.onboarding_error.clone(), |d, e| d.child(div().text_color(t.text_danger).child(e))),
            )
    }
}

/// Full width up to `max`, height from the aspect ratio when known (no letterboxing).
/// The ratio sits on a wrapper: GPUI's `img` falls back to the bitmap's pixel height
/// whenever its width is relative, so the image just fills the wrapper.
fn sized_img((im, ratio): (impl Into<gpui::ImageSource>, Option<f32>), max: gpui::Pixels) -> impl IntoElement {
    let frame = div().w_full().max_w(max).rounded(px(RADIUS_INPUT_MD)).overflow_hidden();
    let frame = match ratio {
        Some(r) => frame.aspect_ratio(r),
        None => frame.h(px(300.)),
    };
    frame.child(img(im).size_full().object_fit(gpui::ObjectFit::Contain))
}

/// High-contrast static QR box: always white (`0xffffff`) surface + ink (`0x0a0b0d`) modules,
/// even when Dark mode (`0x0a0b0d` canvas) is active (ADR-023).
fn qr(text: &str, compact: bool) -> AnyElement {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        return div().child("QR을 만들 수 없습니다").into_any_element();
    };
    let w = code.width();
    let colors = code.to_colors();
    let cell_px = if compact { (260.0 / w.max(1) as f32).floor().clamp(2.0, 4.0) } else { 4.0 };
    let cell = px(cell_px);
    div()
        .p_3()
        .rounded(px(RADIUS_INPUT_MD))
        .border_1()
        .border_color(rgb(QR_BORDER_LIGHT_HEX))
        .bg(rgb(QR_SURFACE_LIGHT_HEX))
        .flex_none()
        .w(cell * (w as f32) + px(24.))
        .flex()
        .flex_col()
        .children(colors.chunks(w).map(|row| {
            div().flex().children(
                row.iter().map(|c| div().size(cell).when(*c == qrcode::Color::Dark, |d| d.bg(rgb(QR_MODULE_DARK_HEX)))),
            )
        }))
        .into_any_element()
}

fn event_label(b: &EventBody) -> String {
    let short = |s: &str| s.chars().take(80).collect::<String>();
    match b {
        EventBody::SessionCreated { workspace, .. } => format!("세션 생성 {}", workspace.display()),
        EventBody::SessionClosed => "세션 종료".into(),
        EventBody::ArtifactDeleted { path, .. } => format!("결과물 삭제 {}", path.display()),
        EventBody::AgentAttached { .. } => "에이전트 연결".into(),
        EventBody::AgentExited { code } => format!("에이전트 종료 {code:?}"),
        EventBody::TaskCreated { text } => format!("작업: {}", short(text)),
        EventBody::TaskStateChanged { state } => format!("상태 → {state:?}"),
        EventBody::AgentMessage { text } => format!("응답: {}", short(text)),
        EventBody::ToolStarted { name, input, .. } => format!("도구 {name} {}", pao_client::summarize(input)),
        EventBody::ToolFinished { ok, .. } => format!("도구 완료 ok={ok}"),
        EventBody::ApprovalRequested(r) => format!("승인 요청 {} {}", r.tool, pao_client::summarize(&r.input)),
        EventBody::ApprovalResolved { resolution, .. } => format!("승인 결과 {resolution:?}"),
        EventBody::PolicyDecision { tool, allowed, reason } => {
            format!("정책 {tool} {} ({reason})", if *allowed { "허용" } else { "차단" })
        }
        EventBody::Usage { cost_usd, .. } => format!("사용량 ${:.4}", cost_usd.unwrap_or(0.0)),
        EventBody::SkillActivated { skill_id, .. } => format!("스킬 활성화 {skill_id}"),
        EventBody::WorkflowStarted { spec, .. } => format!("워크플로 시작 {}", spec.name),
        EventBody::WorkflowStepChanged { step_id, state, .. } => format!("워크플로 단계 {step_id} → {state:?}"),
        EventBody::WorkflowFinished { ok, .. } => format!("워크플로 종료 ok={ok}"),
        EventBody::ModelChanged { model } => {
            format!("모델 변경 → {}", model.as_deref().unwrap_or("기본"))
        }
        EventBody::ProviderChanged { profile_id, model, handoff_messages, .. } => {
            format!(
                "런타임 전환 → {} ({}, 핸드오프 {}건)",
                profile_id,
                model.as_deref().unwrap_or("기본"),
                handoff_messages
            )
        }
        EventBody::RouteAssigned { attribution } => format!(
            "모델 배정 → {} · {} ({} · {})",
            attribution.profile_id, attribution.model, attribution.role_label, attribution.tier
        ),
        EventBody::WorkflowPlanProposed { title, steps, .. } => {
            format!("작업 계획 제안: {} ({}단계)", short(title), steps.len())
        }
        EventBody::WorkflowPlanResolved { plan_id, approved } => {
            format!("작업 계획 {} ({})", if *approved { "승인" } else { "취소" }, short(plan_id))
        }
        EventBody::OfficeStateUpdated { snapshot } => {
            format!("AI 오피스 상태 갱신 (방 {}개)", snapshot.rooms.len())
        }
        EventBody::DeviceOfficeAccessChanged { device_id, access } => {
            format!("기기 AI 사무실 권한 변경 ({device_id} → {})", office_access_label(*access))
        }
        EventBody::DeviceLocalCliControlChanged { device_id, enabled } => {
            format!("기기 로컬 CLI 제어 권한 변경 ({device_id} → {})", if *enabled { "허용" } else { "차단" })
        }
        EventBody::DeviceAccountAccessChanged { device_id, enabled } => {
            format!("기기 계정 접근 권한 변경 ({device_id} → {})", if *enabled { "허용" } else { "차단" })
        }
        EventBody::SessionAlert { title, message, .. } => {
            format!("알림: {} - {}", short(title), short(message))
        }
        EventBody::SessionCompacted {
            compacted_messages,
            retained_messages,
            original_chars,
            compacted_chars,
            ..
        } => {
            let pct = if *original_chars > 0 {
                (original_chars.saturating_sub(*compacted_chars) as u64 * 100 / *original_chars as u64).min(99)
            } else {
                70
            };
            format!("세션 자동 압축 ({pct}% 절감 · {compacted_messages}개 요약, {retained_messages}개 유지)")
        }
    }
}

impl ChatApp {
    fn aside_nav(
        &self,
        compact: bool,
        inbox_badge: usize,
        safe_insets: Option<(gpui::Pixels, gpui::Pixels, gpui::Pixels)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let drawer_w = if compact { 280.0 } else { 276.0 };
        let overview = self.facade.overview();
        let snap = self.facade.snapshot();
        let can_pick_local_workspaces = snap.is_owner || snap.local_cli_control;
        let current_ws = self.workspace.read(cx).text().trim().to_string();
        let local_presets = snap.local_workspaces.as_ref().map(|lw| lw.presets.clone()).unwrap_or_default();
        let local_recent = snap.local_workspaces.as_ref().map(|lw| lw.recent.clone()).unwrap_or_default();
        let status_color = if overview.connected { t.status_ok } else { t.status_warn };
        let status = if overview.status.is_empty() { "연결 중…".to_string() } else { overview.status.clone() };
        let pending_count = overview.pending_approvals.len();
        let uncertain_count = self.facade.uncertain_publishes().len();
        let busy_only = self.facade.session_busy_only();
        let filtered = self.facade.filtered_sessions();

        let office_badge = overview.office_pending_review_count as usize;
        let items: [(View, &str, LucideIcon, Option<usize>); 8] = [
            (View::Home, "홈", LucideIcon::Home, None),
            (View::Chat, "대화", LucideIcon::MessageSquare, None),
            (View::Office, "AI 사무실", LucideIcon::Building2, (office_badge > 0).then_some(office_badge)),
            (View::Approvals, "승인함", LucideIcon::ShieldCheck, (inbox_badge > 0).then_some(inbox_badge)),
            (View::BrowserView, "브라우저 관전", LucideIcon::Eye, None),
            (View::Artifacts, "결과물", LucideIcon::Folder, None),
            (View::Admin, "AI 관리", LucideIcon::Sliders, None),
            (View::Settings, "내설정", LucideIcon::Settings, None),
        ];

        let sessions_section = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .mt_2()
            .pt_3()
            .border_t_1()
            .border_color(t.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(t.text_secondary)
                    .child(div().size_2().flex_none().rounded_full().bg(status_color))
                    .child(div().flex_1().min_w_0().truncate().child(status)),
            )
            .when(inbox_badge > 0, |d| {
                let alert_text = if uncertain_count > 0 && pending_count > 0 {
                    format!("결과 불명 {uncertain_count}건 · 승인 대기 {pending_count}건 →")
                } else if uncertain_count > 0 {
                    format!("결과 불명 발행 {uncertain_count}건 확인 →")
                } else {
                    format!("승인 대기 {pending_count}건 →")
                };
                d.child(
                    self.btn_status_pill(
                        compact,
                        "inbox",
                        if uncertain_count > 0 { t.status_danger } else { t.status_warn },
                        &alert_text,
                        cx,
                        move |this, _, cx| {
                            if compact {
                                this.aside_open = false;
                            }
                            this.open_approvals(cx);
                        },
                    )
                    .w_full(),
                )
            })
            .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.text_muted).child("세션 목록"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .py_1()
                    .rounded(px(RADIUS_PILL))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_strong)
                    .text_sm()
                    .text_color(t.text_primary)
                    .overflow_hidden()
                    .child(div().flex_1().min_w_0().child(self.session_search_input.clone()))
                    .when(!self.session_search_input.read(cx).text().is_empty(), |d| {
                        d.child(
                            div()
                                .id("session-search-clear")
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(compact, |el| el.w(px(32.)).h(px(32.)))
                                .when(!compact, |el| el.p_1())
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(t.surface_elevated))
                                .active(|s| s.opacity(0.72))
                                .child(lucide_icon(LucideIcon::X, 14.0, t.text_secondary))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.session_search_input.update(cx, |inp, cx| inp.set_text("", window, cx));
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pb_2()
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(self.btn_primary(
                        compact,
                        "aside-new-session",
                        "+ 새 세션 만들기",
                        cx,
                        |this, _, cx| {
                            this.create_session(cx);
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .px_1()
                            .child({
                                let loaded_providers = self.facade.admin_panel().providers.as_deref();
                                let (draft_agent, draft_pid) = resolve_draft_provider(
                                    self.draft_agent,
                                    self.draft_profile_id.as_deref(),
                                    loaded_providers,
                                );
                                let draft_wire = loaded_providers.and_then(|list| {
                                    draft_pid.as_deref().and_then(|pid| list.iter().find(|p| p.id == pid))
                                });
                                let draft_provider_label = draft_wire
                                    .map(|p| provider_display_name(p).to_string())
                                    .unwrap_or_else(|| {
                                        profile_display_label(draft_pid.as_deref(), draft_agent).to_string()
                                    });
                                let draft_model = sanitized_model_for_chat(
                                    self.draft_model
                                        .as_deref()
                                        .or_else(|| self.facade.user_preferences().default_model.as_deref()),
                                    draft_wire,
                                    draft_agent,
                                );
                                div().flex_1().min_w_0().truncate().text_xs().text_color(t.text_secondary).child(
                                    format!("{draft_provider_label} · {}", model_display_label(draft_model)),
                                )
                            })
                            .when(can_pick_local_workspaces, |row| {
                                row.child(self.chip(
                                    compact,
                                    "aside-workspace-toggle",
                                    "폴더 선택",
                                    self.show_workspace_picker,
                                    cx,
                                    |this, _, cx| {
                                        this.show_workspace_picker = !this.show_workspace_picker;
                                        if this.show_workspace_picker {
                                            let _ = this.facade.dispatch(AppIntent::LoadLocalWorkspaces);
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                    )
                    .when(can_pick_local_workspaces && self.show_workspace_picker, |col| {
                        col.child(
                            div()
                                .id("aside-workspace-picker")
                                .w_full()
                                .min_w_0()
                                .p_2()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(t.border_subtle)
                                .bg(t.surface_strong)
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_secondary)
                                        .child("Mac 프로젝트 폴더 경로"),
                                )
                                .when(!local_presets.is_empty(), |box_col| {
                                    box_col.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(div().text_xs().text_color(t.text_muted).child("기본 위치"))
                                            .child(div().flex().flex_wrap().gap_1().children(
                                                local_presets.into_iter().map(|entry| {
                                                    let active = current_ws == entry.path
                                                        || current_ws.starts_with(&format!("{}/", entry.path));
                                                    let path_for_click = entry.path.clone();
                                                    self.chip(
                                                        compact,
                                                        format!("ws-preset-{}", entry.label),
                                                        &entry.label,
                                                        active,
                                                        cx,
                                                        move |this, window, cx| {
                                                            this.workspace.update(cx, |inp, cx| {
                                                                inp.set_text(&path_for_click, window, cx)
                                                            });
                                                            window.focus(
                                                                &this.workspace.read(cx).focus_handle(cx),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        },
                                                    )
                                                }),
                                            )),
                                    )
                                })
                                .when(!local_recent.is_empty(), |box_col| {
                                    box_col.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(div().text_xs().text_color(t.text_muted).child("최근 프로젝트"))
                                            .child(div().flex().flex_wrap().gap_1().children(
                                                local_recent.into_iter().enumerate().map(|(idx, entry)| {
                                                    let active = current_ws == entry.path;
                                                    let path_for_click = entry.path.clone();
                                                    self.chip(
                                                        compact,
                                                        format!("ws-recent-{idx}"),
                                                        &entry.label,
                                                        active,
                                                        cx,
                                                        move |this, window, cx| {
                                                            this.workspace.update(cx, |inp, cx| {
                                                                inp.set_text(&path_for_click, window, cx)
                                                            });
                                                            window.focus(
                                                                &this.workspace.read(cx).focus_handle(cx),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        },
                                                    )
                                                }),
                                            )),
                                    )
                                })
                                .child(self.field(&self.workspace, window, cx))
                                .child(div().text_xs().text_color(t.text_muted).child(
                                    "예: ~/Desktop/my-app 입력 시 없는 하위 폴더는 자동 생성되며, 홈 루트(~)·시스템·비밀 경로는 차단됩니다.",
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.chip(compact, "filter-all", "전체", !busy_only, cx, |this, _, cx| {
                        let query = this.facade.session_query().to_string();
                        let _ = this.facade.dispatch(AppIntent::SetSessionFilter {
                            query,
                            mode_filter: None,
                            busy_only: false,
                        });
                        cx.notify();
                    }))
                    .child(self.chip(compact, "filter-busy", "진행중", busy_only, cx, |this, _, cx| {
                        let query = this.facade.session_query().to_string();
                        let _ = this.facade.dispatch(AppIntent::SetSessionFilter {
                            query,
                            mode_filter: None,
                            busy_only: true,
                        });
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("sessions")
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(filtered.is_empty(), |d| {
                        d.child(div().py_2().text_xs().text_color(t.text_muted).child("표시할 세션이 없습니다."))
                    })
                    .children(filtered.iter().rev().map(|s| {
                        let id = s.id;
                        let active = self.facade.selected_session() == Some(id)
                            && matches!(self.view, View::Chat | View::Artifacts);
                        let progress_suffix = match s.progress {
                            Some((done, total)) if total > 0 => format!(" ({done}/{total})"),
                            _ => String::new(),
                        };
                        let badge = if s.notification == Some(SessionNotificationBadge::NeedsInput)
                            || s.pending_approvals > 0
                        {
                            format!(" · 확인 필요{progress_suffix}")
                        } else if s.notification == Some(SessionNotificationBadge::CompletedUnread) {
                            format!(" · 완료{progress_suffix}")
                        } else if s.busy {
                            format!(" · 실행 중{progress_suffix}")
                        } else {
                            progress_suffix
                        };
                        let notify_dot_color = if s.notification == Some(SessionNotificationBadge::NeedsInput)
                            || s.pending_approvals > 0
                        {
                            Some(t.status_warn)
                        } else if s.notification == Some(SessionNotificationBadge::CompletedUnread) {
                            Some(t.status_ok)
                        } else {
                            None
                        };
                        let name = session_display_name(s);
                        let name_for_edit = self
                            .facade
                            .session_title(id)
                            .map(str::to_string)
                            .or_else(|| s.title.clone())
                            .unwrap_or_default();
                        let is_renaming = self.renaming_session == Some(id);
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded(px(RADIUS_INPUT_MD))
                            .when(active, |d| d.bg(t.surface_strong))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .id(SharedString::from(id.to_string()))
                                            .flex_1()
                                            .min_w_0()
                                            .when(compact, |el| el.py_1p5())
                                            .text_sm()
                                            .truncate()
                                            .cursor_pointer()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .min_w_0()
                                                    .when_some(notify_dot_color, |row, dot| {
                                                        row.child(div().size_2().flex_none().rounded_full().bg(dot))
                                                    })
                                                    .child(div().flex_1().min_w_0().truncate().child(format!(
                                                        "[{}] {name}{badge}",
                                                        profile_short_label(s.profile_id.as_deref(), s.agent)
                                                    ))),
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                let _ = this.facade.dispatch(AppIntent::SelectSession(id));
                                                this.expanded_chat_prompts.clear();
                                                this.view = View::Chat;
                                                this.open_select = None;
                                                let _ =
                                                    this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                                                if compact {
                                                    this.aside_open = false;
                                                }
                                                this.auto_follow_bottom = true;
                                                this.scroll.scroll_to_bottom();
                                                #[cfg(target_os = "ios")]
                                                let _ = window;
                                                #[cfg(not(target_os = "ios"))]
                                                window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                                                cx.notify();
                                            })),
                                    )
                                    .when(active && !is_renaming, |d| {
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!("rename-btn-{id}")))
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .when(compact, |el| el.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_2())
                                                .when(!compact, |el| el.px_1())
                                                .text_xs()
                                                .text_color(t.text_secondary)
                                                .cursor_pointer()
                                                .hover(move |st| st.text_color(t.text_accent))
                                                .active(|s| s.opacity(0.72))
                                                .child("이름")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.renaming_session = Some(id);
                                                    this.rename_input
                                                        .update(cx, |i, cx| i.set_text(&name_for_edit, window, cx));
                                                    window.focus(&this.rename_input.read(cx).focus_handle(cx), cx);
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .when(is_renaming, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .min_w_0()
                                        .child(div().flex_1().min_w_0().child(self.field(
                                            &self.rename_input,
                                            window,
                                            cx,
                                        )))
                                        .child(self.chip(
                                            compact,
                                            format!("rename-ok-{id}"),
                                            "확인",
                                            true,
                                            cx,
                                            |this, _, cx| this.commit_rename_session(cx),
                                        ))
                                        .child(self.chip(
                                            compact,
                                            format!("rename-cancel-{id}"),
                                            "취소",
                                            false,
                                            cx,
                                            |this, _, cx| {
                                                this.renaming_session = None;
                                                cx.notify();
                                            },
                                        )),
                                )
                            })
                    })),
            )
            .child(div().w_full().pt_2().mt_1().border_t_1().border_color(t.border_subtle).flex().flex_col().child(
                self.confirm_danger_btn(
                    compact,
                    "stop",
                    "긴급 중지 (모든 작업 취소)",
                    "정말 전체 중지",
                    ConfirmAction::EmergencyStop,
                    cx,
                    |this, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::EmergencyStop);
                        this.show_toast("모든 작업에 긴급 중지를 요청했습니다", cx);
                    },
                ),
            ));

        div()
            .id("aside-nav")
            .w(px(drawer_w))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(t.surface_panel)
            .border_r_1()
            .border_color(t.border_subtle)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when_some(safe_insets, |d, (safe_top, safe_bottom, safe_left)| {
                        d.pt(safe_top + px(12.)).pb(safe_bottom + px(12.)).pl(safe_left + px(12.)).pr_3()
                    })
                    .when(safe_insets.is_none(), |d| d.p_3())
                    .child(
                        div()
                            .px_2()
                            .py_2()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_secondary)
                            .child("탐색"),
                    )
                    .children(items.into_iter().enumerate().map(|(idx, (target, label, icon, badge))| {
                        let active = self.view == target;
                        let icon_color = if active { t.text_accent } else { t.text_secondary };
                        div()
                            .id(format!("aside-item-{idx}"))
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
                            .when(!compact, |d| d.py_2())
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(if active { t.surface_strong } else { t.surface_panel })
                            .text_color(if active { t.text_primary } else { t.text_secondary })
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .cursor_pointer()
                            .hover(|s| s.bg(t.surface_strong))
                            .active(|s| s.opacity(0.75))
                            .child(lucide_icon(icon, 16.0, icon_color))
                            .child(div().flex_1().min_w_0().child(label))
                            .when_some(badge, |d, n| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_strong)
                                        .bg(t.surface_strong)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_warn)
                                        .child(div().size_1p5().flex_none().rounded_full().bg(t.status_warn))
                                        .child(n.to_string()),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if compact {
                                    this.aside_open = false;
                                }
                                match target {
                                    View::Chat => {
                                        this.view = View::Chat;
                                        this.open_select = None;
                                        let _ = this.facade.dispatch(AppIntent::SelectSection(AppSection::Chat));
                                        cx.notify();
                                    }
                                    View::Office => this.open_office(cx),
                                    View::Approvals => this.open_approvals(cx),
                                    View::BrowserView => this.open_browser_view(cx),
                                    View::Artifacts => this.open_artifacts(cx),
                                    View::Admin => this.open_admin(this.admin_tab, cx),
                                    View::Settings => this.open_settings(cx),
                                    View::Home => this.open_home(cx),
                                }
                            }))
                    }))
                    .child(sessions_section),
            )
            .into_any_element()
    }
}

impl Render for ChatApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pref_appearance = self.facade.user_preferences().appearance;
        self.theme = DesignTokens::resolve(pref_appearance, window.appearance());
        let t = self.theme;
        let sel_bg = t.selection_bg();
        self.composer.update(cx, |inp, _| inp.set_theme_colors(t.accent_primary, sel_bg));
        let compact = window.viewport_size().width < px(720.);
        if compact && !self.was_compact {
            self.aside_open = false;
        }
        self.was_compact = compact;
        // Notch/status bar, home indicator, and the on-screen keyboard (iOS).
        let insets = window.insets();
        let keyboard_open = insets.ime.bottom > px(1.);
        let bottom = if keyboard_open {
            if insets.ime.bottom > insets.safe_area.bottom {
                insets.ime.bottom + px(4.)
            } else {
                insets.safe_area.bottom
            }
        } else {
            insets.safe_area.bottom
        };
        let root = div()
            .id("pao-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .bg(t.surface_canvas)
            .text_color(t.text_primary)
            .text_size(px(if compact { 14.5 } else { 14. }))
            .pt(insets.safe_area.top)
            .pb(bottom)
            .pl(insets.safe_area.left)
            .pr(insets.safe_area.right)
            .capture_any_mouse_down(cx.listener(|_this, _, window, cx| {
                if native_ios_input::is_focused() {
                    native_ios_input::blur();
                    window.blur(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &StopGeneration, _, cx| {
                this.handle_escape(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                if this.view == View::Settings {
                    this.close_settings(cx);
                } else {
                    this.open_settings(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewSession, _, cx| {
                this.create_session(cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.aside_open = true;
                window.focus(&this.session_search_input.read(cx).focus_handle(cx), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleAside, _, cx| {
                this.aside_open = !this.aside_open;
                this.open_select = None;
                cx.notify();
            }));
        if !self.should_show_native_composer() {
            native_ios_input::hide();
        }
        if !self.facade.has_transport() {
            return root.child(self.onboarding(compact, cx));
        }
        let mut snap = self.facade.snapshot();
        self.sync_employee_draft_into_hire_modal(&snap, window, cx);
        // Sync auto_follow_bottom when user scrolls back to the bottom (`UX-A06`).
        if self.view == View::Chat && !self.auto_follow_bottom {
            let offset = self.scroll.offset();
            let max_offset = self.scroll.max_offset();
            if max_offset.y <= px(0.) || (max_offset.y + offset.y) <= px(24.) {
                self.auto_follow_bottom = true;
            }
        }
        // Auto-load older messages only when the user actually scrolls up to the top of a paginated chat (`UX-05`).
        if self.view == View::Chat
            && !self.auto_follow_bottom
            && !snap.syncing_history
            && let Some(s) = &snap.active_session
            && s.has_more_history
        {
            let offset = self.scroll.offset();
            let max_offset = self.scroll.max_offset();
            let key = (s.summary.id, s.items.len());
            if offset.y < px(-60.) {
                self.last_loaded_total = None;
            } else if max_offset.y > px(0.) && offset.y >= px(-24.) && self.last_loaded_total != Some(key) {
                self.last_loaded_total = Some(key);
                let _ = self
                    .facade
                    .dispatch(AppIntent::LoadOlderMessages { session_id: s.summary.id, step: DEFAULT_CHAT_PAGE_SIZE });
                snap = self.facade.snapshot();
            }
        }
        // Fetch the images the visible chat refers to (once each).
        if let Some(s) = &snap.active_session {
            for path in s.items.iter().filter_map(item_image) {
                if !self.images.contains_key(&path) {
                    self.request_image(s.summary.id, &path);
                }
            }
        }
        self.sync_live_frame(&snap.media_view, window, cx);
        let connected = snap.connected;
        let session_busy = snap.active_session.as_ref().is_some_and(|s| s.summary.busy);
        let inbox_badge = snap.pending_approvals.len() + snap.uncertain_publishes.len();
        let body: AnyElement = match (self.view, snap.active_session.as_ref()) {
            (View::Home, _) => self.home_view(compact, &snap, cx),
            (View::Office, _) => self.office_view(compact, &snap, window, cx),
            (View::Approvals, _) => self.approvals_view(compact, &snap, cx),
            (View::BrowserView, _) => self.browser_view(compact, &snap, cx),
            (View::Settings, _) => self.settings_view(compact, connected, window, cx),
            (View::Admin, _) => self.admin(compact, window, cx),
            (View::Artifacts, Some(s)) => self.artifacts(compact, s, window, cx).into_any_element(),
            (View::Artifacts, None) => div()
                .flex_1()
                .min_w_0()
                .p_4()
                .text_sm()
                .text_color(t.text_muted)
                .child("활성 세션이 없습니다. 먼저 대화를 시작하거나 세션을 선택하세요.")
                .into_any_element(),
            _ => self
                .chat(compact, keyboard_open, connected, snap.syncing_history, snap.active_session.as_ref(), window, cx)
                .into_any_element(),
        };
        let offline_el = (!connected).then(|| self.offline_banner(compact, cx).into_any_element());
        let header_el = self.header(compact, keyboard_open, snap.active_session.as_ref(), cx).into_any_element();
        let mut top_notifications: Vec<AnyElement> =
            snap.alert_banners.iter().map(|alert| self.in_app_alert_banner(compact, alert, cx)).collect();
        if let Some(msg) = self.toast.as_deref() {
            top_notifications.push(self.toast_banner(msg, cx));
        }
        let last_error = snap.last_error.clone();
        let retry_prompt = self.last_sent_prompt.clone();
        let main = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when_some(offline_el, |d, el| d.child(el))
            .child(header_el)
            .child(body)
            .when_some(last_error, |d, e| {
                let err_sel = selectable_text(
                    SharedString::from("sel-last-error"),
                    localize_error_message(&e),
                    vec![],
                    sel_bg,
                    window,
                    cx,
                );
                d.child(
                    div()
                        .flex_none()
                        .mx_3()
                        .mb_1()
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_INPUT_MD))
                        .border_1()
                        .border_color(t.text_danger)
                        .bg(t.surface_elevated)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(t.text_danger)
                        .child(div().flex_1().min_w_0().child(err_sel))
                        .when_some(retry_prompt.clone(), |row, prompt| {
                            row.child(self.btn_secondary(
                                compact,
                                "retry-last-error",
                                "재시도",
                                cx,
                                move |this, _, cx| {
                                    this.send_prompt_text(prompt.clone(), cx);
                                },
                            ))
                        })
                        .child(
                            div()
                                .id("dismiss-last-error")
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(compact, |el| el.w(px(36.)).h(px(36.)))
                                .when(!compact, |el| el.p_1())
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(t.surface_strong))
                                .active(|s| s.opacity(0.72))
                                .child(lucide_icon(LucideIcon::X, 14.0, t.text_danger))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.facade.set_last_error(None);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .when(self.view == View::Chat, |d| d.child(self.composer(compact, keyboard_open, session_busy, window, cx)))
            .when(!top_notifications.is_empty(), |d| {
                d.child(
                    deferred(
                        div()
                            .id("top-notification-stack")
                            .absolute()
                            .top(px(12.))
                            .left_0()
                            .right_0()
                            .px_3()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_2()
                            .children(top_notifications),
                    )
                    .with_priority(30),
                )
            });
        let dim_backdrop = (self.open_select.is_some() || self.show_favorites_tray).then(|| {
            deferred(
                div()
                    .id("select-dim-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.dismiss_overlays_and_blur(window, cx)),
                    ),
            )
            .with_priority(10)
        });
        let show_office_schedule_modal =
            self.office_ui.show_schedule_editor && (snap.is_owner || snap.office_access.can_manage());
        if !compact {
            root.when(self.aside_open, |d| d.child(self.aside_nav(false, inbox_badge, None, window, cx)))
                .child(main)
                .children(dim_backdrop)
                .when(self.show_hire_modal, |d| d.child(self.hire_employee_modal(false, &snap, window, cx)))
                .when(show_office_schedule_modal, |d| {
                    d.child(self.office_schedule_editor_modal(false, &snap, window, cx))
                })
        } else {
            let drawer_insets = Some((insets.safe_area.top, insets.safe_area.bottom, insets.safe_area.left));
            root.child(main)
                .children(dim_backdrop)
                .when(self.aside_open, |d| {
                    d.child(
                        deferred(
                            div()
                                .id("aside-overlay")
                                .absolute()
                                .inset_0()
                                .overflow_hidden()
                                .flex()
                                .child(
                                    div()
                                        .h_full()
                                        .flex_none()
                                        .child(self.aside_nav(true, inbox_badge, drawer_insets, window, cx))
                                        .with_spring("aside-drawer-spring", motion::spring_drawer(), |el, v| {
                                            el.ml(px(-280.0 * (1.0 - v)))
                                        }),
                                )
                                .child(
                                    div()
                                        .id("aside-backdrop")
                                        .flex_1()
                                        .h_full()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.aside_open = false;
                                            this.open_select = None;
                                            cx.notify();
                                        }))
                                        .with_spring("aside-backdrop-spring", motion::spring_drawer(), |el, v| {
                                            el.bg(hsla(0., 0., 0., 0.36 * v.clamp(0.0, 1.0)))
                                        }),
                                ),
                        )
                        .with_priority(30),
                    )
                })
                .when(self.show_hire_modal, |d| d.child(self.hire_employee_modal(true, &snap, window, cx)))
                .when(show_office_schedule_modal, |d| {
                    d.child(self.office_schedule_editor_modal(true, &snap, window, cx))
                })
        }
    }
}

/// Opens the chat window. `connection` is `None` on a phone that isn't paired yet;
/// then `connector` turns a pasted invite into a connection.
pub fn open(
    cx: &mut App,
    options: WindowOptions,
    connection: Option<(Connection, UnboundedReceiver<ClientEvent>)>,
    connector: Option<Connector>,
    default_workspace: String,
) -> WindowHandle<ChatApp> {
    input::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("escape", StopGeneration, None),
        KeyBinding::new("cmd-.", StopGeneration, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-n", NewSession, None),
        KeyBinding::new("cmd-k", FocusSearch, None),
        KeyBinding::new("cmd-f", FocusSearch, None),
        KeyBinding::new("cmd-\\", ToggleAside, None),
    ]);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| ChatApp::new(connection, connector, default_workspace, window, cx))
    })
    .expect("open window")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req_with_tool(tool: &str) -> ApprovalRequest {
        ApprovalRequest {
            approval_id: Uuid::now_v7(),
            task_id: Uuid::now_v7(),
            tool: tool.to_string(),
            input: Default::default(),
            risk: Risk::Medium,
            action_hash: "0123456789abcdef0123456789abcdef".into(),
            expires_at: 0,
            warning: None,
        }
    }

    fn is_forbidden_ui_emoji_codepoint(cp: u32) -> bool {
        (0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp) || cp == 0xFE0F
    }

    #[test]
    fn coinbase_design_tokens_match_design_md_and_ui_has_zero_emojis() {
        let light = DesignTokens::coinbase_light();
        assert!(!light.is_dark);
        assert_eq!(light.hex.surface_canvas, 0xffffff);
        assert_eq!(light.hex.surface_panel, 0xf7f7f7);
        assert_eq!(light.hex.surface_elevated, 0xffffff);
        assert_eq!(light.hex.surface_strong, 0xeef0f3);
        assert_eq!(light.hex.surface_user_bubble, 0xeef0f3);
        assert_eq!(light.hex.surface_code, 0xeef0f3);
        assert_eq!(light.hex.surface_sensitive, 0x0a0b0d);
        assert_eq!(light.hex.text_primary, 0x0a0b0d);
        assert_eq!(light.hex.text_secondary, 0x5b616e);
        assert_eq!(light.hex.text_muted, 0x7c828a);
        assert_eq!(light.hex.text_disabled, 0xa8acb3);
        assert_eq!(light.hex.text_inverse, 0xffffff);
        assert_eq!(light.hex.accent_primary, 0x0052ff);
        assert_eq!(light.hex.accent_active, 0x003ecc);
        assert_eq!(light.hex.accent_disabled, 0xa8b8cc);
        assert_eq!(light.hex.status_info, 0x0052ff);
        assert_eq!(light.hex.status_ok, 0x05b169);
        assert_eq!(light.hex.status_warn, 0xf4b000);
        assert_eq!(light.hex.status_danger, 0xcf202f);
        assert_eq!(light.hex.status_uncertain, 0x0a0b0d);
        assert_eq!(light.hex.border_subtle, 0xeef0f3);
        assert_eq!(light.hex.border_strong, 0xdee1e6);
        assert_eq!(light.hex.border_focus, 0x0052ff);

        let dark = DesignTokens::coinbase_dark();
        assert!(dark.is_dark);
        assert_eq!(dark.hex.surface_canvas, 0x0a0b0d);
        assert_eq!(dark.hex.surface_panel, 0x16181c);
        assert_eq!(dark.hex.surface_elevated, 0x16181c);
        assert_eq!(dark.hex.surface_strong, 0x22252b);
        assert_eq!(dark.hex.surface_user_bubble, 0x22252b);
        assert_eq!(dark.hex.surface_code, 0x22252b);
        assert_eq!(dark.hex.surface_sensitive, 0x0a0b0d);
        assert_eq!(dark.hex.text_primary, 0xffffff);
        assert_eq!(dark.hex.text_secondary, 0xa8acb3);
        assert_eq!(dark.hex.text_muted, 0x7c828a);
        assert_eq!(dark.hex.text_disabled, 0xa8acb3);
        assert_eq!(dark.hex.text_inverse, 0xffffff);
        assert_eq!(dark.hex.accent_primary, 0x0052ff);
        assert_eq!(dark.hex.accent_active, 0x003ecc);
        assert_eq!(dark.hex.accent_disabled, 0xa8b8cc);
        assert_eq!(dark.hex.status_info, 0x0052ff);
        assert_eq!(dark.hex.status_ok, 0x05b169);
        assert_eq!(dark.hex.status_warn, 0xf4b000);
        assert_eq!(dark.hex.status_danger, 0xcf202f);
        assert_eq!(dark.hex.status_uncertain, 0x0a0b0d);
        assert_eq!(dark.hex.border_subtle, 0x22252b);
        assert_eq!(dark.hex.border_strong, 0x32363f);
        assert_eq!(dark.hex.border_focus, 0x0052ff);

        assert_eq!(RADIUS_PILL, 100.0);
        assert_eq!(RADIUS_CARD_XL, 24.0);
        assert_eq!(RADIUS_CARD_LG, 16.0);
        assert_eq!(RADIUS_INPUT_MD, 12.0);
        assert_eq!(QR_SURFACE_LIGHT_HEX, 0xffffff);
        assert_eq!(QR_MODULE_DARK_HEX, 0x0a0b0d);

        assert_eq!(DesignTokens::resolve(AppearanceMode::Light, gpui::WindowAppearance::Dark), light);
        assert_eq!(DesignTokens::resolve(AppearanceMode::Dark, gpui::WindowAppearance::Light), dark);
        assert_eq!(DesignTokens::resolve(AppearanceMode::System, gpui::WindowAppearance::Dark), dark);
        assert_eq!(DesignTokens::resolve(AppearanceMode::System, gpui::WindowAppearance::Light), light);

        // Zero-emoji invariant across all `crates/ui/src/` source files.
        let ui_sources = [
            ("lib.rs", include_str!("lib.rs")),
            ("avatars.rs", include_str!("avatars.rs")),
            ("office.rs", include_str!("office.rs")),
            ("icons.rs", include_str!("icons.rs")),
            ("tokens.rs", include_str!("tokens.rs")),
            ("input.rs", include_str!("input.rs")),
            ("markdown.rs", include_str!("markdown.rs")),
            ("motion.rs", include_str!("motion.rs")),
            ("native_ios_input.rs", include_str!("native_ios_input.rs")),
            ("native_notifications.rs", include_str!("native_notifications.rs")),
        ];
        for (file, src) in ui_sources {
            for (line_no, line) in src.lines().enumerate() {
                for ch in line.chars() {
                    let cp = ch as u32;
                    assert!(
                        !is_forbidden_ui_emoji_codepoint(cp),
                        "forbidden emoji/pictogram U+{cp:04X} found in crates/ui/src/{file}:{}",
                        line_no + 1
                    );
                }
            }
        }
    }

    #[test]
    fn security_ux_forbids_session_approval_for_login_and_blog_publish() {
        assert!(!allows_session_approval(&req_with_tool("mcp__pao__browser_login")));
        assert!(!allows_session_approval(&req_with_tool("mcp__pao__browser_resume")));
        assert!(!allows_session_approval(&req_with_tool("mcp__pao__blog_publish")));
        assert!(allows_session_approval(&req_with_tool("Bash")));
        assert!(allows_session_approval(&req_with_tool("Write")));
        assert!(allows_session_approval(&req_with_tool("mcp__pao__blog_draft_save")));
        assert!(allows_session_approval(&req_with_tool("mcp__pao__workflow_run")));

        let mut force_git = req_with_tool("mcp__pao__git_run");
        force_git.input = r#"{"action":"push","args":["--force","origin","main"]}"#.parse().unwrap();
        assert!(!allows_session_approval(&force_git));

        let mut safe_git = req_with_tool("mcp__pao__git_run");
        safe_git.input = r#"{"action":"push","args":["origin","main"]}"#.parse().unwrap();
        assert!(allows_session_approval(&safe_git));
    }

    #[test]
    fn friendly_approval_titles_map_known_and_unknown_tools() {
        assert_eq!(friendly_approval_title(&req_with_tool("Bash")).0, "터미널 명령 실행");
        for tool in ["Write", "Edit", "MultiEdit", "NotebookEdit"] {
            assert_eq!(friendly_approval_title(&req_with_tool(tool)).0, "파일 수정/저장");
        }
        assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__browser_login")).0, "계정 로그인 자동 입력");
        assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__blog_draft_save")).0, "블로그 임시저장");
        assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__blog_publish")).0, "블로그 최종 공개 발행");
        assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__workflow_run")).0, "멀티 에이전트 워크플로 실행");
        assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__git_run")).0, "Git 작업 실행 (Host 중계)");
        assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__pkg_install")).0, "패키지 설치 (Host 샌드박스)");
        assert_eq!(friendly_approval_title(&req_with_tool("CustomTool")).0, "CustomTool");
    }

    #[test]
    fn model_label_and_ttl_and_unicode_truncation() {
        assert_eq!(model_display_label(None), "기본");
        assert_eq!(model_display_label(Some("")), "기본");
        assert_eq!(model_display_label(Some("sonnet")), "Sonnet");
        assert_eq!(model_display_label(Some("opus")), "Opus");
        assert_eq!(model_display_label(Some("haiku")), "Haiku");
        assert_eq!(model_display_label(Some("gemini-2.5-pro")), "Gemini 2.5 Pro");
        assert_eq!(model_display_label(Some("gpt-5-codex")), "GPT-5 Codex");
        assert_eq!(model_display_label(Some("claude-custom")), "claude-custom");
        assert!(models_for_agent(AgentKind::Agy).iter().any(|(_, m)| *m == Some("gemini-2.5-pro")));
        assert!(models_for_agent(AgentKind::Codex).iter().any(|(_, m)| *m == Some("gpt-5-codex")));

        assert_eq!(approval_ttl_hint(0), None);
        assert_eq!(approval_ttl_hint(1), Some("시간 만료됨 — 다시 요청하세요".into()));
        let future_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
            + 120_000;
        let hint = approval_ttl_hint(future_ms).expect("future hint");
        assert!(hint.contains("분 남음"));

        assert_eq!(truncate_chars("가나다라마바사", 4), "가나다라…");
        assert_eq!(truncate_chars("짧음", 4), "짧음");
    }

    #[test]
    fn localize_error_message_translates_known_english_errors_to_korean() {
        assert!(localize_error_message("unparseable message").contains("메시지 형식"));
        assert!(localize_error_message("host connection is not available").contains("호스트에 연결"));
        assert!(localize_error_message("no session is currently selected").contains("선택된 세션"));
        assert!(localize_error_message("failed to spawn codex: No such file or directory").contains("실행 파일"));
        assert!(localize_error_message("unauthorized").contains("권한"));
        assert!(
            localize_error_message(
                r#"API Error: 404 {"type":"error","error":{"type":"not_found_error","message":"model: gemini-2.5-pro"}}"#
            )
            .contains("404")
        );
        assert_eq!(localize_error_message("이미 한글 오류입니다"), "이미 한글 오류입니다");
    }

    #[test]
    fn ux_auditor_regression_guards_pass() {
        let input_src = include_str!("input.rs");
        let markdown_src = include_str!("markdown.rs");
        let lib_full = include_str!("lib.rs");
        // Strip the unit-test tail so guard string literals don't match themselves.
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

        // 1. No vertical-collapse `.overflow_hidden()` in text/markdown blocks.
        assert!(
            !input_src.contains(".overflow_hidden()"),
            "input.rs must not use .overflow_hidden() (causes Taffy vertical collapse)"
        );
        assert!(
            !markdown_src.contains(".overflow_hidden()"),
            "markdown.rs must not use .overflow_hidden() (causes Taffy vertical collapse)"
        );

        // 2. Every floating popover & dim backdrop must occlude and stop scroll propagation.
        for popover_id in ["composer-favorites-tray", "composer-model-menu", "select-dim-backdrop"] {
            let needle = format!(".id(\"{popover_id}\")");
            let idx = lib_src.find(&needle).unwrap_or_else(|| panic!("missing floating popover `{popover_id}`"));
            let window_slice = &lib_src[idx..(idx + 1100).min(lib_src.len())];
            assert!(
                window_slice.contains(".occlude()"),
                "floating popover `{popover_id}` must call .occlude() to block scroll/pointer passthrough"
            );
            assert!(
                window_slice.contains(".on_scroll("),
                "floating popover `{popover_id}` must call .on_scroll(|_, _, cx| cx.stop_propagation())"
            );
        }
        let select_menu_idx =
            lib_src.find("select-menu-{key}").expect("missing floating select_dropdown menu `select-menu-{key}`");
        let select_menu_slice = &lib_src[select_menu_idx..(select_menu_idx + 1100).min(lib_src.len())];
        assert!(select_menu_slice.contains(".occlude()"), "select_dropdown menu must call .occlude()");
        assert!(select_menu_slice.contains(".on_scroll("), "select_dropdown menu must stop scroll propagation");

        // 3. Aside overlay must respect top safe area / notch inset.
        assert!(lib_src.contains("safe_top + px("), "aside_nav must apply safe_top inset padding below the notch");

        // 4. Native iOS composer bridge hooks must stay wired.
        for hook in [
            "native_ios_input::sync(",
            "native_ios_input::hide()",
            "native_ios_input::blur()",
            "native_ios_input::is_focused()",
            "native_ios_input::set_on_focus_change(",
        ] {
            assert!(lib_src.contains(hook), "missing iOS native composer hook `{hook}`");
        }

        // 5. Removed manual mode / inline composer custom model input must not regress back into the UI.
        for forbidden in ["composer-apply-custom-model", "새 세션 기본 모드:"] {
            assert!(!lib_src.contains(forbidden), "removed UI element `{forbidden}` regressed into lib.rs");
        }
    }

    #[test]
    fn settings_accounts_card_uses_two_line_layout_and_mobile_full_width_refresh() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

        let sec5_idx =
            lib_src.find("// 5. 연결 · 허용 계정 요약 (읽기 전용)").expect("missing section 5 in settings_view");
        let sec5_end =
            lib_src[sec5_idx..].find(".children(accounts_list)").expect("missing accounts_list in section 5");
        let sec5 = &lib_src[sec5_idx..sec5_idx + sec5_end + 30];

        // 1) Each account item in section 5 must render in a vertical 2-line column (`flex_col()`), not a single wrapping row.
        assert!(
            sec5.contains("settings-account-row-") && sec5.contains(".flex_col()"),
            "section 5 account row must use a 2-line vertical flex_col() layout"
        );
        let purpose_idx = sec5.find("용도: {} · 허용 Origin: {}").expect("missing account purpose/origin line");
        let detail_start = sec5[..purpose_idx].rfind(".child(").expect("missing account detail child");
        let purpose_prefix = &sec5[detail_start..purpose_idx];
        assert!(
            !purpose_prefix.contains(".truncate()"),
            "section 5 account detail line must not force single-line .truncate() overflow"
        );

        // 2) On compact (mobile), the refresh button row stacks vertically and the refresh button takes full width.
        let refresh_start = sec5.find("현재 실행 권한:").expect("missing role summary before refresh row");
        let refresh_window = &sec5[refresh_start..];
        assert!(
            refresh_window.contains("\"refresh-settings-accounts\""),
            "missing refresh-settings-accounts button in section 5"
        );
        assert!(
            refresh_window.contains("flex_col().items_stretch()"),
            "section 5 refresh header must stack vertically on compact width"
        );
        assert!(
            refresh_window.contains(".when(compact, |b| b.w_full())"),
            "section 5 refresh accounts button must span full width on compact width"
        );
    }

    #[test]
    fn session_list_moved_from_header_menu_into_aside_nav_below_settings() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

        // 1) Header must no longer render the compact "목록" button or separate show_sessions state.
        assert!(!lib_src.contains("\"목록\","), "header compact '목록' button must be removed");
        assert!(!lib_src.contains("show_sessions"), "obsolete show_sessions toggle must be removed");

        // 2) aside_nav must be scrollable, occluded, stop scroll propagation, and render the session list below "내설정".
        let aside_idx = lib_src.find("fn aside_nav(").expect("missing aside_nav");
        let render_idx = lib_src[aside_idx..].find("impl Render for ChatApp").expect("missing Render impl");
        let aside_src = &lib_src[aside_idx..aside_idx + render_idx];

        assert!(aside_src.contains(".overflow_y_scroll()"), "aside_nav must scroll vertically");
        assert!(aside_src.contains(".occlude()"), "aside_nav must occlude pointer/scroll behind drawer");
        assert!(aside_src.contains(".on_scroll("), "aside_nav must stop scroll propagation");

        let settings_item_idx = aside_src.find("\"내설정\"").expect("missing 내설정 nav item in aside_nav");
        let after_settings = &aside_src[settings_item_idx..];
        for needle in [
            "\"세션 목록\"",
            "session_search_input",
            "\"filter-all\"",
            "\"filter-busy\"",
            ".id(\"sessions\")",
            "\"긴급 중지 (모든 작업 취소)\"",
        ] {
            assert!(after_settings.contains(needle), "aside_nav must render `{needle}` below the 내설정 menu item");
        }
    }

    #[test]
    fn clicking_outside_focused_input_blurs_text_input_and_ios_keyboard() {
        let input_full = include_str!("input.rs");
        let input_src = input_full.split("#[cfg(test)]").next().unwrap_or(input_full);
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

        assert!(
            input_src.contains("fn on_mouse_down_out("),
            "TextInput must define on_mouse_down_out to blur when clicking other elements"
        );
        assert!(
            input_src.contains(".on_mouse_down_out(cx.listener(Self::on_mouse_down_out))"),
            "TextInput::render must bind .on_mouse_down_out"
        );
        let blur_idx = input_src.find("fn on_mouse_down_out(").unwrap();
        let blur_end = input_src[blur_idx..].find("fn on_mouse_up(").expect("missing on_mouse_up");
        let blur_body = &input_src[blur_idx..blur_idx + blur_end];
        assert!(
            blur_body.contains("self.focus_handle.is_focused(window)") && blur_body.contains("window.blur(cx)"),
            "TextInput::on_mouse_down_out must guard focus and call window.blur(cx)"
        );

        let root_idx = lib_src.find(".id(\"pao-root\")").expect("missing pao-root");
        let root_end = lib_src[root_idx..].find(".on_action(").expect("missing on_action on pao-root");
        let root_slice = &lib_src[root_idx..root_idx + root_end];
        assert!(
            root_slice.contains(".capture_any_mouse_down(") && root_slice.contains("native_ios_input::blur()"),
            "pao-root must capture taps outside native iOS input to dismiss the keyboard/cursor"
        );
    }

    fn sample_provider(id: &str, display_name: &str, connected: bool, gate_ready: bool) -> ProviderStatusWire {
        ProviderStatusWire {
            id: id.to_string(),
            provider: "anthropic".to_string(),
            runtime: "cli".to_string(),
            billing: "subscription".to_string(),
            egress: "zero_retention".to_string(),
            gate_ready,
            gate_reason: (!gate_ready).then(|| "Unverified".to_string()),
            display_name: display_name.to_string(),
            default_model: "sonnet".to_string(),
            models: vec![
                ProviderModelWire {
                    model_id: "sonnet".to_string(),
                    label: "Sonnet".to_string(),
                    verification: "verified".to_string(),
                    failure_reason: None,
                },
                ProviderModelWire {
                    model_id: "opus".to_string(),
                    label: "Opus".to_string(),
                    verification: "verified".to_string(),
                    failure_reason: None,
                },
            ],
            connected,
            connection_reason: (!connected).then(|| "CLI 미설치".to_string()),
            quota: None,
        }
    }

    #[test]
    fn composer_model_menu_hides_disconnected_providers_and_includes_auto_option() {
        let providers = vec![
            sample_provider("claude-cli", "Claude Code", true, true),
            sample_provider("codex-cli", "Codex CLI", false, true),
            sample_provider("agy-cli", "Antigravity (agy)", true, false),
        ];
        let visible = selectable_providers(&providers);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, "claude-cli");

        let opts = provider_model_options(visible[0]);
        assert_eq!(opts[0].model_id, AUTO_MODEL_ID);
        assert_eq!(opts[0].label, AUTO_MODEL_OPTION_LABEL);
        assert_eq!(opts[0].verification, "verified");
        assert_eq!(opts.len(), 3);
        assert_eq!(model_display_label(Some(AUTO_MODEL_ID)), "Auto");
        assert_eq!(model_display_label(Some("AUTO")), "Auto");

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(lib_src.contains("selectable_providers("));
        assert!(lib_src.contains("provider_model_options("));
        assert!(lib_src.contains("연결된 AI 플랫폼이 없습니다 (AI 관리 > 프로바이더 확인)"));
        assert!(lib_src.contains("AUTO_MODEL_ID"));
    }

    #[test]
    fn active_work_status_displays_running_model_and_activity_under_stream() {
        let mut vm = ActiveSessionVm {
            summary: SessionSummaryVm {
                id: Uuid::now_v7(),
                profile_id: Some("claude-cli".to_string()),
                agent: AgentKind::Claude,
                model: Some(AUTO_MODEL_ID.to_string()),
                workspace: PathBuf::from("/work"),
                title: None,
                mode: SessionMode::Orchestration,
                busy: true,
                pending_approvals: 0,
                cost_usd: 0.0,
                artifact_count: 0,
                notification: None,
                employee_id: None,
                progress: None,
            },
            items: vec![],
            has_more_history: false,
            total_items: 0,
            streaming: "작업 중".to_string(),
            task: None,
            artifacts: vec![],
            active_route: Some(RouteAttributionWire {
                role_id: "developer".to_string(),
                role_label: "개발자".to_string(),
                tier: "standard".to_string(),
                profile_id: "claude-cli".to_string(),
                model: "claude-sonnet-4-5".to_string(),
                mode: "auto".to_string(),
                activity: Some("코드 분석 및 구현 중".to_string()),
                downgraded_from: None,
                cross_fallback_from: None,
            }),
            active_activity: Some("Read 실행 중 (crates/ui/src/lib.rs)".to_string()),
            assistant_routes: HashMap::new(),
            assistant_metrics: HashMap::new(),
            unified_workflows: vec![],
        };
        let (model_info, activity_info) = format_active_work_status(&vm);
        assert_eq!(model_info, "claude-cli · claude-sonnet-4-5 (개발자 · standard)");
        assert_eq!(activity_info, "자료 확인 중…");

        vm.active_route = None;
        vm.active_activity = None;
        vm.summary.profile_id = None;
        let (fallback_model, fallback_activity) = format_active_work_status(&vm);
        assert_eq!(fallback_model, "Claude · Auto");
        assert_eq!(fallback_activity, "작업 처리 중…");

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let pulse_idx = lib_src.find("\"thinking-dot-pulse\"").expect("missing thinking-dot-pulse");
        let status_idx = lib_src.find(".id(\"active-work-status\")").expect("missing active-work-status");
        assert!(status_idx > pulse_idx, "active-work-status must render below thinking-dot-pulse");
    }

    #[test]
    fn assistant_message_displays_right_aligned_duration_and_tokens_and_route_badge() {
        assert_eq!(format_duration_compact(450), "450ms");
        assert_eq!(format_duration_compact(1800), "1.8s");
        assert_eq!(format_duration_compact(72_000), "1m 12s");

        assert_eq!(format_tokens_compact(0, 0), None);
        assert_eq!(format_tokens_compact(840, 400), Some("1,240 tok (in 840 · out 400)".to_string()));

        assert_eq!(format_turn_metrics_compact(&TurnMetrics::default()), None);
        assert_eq!(
            format_turn_metrics_compact(&TurnMetrics { elapsed_ms: Some(0), input_tokens: 0, output_tokens: 0 }),
            None
        );
        assert_eq!(
            format_turn_metrics_compact(&TurnMetrics { elapsed_ms: Some(1800), input_tokens: 840, output_tokens: 400 }),
            Some("1.8s · 1,240 tok (in 840 · out 400)".to_string())
        );

        let route = RouteAttributionWire {
            role_id: "developer".to_string(),
            role_label: "개발자".to_string(),
            tier: "standard".to_string(),
            profile_id: "codex-cli".to_string(),
            model: "gpt-5-codex".to_string(),
            mode: "auto".to_string(),
            activity: None,
            downgraded_from: Some("heavy".to_string()),
            cross_fallback_from: Some("claude-cli".to_string()),
        };
        let badge = format_route_badge_label(&route);
        assert!(badge.contains("개발자 · standard · gpt-5-codex"));
        assert!(badge.contains("하위 티어 폴백 (heavy)"));
        assert!(badge.contains("교차 전환 (claude-cli)"));

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let asst_idx = lib_src.find("Item::Assistant(text) =>").expect("missing Item::Assistant arm");
        let notice_idx = lib_src[asst_idx..].find("Item::Notice(text) =>").expect("missing Item::Notice arm");
        let asst_slice = &lib_src[asst_idx..asst_idx + notice_idx];
        assert!(asst_slice.contains("assistant-route-"));
        assert!(asst_slice.contains("assistant-metrics-"));
        assert!(asst_slice.contains(".justify_between()"));
    }

    #[test]
    fn workflow_plan_card_and_admin_quota_and_routing_settings_exist_without_emojis() {
        let quota = ProviderQuotaStatusWire {
            supported: true,
            summary: "5시간 한도 78% 남음".to_string(),
            buckets: vec![ProviderQuotaBucketWire {
                label: "5h".to_string(),
                window: "5시간".to_string(),
                remaining_percent: Some(78),
                reset_at: Some("18:00".to_string()),
            }],
            pao_input_tokens: 1200,
            pao_output_tokens: 340,
            pao_cost_micros: 12_500,
            note: None,
        };
        let usage = format_pao_usage_line(&quota);
        assert!(usage.contains("입력 1,200 · 출력 340 토큰"));
        assert!(usage.contains("$0.0125"));

        let p1 = toggle_fallback_priority(&[], "claude-cli");
        assert_eq!(p1, vec!["claude-cli"]);
        let p2 = toggle_fallback_priority(&p1, "codex-cli");
        assert_eq!(p2, vec!["claude-cli", "codex-cli"]);
        let p3 = reorder_fallback_priority(&p2, "codex-cli", true);
        assert_eq!(p3, vec!["codex-cli", "claude-cli"]);
        let p4 = reorder_fallback_priority(&p3, "codex-cli", false);
        assert_eq!(p4, vec!["claude-cli", "codex-cli"]);
        let p5 = toggle_fallback_priority(&p4, "claude-cli");
        assert_eq!(p5, vec!["codex-cli"]);

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        for required in [
            "Item::WorkflowPlan",
            "\"작업 계획표\"",
            "Wave {}",
            "AppIntent::RespondWorkflowPlan",
            "\"승인되어 실행됨\"",
            "\"취소됨\"",
            "AppIntent::RefreshProviderQuotas",
            "\"잔여량 조회 중...\"",
            "\"잔여량 조회 미지원\"",
            "\"연결됨\"",
            "\"미연결\"",
            "\"Auto 모델 라우팅 설정\"",
            "\"pref-complex-plan-confirm\"",
            "\"pref-cross-platform-fallback\"",
            "기본 꺼짐 · 켠 경우에만 선택한 우선순위의 다른 승인·연결 AI로 맥락을 이어받아 전환합니다",
            "AppIntent::UpdateRoutingPreferences",
            "\"위로\"",
            "\"아래로\"",
        ] {
            assert!(lib_src.contains(required), "missing required UI contract token `{required}`");
        }

        for ch in lib_full.chars() {
            let cp = ch as u32;
            assert!(
                !is_forbidden_ui_emoji_codepoint(cp),
                "forbidden emoji/pictogram U+{cp:04X} found in crates/ui/src/lib.rs"
            );
        }
    }

    #[test]
    fn sending_without_active_session_auto_creates_session_instead_of_blocking() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(
            !lib_src.contains("먼저 세션을 만드세요"),
            "composer send must auto-create a session instead of blocking with '먼저 세션을 만드세요'"
        );
        assert!(
            lib_src.contains("AppIntent::CreateSessionAndSend"),
            "composer send without an active session must dispatch AppIntent::CreateSessionAndSend"
        );
    }

    #[test]
    fn quota_gauge_bar_calculates_used_and_output_ratios_and_renders_bars() {
        // Bucket gauge: remaining 78% => used 22% out of 100%.
        let (used, rem, ratio) = quota_bucket_gauge(Some(78)).expect("some remaining pct");
        assert_eq!(used, 22);
        assert_eq!(rem, 78);
        assert!((ratio - 0.22).abs() < 1e-5);

        // Clamps out-of-range values safely and omits bar when unknown.
        assert_eq!(quota_bucket_gauge(Some(120)), Some((0, 100, 0.0)));
        assert_eq!(quota_bucket_gauge(Some(0)), Some((100, 0, 1.0)));
        assert_eq!(quota_bucket_gauge(None), None);

        // PAO cumulative output-vs-total token gauge.
        assert_eq!(pao_token_output_gauge(0, 0), None);
        let (total, out_pct, out_ratio) = pao_token_output_gauge(750, 250).expect("non-zero tokens");
        assert_eq!(total, 1000);
        assert_eq!(out_pct, 25);
        assert!((out_ratio - 0.25).abs() < 1e-5);

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        for required in ["quota-gauge-", "pao-output-gauge-", "총량 대비 출력", "사용 {used}% / 100%"] {
            assert!(lib_src.contains(required), "missing quota gauge UI token `{required}`");
        }
    }

    #[test]
    fn offline_banner_exposes_reconnect_paste_invite_button_for_mobile() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(
            lib_src.contains("reconnect-paste-invite"),
            "offline_banner must render a reconnect-paste-invite button when mobile connector is available"
        );
        assert!(
            lib_src.contains("초대 붙여넣기"),
            "offline_banner must display explicit Korean label '초대 붙여넣기' for mobile re-pairing"
        );
        assert!(
            lib_src.contains("connection_gen"),
            "App::attach must guard old event loops with a connection generation counter"
        );
    }

    #[test]
    fn ai_office_three_tabs_aside_seven_menus_and_unified_card_have_zero_emojis() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let office_src = include_str!("office.rs");

        // 1. Aside navigation exposes AI Office with LucideIcon::Building2 and all 7 primary menus (`UX-03@3`).
        let aside_idx = lib_src.find("fn aside_nav(").expect("missing aside_nav");
        let render_idx = lib_src[aside_idx..].find("impl Render for ChatApp").expect("missing Render impl");
        let aside_src = &lib_src[aside_idx..aside_idx + render_idx];
        assert!(aside_src.contains("LucideIcon::Building2"), "aside_nav must render AI Office with Building2 icon");
        let primary_menus =
            ["\"대화\"", "\"AI 사무실\"", "\"승인함\"", "\"브라우저 관전\"", "\"결과물\"", "\"AI 관리\"", "\"내설정\""];
        let mut prev_pos = 0usize;
        for menu in primary_menus {
            let pos = aside_src.find(menu).unwrap_or_else(|| panic!("aside_nav missing menu {menu}"));
            assert!(pos >= prev_pos, "aside_nav menu {menu} out of expected order");
            prev_pos = pos;
        }

        // 2. AI Office 3-tab UI markers and zero forbidden emojis.
        for token in ["사무실", "업무 현황", "정기 업무", "live.feed", "하위 작업 추가", "pixel_room_avatar"]
        {
            assert!(office_src.contains(token), "office.rs missing required token `{token}`");
        }
        for (line_no, line) in office_src.lines().enumerate() {
            for ch in line.chars() {
                let cp = ch as u32;
                assert!(
                    !is_forbidden_ui_emoji_codepoint(cp),
                    "forbidden emoji/pictogram U+{cp:04X} found in crates/ui/src/office.rs:{}",
                    line_no + 1
                );
            }
        }

        // 3. Parent chat renders collapsible unified_workflows card and batch_approval_notice.
        for token in [
            "unified_workflows",
            "ToggleWorkflowCardCollapsed",
            "batch_approval_notice",
            "representative_skill",
            "일괄 승인",
        ] {
            assert!(lib_src.contains(token), "lib.rs missing required unified workflow token `{token}`");
        }

        // 4. OwnerOnlyForbidden localizes cleanly to Korean.
        assert_eq!(localize_error_message(&FacadeError::OwnerOnlyForbidden.to_string()), "소유자 전용 기능입니다.");
    }

    #[test]
    fn session_display_name_prefers_title_and_falls_back_to_new_chat_instead_of_device_id() {
        let base = SessionSummaryVm {
            id: Uuid::now_v7(),
            profile_id: None,
            agent: AgentKind::Claude,
            model: None,
            workspace: PathBuf::from("/Users/me/.pao/devices/5210bbb02cf4"),
            title: None,
            mode: SessionMode::Orchestration,
            busy: false,
            pending_approvals: 0,
            cost_usd: 0.0,
            artifact_count: 0,
            notification: None,
            employee_id: None,
            progress: None,
        };
        assert_eq!(session_display_name(&base), "새 대화");
        assert!(!session_display_name(&base).contains("5210bbb02cf4"));

        let mut blank = base.clone();
        blank.title = Some("   ".to_string());
        assert_eq!(session_display_name(&blank), "새 대화");

        let mut titled = base;
        titled.title = Some("네이버 블로그 주간 초안".to_string());
        assert_eq!(session_display_name(&titled), "네이버 블로그 주간 초안");
    }

    #[test]
    fn aside_new_session_appears_after_session_search_input() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let aside_idx = lib_src.find("fn aside_nav(").expect("missing aside_nav");
        let render_idx = lib_src[aside_idx..].find("impl Render for ChatApp").expect("missing Render impl");
        let aside_src = &lib_src[aside_idx..aside_idx + render_idx];

        let search_idx = aside_src.find("session_search_input").expect("missing session_search_input in aside_nav");
        let new_session_idx = aside_src.find("\"aside-new-session\"").expect("missing aside-new-session in aside_nav");
        let filter_all_idx = aside_src.find("\"filter-all\"").expect("missing filter-all in aside_nav");
        let nav_heading_idx = aside_src.find("\"탐색\"").expect("missing 탐색 heading in aside_nav");

        assert!(
            search_idx < new_session_idx && new_session_idx < filter_all_idx,
            "aside-new-session must appear directly below session_search_input and above filter-all"
        );
        // Ensure aside-new-session is not rendered above the navigation heading in the root container.
        let root_nav_section = &aside_src[aside_src.find(".id(\"aside-nav\")").expect("missing aside-nav id")..];
        let root_heading_idx = root_nav_section.find("\"탐색\"").expect("missing 탐색 in root aside-nav");
        assert!(
            !root_nav_section[..root_heading_idx].contains("aside-new-session"),
            "aside-new-session must be removed from the top of aside-nav above 탐색"
        );
        let _ = nav_heading_idx;
    }

    #[test]
    fn office_ui_supports_per_device_read_only_and_manage_controls() {
        assert_eq!(office_access_label(OfficeAccessLevel::Off), "차단");
        assert_eq!(office_access_label(OfficeAccessLevel::ReadOnly), "읽기 전용");
        assert_eq!(office_access_label(OfficeAccessLevel::Manage), "관리 허용");

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let office_src = include_str!("office.rs");

        for token in [
            "AppIntent::SetDeviceOfficeAccess",
            "OfficeAccessLevel::Off",
            "OfficeAccessLevel::ReadOnly",
            "OfficeAccessLevel::Manage",
            "\"AI 사무실 권한\"",
        ] {
            assert!(lib_src.contains(token), "lib.rs missing ORCH-15 device office access token `{token}`");
        }

        for token in [
            "snap.office_access.can_read()",
            "snap.office_access.can_manage()",
            "이 기기에는 AI 사무실 접근 권한이 차단되어 있습니다. Mac의 AI 관리 → 기기에서 이 기기의 권한(읽기 전용 또는 관리 허용)을 켜면 바로 열립니다.",
            "읽기 전용 권한으로 AI 사무실을 보고 있습니다. 방·업무·정기 업무 관리는 Mac의 AI 관리 → 기기에서 '관리 허용'으로 바꾸면 사용할 수 있습니다.",
        ] {
            assert!(office_src.contains(token), "office.rs missing ORCH-15@2 token `{token}`");
        }
        assert!(
            !office_src.contains("office-schedule-owner-only-notice"),
            "office.rs must remove owner-only schedule notice once Manage devices can edit schedules (ORCH-15@2)"
        );
        assert!(
            !office_src.contains(".when(snap.is_owner,"),
            "office.rs room/task/schedule mutation controls must gate on can_manage"
        );
    }

    #[test]
    fn preview_two_lines_collapses_long_korean_and_multiline_text_without_losing_short_text() {
        // Short single-line and 2-line texts remain untouched and not truncated.
        assert_eq!(preview_two_lines("", 38), (String::new(), false));
        assert_eq!(preview_two_lines("   \n  ", 38), (String::new(), false));
        assert_eq!(
            preview_two_lines("성수동 카페 후기 초안 작성해줘", 38),
            ("성수동 카페 후기 초안 작성해줘".into(), false)
        );
        assert_eq!(
            preview_two_lines("첫째 줄 요약입니다.\n둘째 줄 요약입니다.", 38),
            ("첫째 줄 요약입니다.\n둘째 줄 요약입니다.".into(), false)
        );
        // Trailing newline alone does not count as a 3rd visible line.
        assert_eq!(preview_two_lines("첫째 줄\n둘째 줄\n\n", 38), ("첫째 줄\n둘째 줄".into(), false));

        // 3+ explicit lines collapse to 2 lines while preserving the newline between line 1 and line 2.
        let three_lines = "실패 원인: 네이버 로그인 세션 만료\n조치 방법: 브라우저에서 재로그인\n추가 로그: HTTP 401";
        let (preview, truncated) = preview_two_lines(three_lines, 38);
        assert!(truncated);
        assert_eq!(preview, "실패 원인: 네이버 로그인 세션 만료\n조치 방법: 브라우저에서 재로그인…");
        assert!(preview.contains('\n'), "explicit newline between lines 1 and 2 must be preserved");

        // Long single-line Korean string (> 2 * width chars) truncates cleanly on UTF-8 char boundaries.
        let long_korean = "가".repeat(90);
        let (preview_long, truncated_long) = preview_two_lines(&long_korean, 38);
        assert!(truncated_long);
        assert!(preview_long.ends_with('…'));
        assert_eq!(preview_long.chars().count(), 38 * 2);

        // Exact 2 * width chars fits without truncation.
        let exact_two = "나".repeat(76);
        assert_eq!(preview_two_lines(&exact_two, 38), (exact_two.clone(), false));

        // Line 1 short + line 2 longer than width truncates line 2 within width chars and keeps newline.
        let mixed = format!("제목 요약\n{}", "다".repeat(50));
        let (preview_mixed, truncated_mixed) = preview_two_lines(&mixed, 38);
        assert!(truncated_mixed);
        let mut lines = preview_mixed.split('\n');
        assert_eq!(lines.next(), Some("제목 요약"));
        let second = lines.next().expect("second line must exist");
        assert!(second.ends_with('…'));
        assert_eq!(second.chars().count(), 38);
        assert!(lines.next().is_none());
    }

    #[test]
    fn office_and_chat_support_two_line_expand_collapse_and_no_double_plus_buttons() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let office_src = include_str!("office.rs");

        // Chat user bubble uses preview_two_lines + expanded_chat_prompts + chat-prompt-toggle-{i}.
        for token in
            ["expanded_chat_prompts", "preview_two_lines(text,", "chat-prompt-toggle-{i}", "\"더 보기\"", "\"접기\""]
        {
            assert!(lib_src.contains(token), "lib.rs missing UX-09 chat collapsible token `{token}`");
        }

        // Office task summary & schedule prompt use preview_two_lines + toggle buttons.
        for token in [
            "expanded_task_summaries",
            "expanded_schedule_prompts",
            "office-task-summary-toggle-",
            "office-sched-prompt-toggle-",
            "crate::preview_two_lines(&task.summary,",
            "crate::preview_two_lines(&sched.prompt,",
            "\"새 방 추가\"",
            "\"새 업무\"",
            "\"새 정기 업무\"",
        ] {
            assert!(office_src.contains(token), "office.rs missing UX-09 / ORCH-15@2 token `{token}`");
        }

        // Duplicate '+' labels next to LucideIcon::Plus must never appear in office.rs.
        for forbidden in ["\"+ 새 방 추가\"", "\"+ 새 업무\"", "\"+ 새 정기 업무\""] {
            assert!(
                !office_src.contains(forbidden),
                "office.rs must not duplicate '+' alongside LucideIcon::Plus: found {forbidden}"
            );
        }
    }

    #[test]
    fn awaiting_review_workflow_card_renders_confirm_and_ask_buttons() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

        for token in [
            "unified-workflow-review-actions-",
            "wf-review-confirm-",
            "wf-review-ask-",
            "\"확인\"",
            "\"질문하기\"",
            "AppIntent::ResolveWorkflowReview",
        ] {
            assert!(lib_src.contains(token), "lib.rs missing awaiting_review action token `{token}`");
        }
    }

    #[test]
    fn employee_subtasks_notifications_and_gauge_tokens_present_without_emoji() {
        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        let office_src = include_str!("office.rs");

        for token in [
            "RequestEmployeeDraftFromChat",
            "in_app_alert_banner",
            "take_pending_os_notifications",
            "render_progress_gauge",
            "SessionNotificationBadge::NeedsInput",
            "SessionNotificationBadge::CompletedUnread",
            "avatar_picker",
            "subtask_list_editor",
        ] {
            assert!(lib_src.contains(token), "lib.rs missing UX-11/UX-12/ORCH-18 token `{token}`");
        }
        for token in ["pixel_employee_avatar", "render_progress_gauge", "schedule_subtasks"] {
            assert!(office_src.contains(token), "office.rs missing UX-11/ORCH-18 token `{token}`");
        }
    }

    #[test]
    fn ios_native_composer_hides_for_all_modals_and_subtasks_use_multiline_scroll() {
        assert!(compute_show_native_composer(true, false, false, false, false, false, false, true));
        assert!(!compute_show_native_composer(false, false, false, false, false, false, false, true));
        assert!(!compute_show_native_composer(true, true, false, false, false, false, false, true));
        assert!(!compute_show_native_composer(true, false, true, false, false, false, false, true));
        assert!(!compute_show_native_composer(true, false, false, true, false, false, false, true));
        assert!(!compute_show_native_composer(true, false, false, false, true, false, false, true));
        assert!(!compute_show_native_composer(true, false, false, false, false, true, false, true));
        assert!(!compute_show_native_composer(true, false, false, false, false, false, true, true));
        assert!(!compute_show_native_composer(true, false, false, false, false, false, false, false));

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(lib_src.contains("should_show_native_composer()"));
        assert!(lib_src.contains("self.multiline_field("));
        let mf_idx = lib_src.find("pub(crate) fn multiline_field(").expect("multiline_field must exist");
        let mf_slice = &lib_src[mf_idx..(mf_idx + 900).min(lib_src.len())];
        assert!(!mf_slice.contains("overflow_y_scroll()"), "multiline_field must auto-grow without nested scroll");
        assert!(lib_src.contains("AppIntent::SetDeviceLocalCliControl"));
        assert!(lib_src.contains("AppIntent::LoadLocalWorkspaces"));
        assert!(lib_src.contains("ws-preset-"));
        assert!(lib_src.contains("ws-recent-"));
    }

    #[test]
    fn chat_model_menu_scopes_models_to_selected_platform_and_sanitizes_mismatched_models() {
        let mut google = sample_provider("google-direct", "Google Direct", true, true);
        google.provider = "google".to_string();
        google.default_model = "gemini-2.5-pro".to_string();
        google.models = vec![
            ProviderModelWire {
                model_id: "gemini-2.5-pro".to_string(),
                label: "Gemini 2.5 Pro".to_string(),
                verification: "verified".to_string(),
                failure_reason: None,
            },
            ProviderModelWire {
                model_id: "claude-sonnet-4-5".to_string(),
                label: "Claude leak".to_string(),
                verification: "verified".to_string(),
                failure_reason: None,
            },
        ];
        assert_eq!(provider_agent_kind(&google), AgentKind::Agy);
        let google_opts = provider_model_options(&google);
        assert_eq!(google_opts.len(), 2);
        assert_eq!(google_opts[0].model_id, AUTO_MODEL_ID);
        assert_eq!(google_opts[1].model_id, "gemini-2.5-pro");

        let mut codex = sample_provider("codex-cli", "Codex CLI", true, true);
        codex.provider = "openai".to_string();
        codex.default_model = "o3".to_string();
        codex.models = vec![ProviderModelWire {
            model_id: "o3".to_string(),
            label: "o3".to_string(),
            verification: "verified".to_string(),
            failure_reason: None,
        }];
        assert_eq!(provider_agent_kind(&codex), AgentKind::Codex);
        assert_eq!(sanitized_model_for_chat(Some("claude-sonnet-4-5"), Some(&codex), AgentKind::Codex), None);
        assert_eq!(sanitized_model_for_chat(Some("o3"), Some(&codex), AgentKind::Codex), Some("o3"));
        assert_eq!(sanitized_model_for_chat(Some("gemini-2.5-pro"), None, AgentKind::Claude), None);
        assert_eq!(sanitized_model_for_chat(Some(AUTO_MODEL_ID), Some(&codex), AgentKind::Codex), Some(AUTO_MODEL_ID));

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(!lib_src.contains("settings-create-session"), "settings must not contain session_create_card");
        assert!(!lib_src.contains("pref-def-agent"), "settings must not contain execution_card");
        assert!(lib_src.contains("pref-test-notif"), "settings must contain test notification button");
        assert!(lib_src.contains("aside-workspace-toggle"), "aside_nav must host local workspace picker toggle");
        assert!(lib_src.contains("composer-platform-tab-"), "composer model menu must use single-platform tabs");
    }

    #[test]
    fn mobile_alert_banner_attachments_and_toolbar_prevent_overflow() {
        assert_eq!(
            display_attachment_name(Path::new(
                "/tmp/clipflow-uploads/upl_5a5530e00e0845f196db1234567890ab_01937c8b-1234-7000-8000-000000000001_IMG_1024.mov"
            )),
            "IMG_1024.mov"
        );
        assert_eq!(
            display_attachment_name(Path::new("/tmp/uploads/upl_0123456789abcdef0123456789abcdef_샘플_사진.png")),
            "샘플_사진.png"
        );
        assert_eq!(
            display_attachment_name(Path::new("/tmp/01937c8b-1234-7000-8000-000000000001_demo.jpg")),
            "demo.jpg"
        );
        assert_eq!(display_attachment_name(Path::new("/Users/joeun/Desktop/demo.mp4")), "demo.mp4");

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(lib_src.contains("display_attachment_name(path)"));
        assert!(lib_src.contains("overflow_y_scroll()"));
        assert!(lib_src.contains("when(compact, |d| d.flex_1().min_w_0())"));
    }

    #[test]
    fn tc05_running_and_paused_employee_bar_scoped_to_active_session_and_labeled() {
        let sid_a = Uuid::now_v7();
        let sid_b = Uuid::now_v7();
        let emp = OfficeScheduleWire {
            id: "emp-1".into(),
            room_id: "marketing-room".into(),
            name: "리서치 직원".into(),
            prompt: "조사".into(),
            representative_skill: None,
            cron_expr: "0 9 * * *".into(),
            enabled: false,
            last_run_at: None,
            next_run_at: None,
            last_status: Some("paused".into()),
            last_task_id: None,
            avatar_key: "emp-writer".into(),
            subtasks: Vec::new(),
            favorite: false,
            is_running: true,
            completed_steps: 0,
            total_steps: 2,
            active_session_id: Some(sid_a),
            active_step_title: Some("자료 수집".into()),
            experimental: false,
            kill_date: None,
            target_success_rate_pct: None,
            eval_summary: None,
        };
        assert!(should_show_running_employee_in_session(&emp, Some(sid_a)));
        assert!(!should_show_running_employee_in_session(&emp, Some(sid_b)));
        assert!(!should_show_running_employee_in_session(&emp, None));

        assert_eq!(
            running_employee_bar_label("리서치 직원", "자료 수집", true, false),
            "리서치 직원 일시 중지 (대화 입력 시 재개) · 자료 수집"
        );
        assert_eq!(
            running_employee_bar_label("리서치 직원", "자료 수집", false, true),
            "리서치 직원 (확인 필요) · 자료 수집"
        );
        assert_eq!(
            running_employee_bar_label("리서치 직원", "자료 수집", false, false),
            "리서치 직원 작업 중 · 자료 수집"
        );

        let lib_full = include_str!("lib.rs");
        let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
        assert!(lib_src.contains("settings-api-keys-card"), "settings must contain Direct API keys card");
        for pid in ["anthropic-direct", "google-direct", "raon-direct", "openai-direct"] {
            assert!(lib_src.contains(pid), "settings API keys card must include {pid}");
        }
    }

    #[test]
    fn tc06_provider_labels_session_sync_and_connected_draft_default() {
        let make_provider = |id: &str, provider: &str, name: &str, connected: bool| ProviderStatusWire {
            id: id.into(),
            provider: provider.into(),
            runtime: "api".into(),
            billing: "metered".into(),
            egress: "cloud".into(),
            gate_ready: connected,
            gate_reason: None,
            display_name: name.into(),
            default_model: String::new(),
            models: Vec::new(),
            connected,
            connection_reason: None,
            quota: None,
        };
        let providers = vec![
            make_provider("claude-cli", "anthropic", "Claude Code", false),
            make_provider("agy-cli", "antigravity", "Antigravity CLI (agy)", true),
            make_provider("raon-direct", "openai", "Krafton Raon API", true),
        ];

        // 1. Profile display label prefers profile_id (raon-direct -> Krafton Raon API, not Codex CLI)
        assert_eq!(profile_display_label(Some("raon-direct"), AgentKind::Codex), "Krafton Raon API");
        assert_eq!(profile_display_label(Some("google-direct"), AgentKind::Agy), "Google Gemini API");
        assert_eq!(profile_display_label(None, AgentKind::Codex), "Codex CLI");

        // 2. Existing session with profile_id == None NEVER inherits local draft_profile_id
        let (agent, pid) = resolve_composer_provider(
            Some((AgentKind::Codex, None)),
            AgentKind::Codex,
            Some("raon-direct"),
            Some(&providers),
        );
        assert_eq!(agent, AgentKind::Codex);
        assert_eq!(pid, "codex-cli");

        // Existing session with explicit profile_id preserves it across devices
        let (agent, pid) = resolve_composer_provider(
            Some((AgentKind::Codex, Some("raon-direct"))),
            AgentKind::Claude,
            None,
            Some(&providers),
        );
        assert_eq!(agent, AgentKind::Codex);
        assert_eq!(pid, "raon-direct");

        // 3. New draft chat never defaults to disconnected Claude; picks first connected provider
        let (draft_agent, draft_pid) =
            resolve_draft_provider(AgentKind::Claude, None, Some(&providers));
        assert_eq!(draft_agent, AgentKind::Agy);
        assert_eq!(draft_pid.as_deref(), Some("agy-cli"));

        // Disconnected draft_profile_id falls back to first connected provider
        let (draft_agent, draft_pid) =
            resolve_draft_provider(AgentKind::Claude, Some("claude-cli"), Some(&providers));
        assert_eq!(draft_agent, AgentKind::Agy);
        assert_eq!(draft_pid.as_deref(), Some("agy-cli"));

        // Connected draft_profile_id is preserved
        let (draft_agent, draft_pid) =
            resolve_draft_provider(AgentKind::Claude, Some("raon-direct"), Some(&providers));
        assert_eq!(draft_agent, AgentKind::Codex);
        assert_eq!(draft_pid.as_deref(), Some("raon-direct"));
    }
}
