//! Chat UI shared by the desktop and iOS apps (GPUI). All state lives on the host;
//! this renders `AppFacade` projections (`AppSnapshot` / `AdminPanelVm`) and dispatches `AppIntent`s.

pub mod input;
pub mod markdown;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, FontWeight, Hsla, Image, ImageFormat, ScrollHandle,
    SharedString, Window, WindowAppearance, WindowHandle, WindowOptions, div, img, prelude::*, px, relative, rgb,
};
use input::{Submitted, TextInput};
use pao_client::facade::{ActiveSessionVm, AdminResource, AppFacade, AppIntent, DispatchAck};
use pao_client::{ClientEvent, Connection, Item};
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

const MODELS: &[(&str, Option<&str>)] =
    &[("기본", None), ("Opus", Some("opus")), ("Sonnet", Some("sonnet")), ("Haiku", Some("haiku"))];

/// Creates a connection from a pairing invite (the phone's onboarding).
pub type Connector = Box<dyn Fn(&str) -> Result<(Connection, UnboundedReceiver<ClientEvent>), String>>;

#[derive(Clone, Copy)]
struct Theme {
    bg: Hsla,
    panel: Hsla,
    border: Hsla,
    text: Hsla,
    muted: Hsla,
    user_bubble: Hsla,
    code_bg: Hsla,
    accent: Hsla,
    danger: Hsla,
    warn: Hsla,
    ok: Hsla,
}

impl Theme {
    fn for_appearance(a: WindowAppearance) -> Self {
        let dark = matches!(a, WindowAppearance::Dark | WindowAppearance::VibrantDark);
        if dark {
            Theme {
                bg: rgb(0x1e1f22).into(),
                panel: rgb(0x2b2d31).into(),
                border: rgb(0x3a3c42).into(),
                text: rgb(0xe8e8ea).into(),
                muted: rgb(0x9a9ca3).into(),
                user_bubble: rgb(0x3b4252).into(),
                code_bg: rgb(0x34363c).into(),
                accent: rgb(0x5b8def).into(),
                danger: rgb(0xe5534b).into(),
                warn: rgb(0xd29922).into(),
                ok: rgb(0x3fb950).into(),
            }
        } else {
            Theme {
                bg: rgb(0xffffff).into(),
                panel: rgb(0xf4f4f5).into(),
                border: rgb(0xe2e2e5).into(),
                text: rgb(0x1f2328).into(),
                muted: rgb(0x6e7781).into(),
                user_bubble: rgb(0xeaeef6).into(),
                code_bg: rgb(0xeff1f3).into(),
                accent: rgb(0x2f6feb).into(),
                danger: rgb(0xcf222e).into(),
                warn: rgb(0x9a6700).into(),
                ok: rgb(0x1a7f37).into(),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Chat,
    Artifacts,
    Admin,
}

#[derive(Clone, Copy, PartialEq)]
enum AdminTab {
    Devices,
    Workflows,
    Accounts,
    Skills,
    Stats,
    Audit,
}

const ADMIN_TABS: &[(AdminTab, &str)] = &[
    (AdminTab::Devices, "기기"),
    (AdminTab::Workflows, "워크플로"),
    (AdminTab::Accounts, "계정"),
    (AdminTab::Skills, "스킬"),
    (AdminTab::Stats, "통계"),
    (AdminTab::Audit, "감사 로그"),
];

const F_ID: &str = "ID (영문, 예: naver-main)";
const F_SERVICE: &str = "서비스 이름";
const F_ALIAS: &str = "별칭";
const F_PURPOSE: &str = "용도";
const F_ORIGIN: &str = "사이트 주소 (예: https://nid.naver.com)";
const F_USERNAME: &str = "아이디";
const F_PASSWORD: &str = "비밀번호 (수정 시 비우면 유지)";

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

pub struct ChatApp {
    facade: AppFacade<Connection>,
    connector: Option<Connector>,
    composer: Entity<TextInput>,
    workspace: Entity<TextInput>,
    scroll: ScrollHandle,
    composer_scroll: ScrollHandle,
    theme: Theme,
    /// Phone layout: the session list replaces the main area until a session is picked.
    show_sessions: bool,
    /// Phone layout: model picker collapses into a compact header pill until tapped.
    show_model_picker: bool,
    /// Approval cards whose technical details drawer is currently expanded.
    expanded_approvals: HashSet<ApprovalId>,
    view: View,
    admin_tab: AdminTab,
    model: Option<&'static str>,
    /// Images shown inline or in the viewer, by the path they were requested with.
    images: HashMap<PathBuf, (Arc<Image>, Option<f32>)>,
    image_requests: HashMap<uuid::Uuid, PathBuf>,
    requested: HashSet<PathBuf>,
    artifact: Option<PathBuf>,
    /// Artifact waiting for the second "정말 삭제" click.
    confirm_delete: Option<PathBuf>,
    account_form: Option<AccountForm>,
    onboarding_error: Option<String>,
    /// Favorite skill IDs, shown as quick-access buttons above the composer.
    favorite_skills: HashSet<String>,
    /// Model input for the current session.
    model_input: Entity<TextInput>,
    /// Skill path input for installing new skills.
    skill_path_input: Entity<TextInput>,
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

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

fn model_display_label(model: Option<&str>) -> String {
    match model {
        None | Some("") => "기본".to_string(),
        Some(m) => MODELS
            .iter()
            .find_map(|(label, val)| (*val == Some(m)).then(|| (*label).to_string()))
            .unwrap_or_else(|| m.to_string()),
    }
}

/// Security UX invariant: credential login, handoff resume, and final blog publish
/// must always be approved one action at a time (never via ApproveForSession).
fn allows_session_approval(tool: &str) -> bool {
    !matches!(tool, "mcp__pao__browser_login" | "mcp__pao__browser_resume" | "mcp__pao__blog_publish")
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
    fn new(
        conn: Option<(Connection, UnboundedReceiver<ClientEvent>)>,
        connector: Option<Connector>,
        default_ws: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| TextInput::new(cx, "메시지를 입력하세요", ""));
        let workspace = cx.new(|cx| TextInput::new(cx, "작업 폴더 경로", &default_ws).single_line());
        let model_input = cx.new(|cx| TextInput::new(cx, "모델명 (예: sonnet, opus, haiku)", "").single_line());
        let skill_path_input =
            cx.new(|cx| TextInput::new(cx, "스킬 폴더 경로 (예: /path/to/my-skill)", "").single_line());
        cx.subscribe_in(&composer, window, |this, _, _: &Submitted, window, cx| this.send_message(window, cx)).detach();
        cx.subscribe_in(&workspace, window, |this, _, _: &Submitted, _, cx| this.create_session(cx)).detach();
        // Keep the caret in view while the input grows past its max height.
        cx.observe(&composer, |this, _, _| this.composer_scroll.scroll_to_bottom()).detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = Theme::for_appearance(window.appearance());
            cx.notify();
        })
        .detach();
        window.focus(&composer.read(cx).focus_handle(cx), cx);
        let mut this = Self {
            facade: AppFacade::new(None),
            connector,
            composer,
            workspace,
            scroll: ScrollHandle::new(),
            composer_scroll: ScrollHandle::new(),
            theme: Theme::for_appearance(window.appearance()),
            show_sessions: false,
            show_model_picker: false,
            expanded_approvals: HashSet::new(),
            view: View::Chat,
            admin_tab: AdminTab::Devices,
            model: None,
            images: HashMap::new(),
            image_requests: HashMap::new(),
            requested: HashSet::new(),
            artifact: None,
            confirm_delete: None,
            account_form: None,
            onboarding_error: None,
            favorite_skills: HashSet::new(),
            model_input,
            skill_path_input,
        };
        if let Some((conn, events)) = conn {
            this.attach(conn, events, cx);
        }
        this
    }

    fn attach(&mut self, conn: Connection, mut events: UnboundedReceiver<ClientEvent>, cx: &mut Context<Self>) {
        self.facade.attach_transport(conn);
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.recv().await {
                if this.update(cx, |app, cx| app.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn on_event(&mut self, ev: ClientEvent, cx: &mut Context<Self>) {
        match &ev {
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
                            let ratio = aspect_ratio(&bytes);
                            self.images.insert(path, (Arc::new(Image::from_bytes(format, bytes)), ratio));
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
            self.requested.remove(requested);
            if self.artifact.as_ref() == Some(requested) {
                self.artifact = None;
                self.facade.clear_admin_artifact();
            }
        }
        self.facade.on_event(&ev);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Puts text in the message box (deep links, snapshots).
    pub fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_text(text, window, cx));
    }

    /// Opens a view by name ("chat", "artifacts", "admin:<tab>") — deep links and snapshots.
    pub fn show(&mut self, name: &str, cx: &mut Context<Self>) {
        let tab = |t: &str| ADMIN_TABS.iter().find(|(_, l)| *l == t).map(|(tab, _)| *tab);
        match name.split_once(':') {
            Some(("admin", t)) => {
                let t = tab(t).unwrap_or(AdminTab::Devices);
                self.open_admin(t, cx)
            }
            _ if name == "artifacts" => {
                self.view = View::Artifacts;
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
            _ => {
                self.view = View::Chat;
                cx.notify();
            }
        }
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
        let workspace = PathBuf::from(self.workspace.read(cx).text().trim());
        self.facade.set_last_error(None);
        let model = self.model.map(String::from);
        let _ = self.facade.dispatch(AppIntent::CreateSession { agent: AgentKind::Claude, model, workspace });
        self.show_sessions = false;
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.facade.selected_session().is_none() {
            self.facade.set_last_error(Some("먼저 세션을 만드세요".into()));
            return cx.notify();
        }
        let text = self.composer.update(cx, |c, cx| c.take(window, cx));
        if text.trim().is_empty() {
            return;
        }
        self.facade.set_last_error(None);
        let _ = self.facade.dispatch(AppIntent::SendMessage { text });
        cx.notify();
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
        self.show_sessions = false;
        self.facade.set_admin_error(None);
        let resource = match tab {
            AdminTab::Devices => Some(AdminResource::Devices),
            AdminTab::Accounts => Some(AdminResource::Accounts),
            AdminTab::Skills => Some(AdminResource::Skills),
            AdminTab::Stats => Some(AdminResource::Stats),
            AdminTab::Workflows | AdminTab::Audit => None,
        };
        if let Some(res) = resource {
            let _ = self.facade.dispatch(AppIntent::RefreshAdmin(res));
        }
        cx.notify();
    }

    fn connect_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(mut text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            self.onboarding_error = Some("클립보드가 비어 있습니다".into());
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
                self.attach(conn, events, cx);
            }
            Err(e) => self.onboarding_error = Some(format!("초대를 읽을 수 없습니다: {e}")),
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

    // ------------------------------------------------------------ small widgets

    fn copy_button(&self, id: impl Into<SharedString>, text: String, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .id(id.into())
            .text_xs()
            .text_color(t.muted)
            .cursor_pointer()
            .hover(move |s| s.text_color(t.accent))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            }))
            .child("복사")
    }

    fn button(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        label: &str,
        color: Hsla,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id.into())
            .flex_none()
            .px_3()
            .when(compact, |d| d.py_2())
            .when(!compact, |d| d.py_1())
            .rounded_md()
            .bg(color)
            .text_color(gpui::white())
            .text_sm()
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .child(label.to_string())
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
            .when(compact, |d| d.px_3().py_2())
            .when(!compact, |d| d.px_2().py_1())
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .border_1()
            .border_color(if active { t.accent } else { t.border })
            .when(active, |d| d.bg(t.user_bubble))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    fn offline_banner(&self) -> impl IntoElement {
        let t = self.theme;
        div()
            .w_full()
            .min_w_0()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(t.warn)
            .bg(t.panel)
            .flex()
            .items_center()
            .gap_2()
            .child(div().size_2().flex_none().rounded_full().bg(t.warn))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .text_color(t.warn)
                    .child("호스트와 재연결 중… (보낸 메시지는 중복 없이 자동 전달됩니다)"),
            )
    }

    fn read_only_owner_hint(&self) -> impl IntoElement {
        let t = self.theme;
        div()
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .text_sm()
            .text_color(t.muted)
            .child("기기·계정·스킬 추가 및 변경은 Mac 호스트에서만 가능합니다")
    }

    fn field(&self, input: &Entity<TextInput>) -> impl IntoElement {
        let t = self.theme;
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(t.border)
            .bg(t.bg)
            .text_sm()
            .overflow_hidden()
            .child(input.clone())
    }

    // ------------------------------------------------------------ sidebar

    fn sidebar(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let overview = self.facade.overview();
        let status_color = if overview.connected { t.ok } else { t.warn };
        let status = if overview.status.is_empty() { "연결 중…".to_string() } else { overview.status.clone() };
        let first_pending = overview.pending_approvals.first().map(|c| c.session_id);
        let pending_count = overview.pending_approvals.len();
        div()
            .when(compact, |d| d.w_full())
            .when(!compact, |d| d.w(px(270.)).flex_none())
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .bg(t.panel)
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(t.muted)
                    .child(div().size_2().flex_none().rounded_full().bg(status_color))
                    .child(div().flex_1().min_w_0().truncate().child(status))
                    .when(compact, |d| {
                        d.child(self.button(compact, "close-list", "닫기", t.muted, cx, |this, _, cx| {
                            this.show_sessions = false;
                            cx.notify();
                        }))
                    }),
            )
            .when_some(first_pending, |d, s| {
                d.child(self.button(
                    compact,
                    "inbox",
                    &format!("승인 대기 {pending_count}건 →"),
                    t.warn,
                    cx,
                    move |this, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::SelectSession(s));
                        this.view = View::Chat;
                        this.show_sessions = false;
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    },
                ))
            })
            .child(div().text_xs().text_color(t.muted).child("새 세션 (Claude Code)"))
            .child(self.field(&self.workspace))
            .child(div().flex().flex_wrap().gap_1().min_w_0().children({
                let mut chips = vec![];
                for (i, (label, m)) in MODELS.iter().enumerate() {
                    let m = *m;
                    chips.push(self.chip(
                        compact,
                        format!("model{i}"),
                        label,
                        self.model == m,
                        cx,
                        move |this, _, cx| {
                            this.model = m;
                            cx.notify();
                        },
                    ));
                }
                chips
            }))
            .child(
                self.button(compact, "new", "+ 새 세션 만들기", t.accent, cx, |this, _, cx| {
                    this.create_session(cx)
                }),
            )
            .child(div().text_xs().text_color(t.muted).mt_2().child("세션"))
            .child(div().id("sessions").flex_1().min_w_0().overflow_y_scroll().flex().flex_col().gap_1().children(
                overview.sessions.iter().rev().map(|s| {
                    let id = s.id;
                    let active = self.facade.selected_session() == Some(id) && self.view != View::Admin;
                    let badge = if s.pending_approvals > 0 {
                        " · 승인 대기"
                    } else if s.busy {
                        " · 실행 중"
                    } else {
                        ""
                    };
                    div()
                        .id(SharedString::from(id.to_string()))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .truncate()
                        .cursor_pointer()
                        .when(active, |d| d.bg(t.user_bubble))
                        .hover(|d| d.bg(t.user_bubble))
                        .child(format!("{}{badge}", file_name(&s.workspace)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.facade.dispatch(AppIntent::SelectSession(id));
                            this.view = View::Chat;
                            this.show_sessions = false;
                            this.scroll.scroll_to_bottom();
                            cx.notify();
                        }))
                }),
            ))
            .child(self.button(
                compact,
                "admin",
                "관리 (기기·계정·스킬·통계)",
                t.muted,
                cx,
                |this, _, cx| {
                    let tab = this.admin_tab;
                    this.open_admin(tab, cx)
                },
            ))
            .child(self.button(compact, "stop", "긴급 중지 (모든 작업 취소)", t.danger, cx, |this, _, _| {
                let _ = this.facade.dispatch(AppIntent::EmergencyStop);
            }))
    }

    // ------------------------------------------------------------ chat

    fn item(&self, compact: bool, connected: bool, i: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let md = markdown::Colors { code_bg: t.code_bg, muted: t.muted, mono: MONO };
        match item {
            Item::User(text) => {
                let text_copy = text.clone();
                div()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(relative(0.85))
                                    .px_3()
                                    .py_2()
                                    .rounded_lg()
                                    .bg(t.user_bubble)
                                    .child(text.clone()),
                            )
                            .child(self.copy_button(format!("copy-user-{i}"), text_copy, cx)),
                    )
                    .into_any_element()
            }
            Item::Assistant(text) => {
                let text_copy = text.clone();
                div()
                    .w_full()
                    .min_w_0()
                    .max_w(px(760.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(markdown::render(text, &md))
                    .child(self.copy_button(format!("copy-assistant-{i}"), text_copy, cx))
                    .into_any_element()
            }
            Item::Notice(text) => div().text_sm().text_color(t.warn).child(text.clone()).into_any_element(),
            Item::Tool { name, input, result, .. } => {
                let (mark, color) = match result {
                    None => ("…", t.muted),
                    Some((true, _)) => ("✓", t.ok),
                    Some((false, _)) => ("✗", t.danger),
                };
                let output: String = result.as_ref().map(|(_, o)| o.chars().take(400).collect()).unwrap_or_default();
                let image_path = item_image(item);
                let image = image_path.as_ref().and_then(|p| self.images.get(p).cloned().map(|im| (p.clone(), im)));
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(t.panel)
                    .text_sm()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .font_family(MONO)
                            .child(div().flex_none().text_color(color).child(mark))
                            .child(div().flex_1().min_w_0().child(format!("{name}  {input}"))),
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
                    .when(!output.is_empty() && image_path.is_none(), |d| {
                        d.child(div().text_xs().text_color(t.muted).font_family(MONO).child(output))
                    })
                    .into_any_element()
            }
            Item::Approval { req, resolution } => {
                let risk_color = match req.risk {
                    Risk::Low => t.ok,
                    Risk::Medium => t.warn,
                    Risk::High => t.danger,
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
                let session_allowed = allows_session_approval(&req.tool);

                let card = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(risk_color)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::BOLD).child(title))
                            .child(div().text_xs().text_color(risk_color).child(risk_label))
                            .when_some(ttl_hint, |d, hint| d.child(div().text_xs().text_color(t.muted).child(hint))),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(t.panel)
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
                                .rounded_md()
                                .bg(t.code_bg)
                                .text_xs()
                                .font_family(MONO)
                                .text_color(t.muted)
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
                                .text_color(if matches!(r, Resolution::Expired) { t.warn } else { t.muted })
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
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(t.warn)
                                .text_sm()
                                .text_color(t.warn)
                                .child("오프라인 상태에서는 승인할 수 없습니다 (재연결 대기 중)"),
                        )
                        .into_any_element(),
                    None => {
                        let (r1, r2, r3) = (req.clone(), req.clone(), req.clone());
                        card.when(!session_allowed, |d| {
                            d.child(
                                div().text_xs().text_color(t.muted).child("보안상 이 작업은 1회 승인만 허용됩니다."),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .min_w_0()
                                .child(self.button(compact, format!("ok{i}"), "승인", t.ok, cx, move |this, _, _| {
                                    this.respond(&r1, ApprovalResponse::ApproveOnce)
                                }))
                                .when(session_allowed, |d| {
                                    d.child(self.button(
                                        compact,
                                        format!("ses{i}"),
                                        "이 세션 동안 승인",
                                        t.accent,
                                        cx,
                                        move |this, _, _| this.respond(&r2, ApprovalResponse::ApproveForSession),
                                    ))
                                })
                                .child(self.button(
                                    compact,
                                    format!("no{i}"),
                                    "거절",
                                    t.danger,
                                    cx,
                                    move |this, _, _| this.respond(&r3, ApprovalResponse::Reject { reason: None }),
                                )),
                        )
                        .into_any_element()
                    }
                }
            }
        }
    }

    fn header(&self, compact: bool, session: Option<&ActiveSessionVm>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let title = match (self.view, session) {
            (View::Admin, _) => "관리".to_string(),
            (_, Some(s)) if compact => file_name(&s.summary.workspace),
            (_, Some(s)) => format!(
                "{} · Claude{} · ${:.3}",
                s.summary.workspace.display(),
                s.summary.model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default(),
                s.summary.cost_usd
            ),
            (_, None) if compact => "세션을 선택하거나 만드세요".into(),
            (_, None) => "세션이 없습니다. 왼쪽에서 작업 폴더를 정하고 새 세션을 만드세요.".into(),
        };
        let running = session.and_then(|s| s.summary.busy.then(|| s.task.as_ref().map(|(id, _)| *id)).flatten());
        let overview = self.facade.overview();
        let pending = overview.pending_approvals.len();
        let session_id = session.map(|s| s.summary.id);
        let artifacts = session.map(|s| s.summary.artifact_count).unwrap_or(0);
        let admin = self.view == View::Admin;
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(t.border)
            .text_sm()
            .text_color(t.muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .when(compact, |d| {
                        d.child(div().size_2().flex_none().rounded_full().bg(if overview.connected {
                            t.ok
                        } else {
                            t.warn
                        }))
                        .child(self.button(
                            compact,
                            "menu",
                            "☰",
                            t.accent,
                            cx,
                            |this, _, cx| {
                                this.show_sessions = true;
                                cx.notify();
                            },
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .child(title),
                    )
                    .when(compact && pending > 0, |d| {
                        d.child(self.button(
                            compact,
                            "inbox-c",
                            &format!("승인 {pending}"),
                            t.warn,
                            cx,
                            |this, _, cx| {
                                if let Some(s) = this.facade.overview().pending_approvals.first().map(|c| c.session_id)
                                {
                                    let _ = this.facade.dispatch(AppIntent::SelectSession(s));
                                    this.view = View::Chat;
                                    this.scroll.scroll_to_bottom();
                                }
                                cx.notify();
                            },
                        ))
                    })
                    .when_some(running.filter(|_| !admin), |d, _| {
                        d.child(self.button(compact, "cancel", "작업 취소", t.danger, cx, move |this, _, _| {
                            let _ = this.facade.dispatch(AppIntent::CancelActiveTask);
                        }))
                    }),
            )
            .when_some(session_id.filter(|_| !admin), |d, sid| {
                let session_model = session.and_then(|s| s.summary.model.as_deref());
                let model_pill = format!(
                    "모델: {} {}",
                    model_display_label(session_model),
                    if self.show_model_picker { "▴" } else { "▾" }
                );
                let show_picker = !compact || self.show_model_picker;
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .items_center()
                        .min_w_0()
                        .child(self.chip(compact, "tab-chat", "대화", self.view == View::Chat, cx, |this, _, cx| {
                            this.view = View::Chat;
                            cx.notify();
                        }))
                        .child(self.chip(
                            compact,
                            "tab-art",
                            &format!("결과물 {artifacts}"),
                            self.view == View::Artifacts,
                            cx,
                            |this, _, cx| {
                                this.view = View::Artifacts;
                                cx.notify();
                            },
                        ))
                        .when(compact, |d| {
                            d.child(self.chip(
                                compact,
                                "toggle-model-picker",
                                &model_pill,
                                self.show_model_picker,
                                cx,
                                |this, _, cx| {
                                    this.show_model_picker = !this.show_model_picker;
                                    cx.notify();
                                },
                            ))
                        })
                        .child(div().flex_1().min_w_0())
                        .child(self.button(
                            compact,
                            "close-session",
                            "세션 종료",
                            t.muted,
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
                    d.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .mt_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.muted).child("모델: "))
                                    .children(MODELS.iter().enumerate().map(|(i, (label, m))| {
                                        let m = *m;
                                        let active = session_model == m;
                                        self.chip(
                                            compact,
                                            format!("session-model{i}"),
                                            label,
                                            active,
                                            cx,
                                            move |this, window, cx| {
                                                // Set the input field value when chip is clicked
                                                let val = m.unwrap_or("");
                                                this.model_input.update(cx, |input, cx| {
                                                    input.set_text(val, window, cx);
                                                });
                                            },
                                        )
                                    })),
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
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(t.border)
                                            .bg(t.panel)
                                            .child(self.model_input.clone()),
                                    )
                                    .child(self.button(
                                        compact,
                                        "save-model",
                                        "저장",
                                        t.accent,
                                        cx,
                                        move |this, _, cx| {
                                            let text = this.model_input.read(cx).text();
                                            let model = if text.trim().is_empty() {
                                                None
                                            } else {
                                                Some(text.trim().to_string())
                                            };
                                            let _ = this.facade.dispatch(AppIntent::SetModel { model });
                                            if compact {
                                                this.show_model_picker = false;
                                                cx.notify();
                                            }
                                        },
                                    )),
                            ),
                    )
                })
            })
            .when(admin, |d| {
                let mut chips = vec![];
                for (tab, label) in ADMIN_TABS {
                    let tab = *tab;
                    chips.push(self.chip(
                        compact,
                        format!("admin-{label}"),
                        label,
                        self.admin_tab == tab,
                        cx,
                        move |this, _, cx| this.open_admin(tab, cx),
                    ));
                }
                d.child(div().flex().flex_wrap().gap_1().min_w_0().children(chips))
            })
    }

    fn chat(
        &self,
        compact: bool,
        connected: bool,
        session: Option<&ActiveSessionVm>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let items: Vec<AnyElement> = session
            .map(|s| s.items.iter().enumerate().map(|(i, it)| self.item(compact, connected, i, it, cx)).collect())
            .unwrap_or_default();
        let running = session.is_some_and(|s| s.summary.busy);
        div()
            .id("messages")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_4()
            .py_4()
            .flex()
            .flex_col()
            .gap_3()
            .children(items)
            .when_some(session.filter(|s| !s.streaming.is_empty()), |d, s| {
                d.child(div().w_full().min_w_0().max_w(px(760.)).child(s.streaming.clone()))
            })
            .when(running && session.is_some_and(|s| s.streaming.is_empty()), |d| {
                d.child(div().text_sm().text_color(t.muted).child("Claude가 작업 중…"))
            })
    }

    fn composer(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let line = window.line_height();
        let focused = self.composer.read(cx).is_focused(window);

        // Edit buttons for input field (iOS doesn't have native edit menu in GPUI)
        let edit_bar = (compact && focused).then(|| {
            let mut chips = vec![];
            chips.push(self.chip(compact, "sel-all", "전체", false, cx, |this, window, cx| {
                this.composer.update(cx, |c, cx| c.select_all_text(window, cx));
            }));
            chips.push(self.chip(compact, "copy", "복사", false, cx, |this, window, cx| {
                this.composer.update(cx, |c, cx| c.copy_text(window, cx));
            }));
            chips.push(self.chip(compact, "cut", "잘라내기", false, cx, |this, window, cx| {
                this.composer.update(cx, |c, cx| c.cut_text(window, cx));
            }));
            chips.push(self.chip(compact, "paste", "붙여넣기", false, cx, |this, window, cx| {
                this.composer.update(cx, |c, cx| c.paste_text(window, cx));
            }));
            div().flex().flex_wrap().gap_1().min_w_0().children(chips)
        });

        // Show favorite skills as quick-access buttons.
        let favorites_bar = compact
            .then(|| {
                let skills: Vec<_> = self
                    .facade
                    .admin_panel()
                    .skills
                    .iter()
                    .flatten()
                    .filter(|s| self.favorite_skills.contains(&s.id))
                    .collect();
                if skills.is_empty() {
                    None
                } else {
                    let mut chips = vec![];
                    for s in skills {
                        let sid = s.id.clone();
                        chips.push(self.chip(
                            compact,
                            format!("skill-{}", s.id),
                            &s.id,
                            false,
                            cx,
                            move |this, window, cx| {
                                // Insert the skill command into the composer.
                                let cmd = format!("/{sid} ");
                                this.composer.update(cx, |c, cx| {
                                    c.set_text(&cmd, window, cx);
                                });
                                window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                            },
                        ));
                    }
                    Some(div().flex().flex_wrap().gap_1().min_w_0().children(chips))
                }
            })
            .flatten();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(t.border)
            .children(edit_bar)
            .children(favorites_bar)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("composer")
                            .flex_1()
                            .min_w_0()
                            .max_h(line * 6. + px(16.))
                            .overflow_y_scroll()
                            .track_scroll(&self.composer_scroll)
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(t.border)
                            .bg(t.panel)
                            .child(self.composer.clone()),
                    )
                    .child(self.button(compact, "send", "전송", t.accent, cx, |this, window, cx| {
                        this.send_message(window, cx)
                    })),
            )
    }

    // ------------------------------------------------------------ artifacts

    fn artifacts(&self, compact: bool, session: &ActiveSessionVm, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let sid = session.summary.id;
        let shown = self.artifact.clone();
        let content = self.facade.admin_panel().artifact.as_ref();
        let viewer: AnyElement = match &shown {
            None => div().text_color(t.muted).child("목록에서 결과물을 고르세요.").into_any_element(),
            Some(p) => match self.images.get(p) {
                Some(im) => sized_img(im.clone(), px(1600.)).into_any_element(),
                None => match content {
                    Some(c) if c.text.is_some() => div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when(c.truncated, |d| {
                            d.child(div().text_xs().text_color(t.warn).child("앞부분만 표시합니다 (256KB)"))
                        })
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(t.code_bg)
                                .text_sm()
                                .font_family(MONO)
                                .child(c.text.clone().unwrap_or_default()),
                        )
                        .into_any_element(),
                    Some(c) if c.truncated => {
                        div().text_color(t.warn).child("이미지가 너무 커서 미리 볼 수 없습니다").into_any_element()
                    }
                    _ => match self.facade.admin_panel().error {
                        Some(e) => div().text_color(t.danger).child(e.clone()).into_any_element(),
                        None => div().text_color(t.muted).child("불러오는 중…").into_any_element(),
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
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .when(active, |d| d.bg(t.user_bubble))
                .child(
                    div()
                        .id(SharedString::from(format!("art{i}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .gap_2()
                        .cursor_pointer()
                        .child(div().flex_none().child(file_name(p)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(t.muted)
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
                row.child(self.button(
                    compact,
                    format!("art-del-ok{i}"),
                    "정말 삭제",
                    t.danger,
                    cx,
                    move |this, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::DeleteArtifact { session_id: sid, path: del.clone() });
                        this.confirm_delete = None;
                        cx.notify();
                    },
                ))
                .child(self.button(
                    compact,
                    format!("art-del-no{i}"),
                    "취소",
                    t.muted,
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
                        d.child(
                            div().text_sm().text_color(t.muted).child(
                                "아직 결과물이 없습니다. Claude가 만든 파일과 브라우저 스크린샷이 여기에 모입니다.",
                            ),
                        )
                    })
                    .children(list),
            )
            .child(div().id("viewer").flex_1().min_w_0().min_h_0().overflow_y_scroll().child(viewer))
    }

    // ------------------------------------------------------------ admin

    fn admin(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let body: AnyElement = match self.admin_tab {
            AdminTab::Devices => self.devices_view(compact, cx),
            AdminTab::Workflows => self.workflows_view(compact, cx),
            AdminTab::Accounts => self.accounts_view(compact, cx),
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
                            .rounded_lg()
                            .border_1()
                            .border_color(t.border)
                            .bg(t.panel)
                            .min_w_0()
                            .child(div().font_weight(FontWeight::BOLD).child("스킬 추가"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.muted)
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
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(t.border)
                                            .bg(t.bg)
                                            .child(self.skill_path_input.clone()),
                                    )
                                    .child(self.button(
                                        compact,
                                        "install-skill",
                                        "설치",
                                        t.accent,
                                        cx,
                                        |this, _, cx| {
                                            let path = this.skill_path_input.read(cx).text();
                                            if !path.trim().is_empty() {
                                                let _ = this
                                                    .facade
                                                    .dispatch(AppIntent::InstallSkill(PathBuf::from(path.trim())));
                                            }
                                        },
                                    )),
                            ),
                    )
                })
                // Skill list
                .child(div().font_weight(FontWeight::BOLD).mt_2().child("설치된 스킬"))
                .children(a.skills.iter().flatten().map(|s| {
                    let sid = s.id.clone();
                    let is_fav = self.favorite_skills.contains(&s.id);
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .py_1()
                        .border_b_1()
                        .border_color(t.border)
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::BOLD).child(s.id.clone()))
                                .child(div().text_sm().text_color(t.muted).child(format!(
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
                        .child(div().text_sm().child(s.description.clone()))
                        .child(div().text_xs().text_color(t.muted).font_family(MONO).child(
                            if s.allowed_tools.is_empty() {
                                "도구 없음".into()
                            } else {
                                s.allowed_tools.join(", ")
                            },
                        ))
                }))
                .into_any_element(),
            AdminTab::Stats => self.stats_view(),
            AdminTab::Audit => div()
                .flex()
                .flex_col()
                .text_sm()
                .font_family(MONO)
                .min_w_0()
                .children(self.facade.admin_panel().audit.iter().rev().take(300).map(|e| {
                    let secs = (e.at / 1000) % 86_400;
                    div()
                        .flex()
                        .gap_3()
                        .min_w_0()
                        .child(div().flex_none().text_color(t.muted).child(format!(
                            "#{:<5} {:02}:{:02}:{:02}Z",
                            e.seq,
                            secs / 3600,
                            secs / 60 % 60,
                            secs % 60
                        )))
                        .child(div().flex_1().min_w_0().truncate().child(event_label(&e.body)))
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
            .when_some(a.error.clone(), |d, e| d.child(div().text_sm().text_color(t.danger).child(e)))
            .child(body)
            .into_any_element()
    }

    fn devices_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
            .when(!IS_REMOTE_IOS, |d| {
                d.child(self.button(
                    compact,
                    "invite",
                    "+ 기기 추가 (페어링 초대 만들기)",
                    t.accent,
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
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(t.border)
                            .min_w_0()
                            .child(qr(&json))
                            .child(div().text_sm().child(
                                "iPhone 앱 첫 화면에서 '붙여넣기로 연결'을 누르세요. 5분 안에, 한 번만 쓸 수 있습니다.",
                            ))
                            .child(self.button(
                                compact,
                                "copy-invite",
                                "초대 복사",
                                t.accent,
                                cx,
                                move |_, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                                },
                            )),
                    )
                })
            })
            .child(div().font_weight(FontWeight::BOLD).child("페어링된 기기"))
            .children(a.devices.iter().flatten().map(|d| {
                let id = d.id.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .min_w_0()
                    .child(div().flex_1().min_w_0().child(format!("{} ({})", d.name, d.id)))
                    .when(!IS_REMOTE_IOS, |row| {
                        row.child(self.button(
                            compact,
                            format!("revoke-{}", d.id),
                            "폐기",
                            t.danger,
                            cx,
                            move |this, _, _| {
                                let _ = this.facade.dispatch(AppIntent::RevokeDevice(id.clone()));
                            },
                        ))
                    })
            }))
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
                d.child(
                    div().text_color(t.muted).child(
                        "실행한 워크플로가 없습니다. Claude가 workflow_run으로 제안하고 승인하면 여기에 보입니다.",
                    ),
                )
            })
            .children(self.facade.admin_panel().workflows.iter().rev().map(|w| {
                let wid = w.id;
                let (status, color) = match &w.finished {
                    None => ("진행 중".to_string(), t.accent),
                    Some((true, _)) => ("완료".to_string(), t.ok),
                    Some((false, r)) => (format!("중단: {}", r.clone().unwrap_or_default()), t.danger),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(t.border)
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::BOLD).child(w.name.clone()))
                            .child(div().text_sm().text_color(color).child(status))
                            .child(div().flex_1().min_w_0())
                            .when(w.finished.is_none(), |d| {
                                d.child(self.button(
                                    compact,
                                    format!("wfc{wid}"),
                                    "취소",
                                    t.danger,
                                    cx,
                                    move |this, _, _| {
                                        let _ = this.facade.dispatch(AppIntent::CancelWorkflow(wid));
                                    },
                                ))
                            }),
                    )
                    .children(w.steps.iter().map(|(id, st)| {
                        let (label, color) = match st {
                            StepState::Pending => ("대기".to_string(), t.muted),
                            StepState::Running { .. } => ("실행 중".to_string(), t.accent),
                            StepState::Done => ("완료".to_string(), t.ok),
                            StepState::Failed { reason } => (format!("실패: {reason}"), t.danger),
                            StepState::Skipped { reason } => (format!("건너뜀: {reason}"), t.warn),
                        };
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .text_sm()
                            .min_w_0()
                            .child(div().w(px(120.)).flex_none().font_family(MONO).child(id.clone()))
                            .child(div().flex_1().min_w_0().text_color(color).child(label))
                    }))
            }))
            .into_any_element()
    }

    fn stats_view(&self) -> AnyElement {
        let t = self.theme;
        let Some(s) = self.facade.admin_panel().stats else {
            return div().text_color(t.muted).child("불러오는 중…").into_any_element();
        };
        let row = |left: &str, right: String| {
            div()
                .flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(t.border)
                .child(div().flex_none().w(px(120.)).text_color(t.muted).child(left.to_string()))
                .child(div().flex_1().min_w_0().child(right))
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
                s.mean_latency_ms.map(|m| format!("{:.1}초", m as f64 / 1000.0)).unwrap_or("-".into()),
            ))
            .into_any_element()
    }

    fn accounts_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(div().text_sm().text_color(t.muted).child(
                "비밀번호는 암호화된 금고(vault.enc, 열쇠는 Keychain)에 저장됩니다. Claude는 비밀번호를 볼 수 없고, \
                 허용된 사이트 주소에서만 Host가 직접 입력합니다. 추가·수정은 Mac에서만 됩니다.",
            ))
            .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
            .when(!IS_REMOTE_IOS && self.account_form.is_none(), |d| {
                d.child(self.button(compact, "acc-new", "+ 계정 추가", t.accent, cx, |this, _, cx| {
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
                            .p_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(t.border)
                            .min_w_0()
                            .children(form.fields.iter().map(|(label, input)| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.muted).child(*label))
                                    .child(self.field(input))
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .min_w_0()
                                    .child(self.button(compact, "acc-save", "저장", t.ok, cx, |this, window, cx| {
                                        this.save_account(window, cx)
                                    }))
                                    .child(self.button(compact, "acc-cancel", "취소", t.muted, cx, |this, _, cx| {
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
                    .py_1()
                    .border_b_1()
                    .border_color(t.border)
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().child(format!("{} · {}", acc.service, acc.alias)))
                            .child(div().text_xs().text_color(t.muted).truncate().child(format!(
                                "{} · {} · {}",
                                acc.id,
                                acc.allowed_origins.join(", "),
                                acc.purpose
                            ))),
                    )
                    .when(!IS_REMOTE_IOS, |row| {
                        row.child(self.button(
                            compact,
                            format!("acc-edit-{}", acc.id),
                            "수정",
                            t.accent,
                            cx,
                            move |this, _, cx| {
                                this.account_form = Some(AccountForm::new(Some(&edit), cx));
                                cx.notify();
                            },
                        ))
                        .child(self.button(
                            compact,
                            format!("acc-del-{}", acc.id),
                            "삭제",
                            t.danger,
                            cx,
                            move |this, _, _| {
                                let _ = this.facade.dispatch(AppIntent::DeleteAccount(del.clone()));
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
            .gap_4()
            .p_6()
            .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child("Agent OS 연결"))
            .child(div().child("1. Mac의 Agent OS에서 관리 → 기기 → '기기 추가'를 누릅니다."))
            .child(div().child("2. '초대 복사'를 누르면 같은 Apple 계정의 iPhone 클립보드로 넘어옵니다."))
            .child(div().child("3. 아래 버튼을 누르세요. 연결은 종단간 암호화됩니다."))
            .child(self.button(compact, "paste-invite", "붙여넣기로 연결", t.accent, cx, |this, _, cx| {
                this.connect_from_clipboard(cx)
            }))
            .when_some(self.onboarding_error.clone(), |d, e| d.child(div().text_color(t.danger).child(e)))
    }
}

/// Full width up to `max`, height from the aspect ratio when known (no letterboxing).
/// The ratio sits on a wrapper: GPUI's `img` falls back to the bitmap's pixel height
/// whenever its width is relative, so the image just fills the wrapper.
fn sized_img((im, ratio): (Arc<Image>, Option<f32>), max: gpui::Pixels) -> impl IntoElement {
    let frame = div().w_full().max_w(max).rounded_md().overflow_hidden();
    let frame = match ratio {
        Some(r) => frame.aspect_ratio(r),
        None => frame.h(px(300.)),
    };
    frame.child(img(im).size_full().object_fit(gpui::ObjectFit::Contain))
}

fn qr(text: &str) -> AnyElement {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else {
        return div().child("QR을 만들 수 없습니다").into_any_element();
    };
    let w = code.width();
    let colors = code.to_colors();
    let cell = px(4.);
    div()
        .p_2()
        .bg(gpui::white())
        .flex_none()
        .w(cell * (w as f32) + px(16.))
        .flex()
        .flex_col()
        .children(colors.chunks(w).map(|row| {
            div()
                .flex()
                .children(row.iter().map(|c| div().size(cell).when(*c == qrcode::Color::Dark, |d| d.bg(gpui::black()))))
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
        EventBody::WorkflowStarted { spec } => format!("워크플로 시작 {}", spec.name),
        EventBody::WorkflowStepChanged { step_id, state } => format!("워크플로 단계 {step_id} → {state:?}"),
        EventBody::WorkflowFinished { ok, .. } => format!("워크플로 종료 ok={ok}"),
        EventBody::ModelChanged { model } => {
            format!("모델 변경 → {}", model.as_deref().unwrap_or("기본"))
        }
    }
}

impl Render for ChatApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let compact = window.viewport_size().width < px(720.);
        // Notch/status bar, home indicator, and the on-screen keyboard (iOS).
        let insets = window.insets();
        let bottom =
            if insets.ime.bottom > insets.safe_area.bottom { insets.ime.bottom } else { insets.safe_area.bottom };
        let root = div()
            .size_full()
            .flex()
            .bg(t.bg)
            .text_color(t.text)
            .text_size(px(if compact { 16. } else { 14. }))
            .pt(insets.safe_area.top)
            .pb(bottom)
            .pl(insets.safe_area.left)
            .pr(insets.safe_area.right);
        if !self.facade.has_transport() {
            return root.child(self.onboarding(compact, cx));
        }
        let snap = self.facade.snapshot();
        // Fetch the images the visible chat refers to (once each).
        if let Some(s) = &snap.active_session {
            for path in s.items.iter().filter_map(item_image) {
                if !self.images.contains_key(&path) {
                    self.request_image(s.summary.id, &path);
                }
            }
        }
        let connected = snap.connected;
        let session = snap.active_session;
        let body: AnyElement = match (self.view, &session) {
            (View::Admin, _) => self.admin(compact, cx),
            (View::Artifacts, Some(s)) => self.artifacts(compact, s, cx).into_any_element(),
            _ => self.chat(compact, connected, session.as_ref(), cx).into_any_element(),
        };
        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(!connected, |d| d.child(self.offline_banner()))
            .child(self.header(compact, session.as_ref(), cx))
            .child(body)
            .when_some(snap.last_error, |d, e| d.child(div().px_4().py_1().text_sm().text_color(t.danger).child(e)))
            .when(self.view == View::Chat, |d| d.child(self.composer(compact, window, cx)));
        if !compact {
            root.child(self.sidebar(false, cx)).child(main)
        } else if self.show_sessions {
            root.child(self.sidebar(true, cx))
        } else {
            root.child(main)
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
        }
    }

    #[test]
    fn security_ux_forbids_session_approval_for_login_and_blog_publish() {
        assert!(!allows_session_approval("mcp__pao__browser_login"));
        assert!(!allows_session_approval("mcp__pao__blog_publish"));
        assert!(allows_session_approval("Bash"));
        assert!(allows_session_approval("Write"));
        assert!(allows_session_approval("mcp__pao__blog_draft_save"));
        assert!(allows_session_approval("mcp__pao__workflow_run"));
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
        assert_eq!(friendly_approval_title(&req_with_tool("CustomTool")).0, "CustomTool");
    }

    #[test]
    fn model_label_and_ttl_and_unicode_truncation() {
        assert_eq!(model_display_label(None), "기본");
        assert_eq!(model_display_label(Some("")), "기본");
        assert_eq!(model_display_label(Some("sonnet")), "Sonnet");
        assert_eq!(model_display_label(Some("opus")), "Opus");
        assert_eq!(model_display_label(Some("haiku")), "Haiku");
        assert_eq!(model_display_label(Some("claude-custom")), "claude-custom");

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
}
