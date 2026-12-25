//! Chat UI shared by the desktop and iOS apps (GPUI). All state lives on the host;
//! this renders `AppFacade` projections (`AppSnapshot` / `AdminPanelVm`) and dispatches `AppIntent`s.
//! Visual styling binds exclusively to `DesignTokens` (`tokens.rs` ↔ root `DESIGN.md` Coinbase).

pub mod avatars;
mod chat_format;
pub mod icons;
pub mod input;
mod integrations;
pub mod markdown;
pub mod motion;
pub mod native_ios_input;
pub mod native_ios_picker;
pub mod native_notifications;
mod office;
mod plans;
mod policy_ui;
pub mod tokens;

pub use tokens::*;

use gpui::{
    AnimationExt, AnyElement, App, Context, Entity, Focusable, FontWeight, Image, ImageFormat,
    KeyBinding, MouseButton, ScrollHandle, SharedString, Window, WindowHandle, WindowOptions, actions, deferred, div,
    hsla, prelude::*, px, relative,
};
use icons::{LucideIcon, lucide_icon};
use input::{EscapePressed, Submitted, TextInput, selectable_text};
use integrations::McpForm;
use pao_client::facade::{
    AdminResource, AppFacade, AppIntent, AppSection, AppearanceMode,
    DEFAULT_CHAT_PAGE_SIZE, DispatchAck, FacadeError, SessionMode,
    auto_assign_session_mode,
};
use pao_client::{ClientEvent, Connection};
use pao_protocol::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;


mod admin_view;
mod chat_view;
mod employee_modal;
mod helpers;
mod settings_view;
mod sidebar;
mod skill_modal;
mod views;
mod widgets;

use helpers::*;

actions!(pao_ui, [StopGeneration, OpenSettings, NewSession, FocusSearch, ToggleAside]);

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
    Integrations,
    Skills,
    Stats,
    Audit,
}

const ADMIN_TABS: &[(AdminTab, &str, &str)] = &[
    (AdminTab::Devices, "devices", "기기"),
    (AdminTab::Providers, "providers", "런타임·모델"),
    (AdminTab::Workflows, "workflows", "워크플로"),
    (AdminTab::Accounts, "accounts", "계정"),
    (AdminTab::Integrations, "integrations", "연동(MCP)"),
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
    DeleteMcpIntegration(String),
    DeleteOfficeRoom(String),
    DeleteOfficeSchedule(String),
    DeletePlan(String),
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
    open_subtask_assignee_select: Option<String>,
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
    account_search_input: Entity<TextInput>,
    mcp_form: Option<McpForm>,
    mcp_testing_id: Option<String>,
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
    /// Extra writable directory path input in `AI 관리 → 기기` HostPolicy editor.
    policy_dir_input: Entity<TextInput>,
    /// Target cache key for persisting `client_cache.json` across restarts.
    cache_key: Option<String>,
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
    /// Local editor/form inputs for `업무 계획` (`crates/ui/src/plans.rs`).
    plans_ui: plans::PlansUiState,
    /// In-app Skill viewer & editor modal state (`crates/ui/src/skill_modal.rs`).
    skill_ui: skill_modal::SkillEditorUiState,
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


impl ChatApp {
    pub(crate) fn should_show_native_composer(&self) -> bool {
        compute_show_native_composer(
            self.view == View::Chat,
            self.aside_open,
            self.open_select.is_some() || self.open_subtask_assignee_select.is_some(),
            self.show_favorites_tray,
            self.show_hire_modal || self.office_ui.show_schedule_editor || self.plans_ui.show_editor || self.skill_ui.show,
            self.renaming_session.is_some(),
            self.account_form.is_some() || self.mcp_form.is_some(),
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
            TextInput::new(cx, "직접 모델 ID 입력 (예: claude-sonnet-5-5, gemini-4-neon-high, o3)", "").single_line()
        });
        let skill_path_input =
            cx.new(|cx| TextInput::new(cx, "스킬 폴더 경로 (예: /path/to/my-skill)", "").single_line());
        let account_search_input =
            cx.new(|cx| TextInput::new(cx, "도메인·서비스명 검색 (예: naver.com, github.com)", "").single_line());
        let policy_dir_input =
            cx.new(|cx| TextInput::new(cx, "직접 경로 입력 (예: ~/Downloads 또는 ~/Projects)", "").single_line());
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
        let plans_ui = plans::PlansUiState::new(window, cx);
        let skill_ui = skill_modal::SkillEditorUiState::new(cx);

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
        let mut prev_account_search_query = String::new();
        cx.observe(&account_search_input, move |_this, input, cx| {
            let query = input.read(cx).text().to_string();
            if query != prev_account_search_query {
                prev_account_search_query = query;
                cx.notify();
            }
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
            open_subtask_assignee_select: None,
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
            account_search_input,
            mcp_form: None,
            mcp_testing_id: None,
            onboarding_error: None,
            favorite_skills: HashSet::new(),
            model_input,
            show_workspace_picker: false,
            model_menu_profile_id: None,
            skill_path_input,
            policy_dir_input,
            cache_key: None,
            last_sent_prompt: None,
            toast: None,
            toast_seq: 0,
            toast_dismissing: false,
            alert_auto_dismiss_scheduled: HashSet::new(),
            dismissing_alerts: HashSet::new(),
            connection_gen: 0,
            office_ui,
            plans_ui,
            skill_ui,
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
        let key = conn.cache_key().to_string();
        if let Some(cached) = pao_client::cache::load_default(&key) {
            self.facade.hydrate_from_cache(cached);
        }
        self.cache_key = Some(key);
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
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::McpIntegrations));
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Devices));
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::HostPolicy));
                    let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Skills));
                    if self.skill_ui.saving {
                        self.close_skill_editor(cx);
                        self.show_toast("스킬을 저장했습니다 (새 패치 버전 적용)", cx);
                    }
                }
                if let QueryResult::McpTestResult { integration } = result {
                    if self.mcp_testing_id.as_deref() == Some(integration.id.as_str()) {
                        self.mcp_testing_id = None;
                    }
                    if let Some(err) = &integration.last_error {
                        self.show_toast(format!("{} 연결 실패: {err}", integration.display_name), cx);
                    } else {
                        self.show_toast(
                            format!("{} 연결 성공 · 도구 {}개", integration.display_name, integration.cached_tools.len()),
                            cx,
                        );
                    }
                } else if let QueryResult::Error { message } = result {
                    self.mcp_testing_id = None;
                    if self.skill_ui.show {
                        self.skill_ui.saving = false;
                        self.skill_ui.error = Some(localize_error_message(message));
                    }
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
        if let Some(key) = &self.cache_key {
            self.facade.save_cache_if_needed(key, &ev);
        }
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
        self.open_subtask_assignee_select = None;
        self.show_favorites_tray = false;
        cx.notify();
    }

    fn handle_escape(&mut self, cx: &mut Context<Self>) {
        if self.skill_ui.show {
            return self.close_skill_editor(cx);
        }
        if self.open_subtask_assignee_select.take().is_some() {
            return cx.notify();
        }
        if self.show_hire_modal {
            self.show_hire_modal = false;
            self.hire_error = None;
            self.hire_draft_applied = false;
            self.open_subtask_assignee_select = None;
            let _ = self.facade.dispatch(AppIntent::ClearEmployeeDraft);
            return cx.notify();
        }
        if self.office_ui.show_schedule_editor {
            self.office_ui.show_schedule_editor = false;
            self.office_ui.editing_schedule_id = None;
            self.office_ui.schedule_form_error = None;
            self.open_subtask_assignee_select = None;
            return cx.notify();
        }
        if self.plans_ui.show_editor {
            self.plans_ui.show_editor = false;
            self.plans_ui.editing_plan_id = None;
            self.plans_ui.form_error = None;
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
                self.show_toast("파일 선택창을 열지 못했습니다", cx);
            }
        }
        #[cfg(not(target_os = "ios"))]
        {
            let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("첨부할 파일 선택 (이미지·영상·문서)".into()),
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
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::HostPolicy));
            }
            AdminTab::Accounts => {
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Accounts));
            }
            AdminTab::Integrations => {
                let _ = self.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::McpIntegrations));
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
        self.sync_skill_detail_into_editor(window, cx);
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
        let show_plan_editor_modal =
            self.plans_ui.show_editor && (snap.is_owner || snap.office_access.can_manage());
        if !compact {
            root.when(self.aside_open, |d| d.child(self.aside_nav(false, inbox_badge, None, window, cx)))
                .child(main)
                .children(dim_backdrop)
                .when(self.show_hire_modal, |d| d.child(self.hire_employee_modal(false, &snap, window, cx)))
                .when(show_office_schedule_modal, |d| {
                    d.child(self.office_schedule_editor_modal(false, &snap, window, cx))
                })
                .when(show_plan_editor_modal, |d| d.child(self.plan_editor_modal(false, &snap, window, cx)))
                .when(self.skill_ui.show, |d| d.child(self.skill_editor_modal(false, window, cx)))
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
                .when(show_plan_editor_modal, |d| d.child(self.plan_editor_modal(true, &snap, window, cx)))
                .when(self.skill_ui.show, |d| d.child(self.skill_editor_modal(true, window, cx)))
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
mod tests;
