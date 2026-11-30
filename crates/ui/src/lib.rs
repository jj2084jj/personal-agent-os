//! Chat UI shared by the desktop and iOS apps (GPUI). All state lives on the host;
//! this renders `pao_client::State` and sends commands/queries.

pub mod input;
pub mod markdown;

use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, Hsla, Image, ImageFormat, ScrollHandle, SharedString,
    Window, WindowAppearance, WindowHandle, WindowOptions, div, img, prelude::*, px, relative, rgb,
};
use input::{Submitted, TextInput};
use pao_client::{ClientEvent, Connection, Item, Session, State};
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

const MODELS: &[(&str, Option<&str>)] =
    &[("기본", None), ("Opus", Some("opus")), ("Sonnet", Some("sonnet")), ("Haiku", Some("haiku"))];

/// One of the text input's public edit operations (the phone's edit bar).
type EditOp = fn(&mut TextInput, &mut Window, &mut Context<TextInput>);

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
    conn: Option<Connection>,
    connector: Option<Connector>,
    state: State,
    selected: Option<SessionId>,
    pending_create: Option<CommandId>,
    composer: Entity<TextInput>,
    workspace: Entity<TextInput>,
    scroll: ScrollHandle,
    composer_scroll: ScrollHandle,
    theme: Theme,
    /// Phone layout: the session list replaces the main area until a session is picked.
    show_sessions: bool,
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

/// `naver.com/login` → `https://naver.com` (the host re-validates).
fn origin_input(s: &str) -> String {
    let s = s.trim();
    let (scheme, rest) = s.split_once("://").unwrap_or(("https", s));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    format!("{}://{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase())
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
            conn: None,
            connector,
            state: State::default(),
            selected: None,
            pending_create: None,
            composer,
            workspace,
            scroll: ScrollHandle::new(),
            composer_scroll: ScrollHandle::new(),
            theme: Theme::for_appearance(window.appearance()),
            show_sessions: false,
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
        };
        if let Some((conn, events)) = conn {
            this.attach(conn, events, cx);
        }
        this
    }

    fn attach(&mut self, conn: Connection, mut events: UnboundedReceiver<ClientEvent>, cx: &mut Context<Self>) {
        self.conn = Some(conn);
        cx.spawn(async move |this, cx| {
            while let Some(ev) = events.recv().await {
                if this.update(cx, |app, cx| app.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn send(&self, cmd: Command) -> Option<CommandId> {
        self.conn.as_ref().map(|c| c.send(cmd))
    }

    fn query(&self, q: Query) -> Option<uuid::Uuid> {
        self.conn.as_ref().map(|c| c.query(q))
    }

    pub fn on_event(&mut self, ev: ClientEvent, cx: &mut Context<Self>) {
        match &ev {
            ClientEvent::Host(HostMsg::CommandResult { cmd_id, outcome: Outcome::Ok { session_id: Some(s), .. } })
                if self.pending_create == Some(*cmd_id) =>
            {
                self.selected = Some(*s);
                self.pending_create = None;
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
                    self.query(Query::Accounts);
                    self.query(Query::Devices);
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
                self.state.admin.artifact = None;
            }
        }
        self.state.apply(&ev);
        if self.selected.is_none_or(|id| self.state.session(id).is_none()) {
            self.selected = self.state.sessions.last().map(|s| s.id);
        }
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
                if let Some(s) = self.current().cloned()
                    && let Some(p) = s.artifacts.last().cloned()
                {
                    self.artifact = Some(p.clone());
                    if image_format(&p).is_some() {
                        self.request_image(s.id, &p);
                    } else {
                        self.query(Query::ReadArtifact { session_id: s.id, path: p });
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

    fn current(&self) -> Option<&Session> {
        self.selected.and_then(|id| self.state.session(id))
    }

    fn request_image(&mut self, session_id: SessionId, path: &Path) {
        if self.requested.insert(path.to_path_buf())
            && let Some(id) = self.query(Query::ReadArtifact { session_id, path: path.to_path_buf() })
        {
            self.image_requests.insert(id, path.to_path_buf());
        }
    }

    fn create_session(&mut self, cx: &mut Context<Self>) {
        let workspace = PathBuf::from(self.workspace.read(cx).text().trim());
        self.state.last_error = None;
        let model = self.model.map(String::from);
        self.pending_create = self.send(Command::CreateSession { agent: AgentKind::Claude, model, workspace });
        self.show_sessions = false;
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected else {
            self.state.last_error = Some("먼저 세션을 만드세요".into());
            return cx.notify();
        };
        let text = self.composer.update(cx, |c, cx| c.take(window, cx));
        if text.trim().is_empty() {
            return;
        }
        self.state.last_error = None;
        self.send(Command::SendMessage { session_id, text });
        cx.notify();
    }

    fn respond(&mut self, req: &ApprovalRequest, response: ApprovalResponse) {
        self.send(Command::RespondApproval {
            approval_id: req.approval_id,
            action_hash: req.action_hash.clone(),
            response,
        });
    }

    fn open_admin(&mut self, tab: AdminTab, cx: &mut Context<Self>) {
        self.view = View::Admin;
        self.admin_tab = tab;
        self.show_sessions = false;
        self.state.admin.error = None;
        match tab {
            AdminTab::Devices => self.query(Query::Devices),
            AdminTab::Accounts => self.query(Query::Accounts),
            AdminTab::Skills => self.query(Query::Skills),
            AdminTab::Stats => self.query(Query::Stats),
            AdminTab::Workflows | AdminTab::Audit => None,
        };
        cx.notify();
    }

    fn connect_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            self.onboarding_error = Some("클립보드가 비어 있습니다".into());
            return cx.notify();
        };
        let result = match &self.connector {
            Some(connect) => connect(text.trim()),
            None => Err("this build cannot pair".into()),
        };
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
        let origins: Vec<String> = v(F_ORIGIN).split([',', ' ']).filter(|s| !s.is_empty()).map(origin_input).collect();
        let account = AccountInfo {
            id: v(F_ID),
            service: v(F_SERVICE),
            alias: v(F_ALIAS),
            purpose: v(F_PURPOSE),
            allowed_origins: origins,
        };
        let password = v(F_PASSWORD);
        if account.id.is_empty() || account.allowed_origins.is_empty() || (!form.editing && password.is_empty()) {
            self.state.admin.error = Some("ID, 사이트 주소, 비밀번호(새 계정)는 꼭 필요합니다".into());
            return cx.notify();
        }
        let username = v(F_USERNAME);
        // Clear the password field right away; nothing keeps it in the UI.
        if let Some((_, input)) = form.fields.iter().find(|(l, _)| *l == F_PASSWORD) {
            input.update(cx, |i, cx| i.set_text("", window, cx));
        }
        self.query(Query::SaveAccount { account, username, password: (!password.is_empty()).then_some(password) });
        self.account_form = None;
        cx.notify();
    }

    // ------------------------------------------------------------ small widgets

    fn button(
        &self,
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
            .py_1()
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
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .border_1()
            .border_color(if active { t.accent } else { t.border })
            .when(active, |d| d.bg(t.user_bubble))
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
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
        let status_color = if self.state.connected { t.ok } else { t.warn };
        let status = if self.state.status.is_empty() { "연결 중…".to_string() } else { self.state.status.clone() };
        let pending = self.state.pending_approvals();
        let first_pending = pending.first().map(|(s, _)| *s);
        let pending_count = pending.len();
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
                        d.child(self.button("close-list", "닫기", t.muted, cx, |this, _, cx| {
                            this.show_sessions = false;
                            cx.notify();
                        }))
                    }),
            )
            .when_some(first_pending, |d, s| {
                d.child(self.button(
                    "inbox",
                    &format!("승인 대기 {pending_count}건 →"),
                    t.warn,
                    cx,
                    move |this, _, cx| {
                        this.selected = Some(s);
                        this.view = View::Chat;
                        this.show_sessions = false;
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    },
                ))
            })
            .child(div().text_xs().text_color(t.muted).child("새 세션 (Claude Code)"))
            .child(self.field(&self.workspace))
            .child(div().flex().flex_wrap().gap_1().children({
                let mut chips = vec![];
                for (i, (label, m)) in MODELS.iter().enumerate() {
                    let m = *m;
                    chips.push(self.chip(format!("model{i}"), label, self.model == m, cx, move |this, _, cx| {
                        this.model = m;
                        cx.notify();
                    }));
                }
                chips
            }))
            .child(self.button("new", "+ 새 세션 만들기", t.accent, cx, |this, _, cx| this.create_session(cx)))
            .child(div().text_xs().text_color(t.muted).mt_2().child("세션"))
            .child(div().id("sessions").flex_1().min_w_0().overflow_y_scroll().flex().flex_col().gap_1().children(
                self.state.sessions.iter().rev().map(|s| {
                    let id = s.id;
                    let active = self.selected == Some(id) && self.view != View::Admin;
                    let badge = if s.pending_approvals().count() > 0 {
                        " · 승인 대기"
                    } else if s.busy() {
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
                            this.selected = Some(id);
                            this.view = View::Chat;
                            this.show_sessions = false;
                            this.scroll.scroll_to_bottom();
                            cx.notify();
                        }))
                }),
            ))
            .child(self.button("admin", "관리 (기기·계정·스킬·통계)", t.muted, cx, |this, _, cx| {
                let tab = this.admin_tab;
                this.open_admin(tab, cx)
            }))
            .child(self.button("stop", "긴급 중지 (모든 작업 취소)", t.danger, cx, |this, _, _| {
                this.send(Command::EmergencyStop);
            }))
    }

    // ------------------------------------------------------------ chat

    fn item(&self, i: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let md = markdown::Colors { code_bg: t.code_bg, muted: t.muted, mono: MONO };
        match item {
            Item::User(text) => div()
                .flex()
                .justify_end()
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
                .into_any_element(),
            Item::Assistant(text) => div()
                .w_full()
                .min_w_0()
                .max_w(px(760.))
                .flex()
                .flex_col()
                .gap_2()
                .children(markdown::render(text, &md))
                .into_any_element(),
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
                let card = div()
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
                            .child(div().font_weight(FontWeight::BOLD).child(format!("승인 요청 · {}", req.tool)))
                            .child(div().text_xs().text_color(risk_color).child(format!("위험도 {:?}", req.risk))),
                    )
                    .child(div().text_sm().font_family(MONO).child(pao_client::summarize(&req.input)));
                match resolution {
                    Some(r) => card
                        .child(div().text_sm().text_color(t.muted).child(match r {
                            Resolution::Approved => "승인됨".to_string(),
                            Resolution::ApprovedForSession => "이 세션 동안 승인됨".into(),
                            Resolution::Rejected { .. } => "거절됨".into(),
                            Resolution::Expired => "만료되어 거절됨".into(),
                            Resolution::Abandoned => "작업 종료로 무효화됨".into(),
                        }))
                        .into_any_element(),
                    None => {
                        let (r1, r2, r3) = (req.clone(), req.clone(), req.clone());
                        card.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(self.button(format!("ok{i}"), "승인", t.ok, cx, move |this, _, _| {
                                    this.respond(&r1, ApprovalResponse::ApproveOnce)
                                }))
                                .child(self.button(
                                    format!("ses{i}"),
                                    "이 세션 동안 승인",
                                    t.accent,
                                    cx,
                                    move |this, _, _| this.respond(&r2, ApprovalResponse::ApproveForSession),
                                ))
                                .child(self.button(format!("no{i}"), "거절", t.danger, cx, move |this, _, _| {
                                    this.respond(&r3, ApprovalResponse::Reject { reason: None })
                                })),
                        )
                        .into_any_element()
                    }
                }
            }
        }
    }

    fn header(&self, compact: bool, session: Option<&Session>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let title = match (self.view, session) {
            (View::Admin, _) => "관리".to_string(),
            (_, Some(s)) if compact => file_name(&s.workspace),
            (_, Some(s)) => format!(
                "{} · Claude{} · ${:.3}",
                s.workspace.display(),
                s.model.as_ref().map(|m| format!(" ({m})")).unwrap_or_default(),
                s.cost_usd
            ),
            (_, None) if compact => "세션을 선택하거나 만드세요".into(),
            (_, None) => "세션이 없습니다. 왼쪽에서 작업 폴더를 정하고 새 세션을 만드세요.".into(),
        };
        let running = session.and_then(|s| s.busy().then(|| s.task.as_ref().map(|(id, _)| *id)).flatten());
        let pending = self.state.pending_approvals().len();
        let session_id = session.map(|s| s.id);
        let artifacts = session.map(|s| s.artifacts.len()).unwrap_or(0);
        let admin = self.view == View::Admin;
        div()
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
                    .when(compact, |d| {
                        d.child(div().size_2().flex_none().rounded_full().bg(if self.state.connected {
                            t.ok
                        } else {
                            t.warn
                        }))
                        .child(self.button("menu", "☰", t.accent, cx, |this, _, cx| {
                            this.show_sessions = true;
                            cx.notify();
                        }))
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
                        d.child(self.button("inbox-c", &format!("승인 {pending}"), t.warn, cx, |this, _, cx| {
                            if let Some((s, _)) = this.state.pending_approvals().first() {
                                this.selected = Some(*s);
                                this.view = View::Chat;
                                this.scroll.scroll_to_bottom();
                            }
                            cx.notify();
                        }))
                    })
                    .when_some(running.filter(|_| !admin), |d, task_id| {
                        d.child(self.button("cancel", "작업 취소", t.danger, cx, move |this, _, _| {
                            this.send(Command::Cancel { task_id });
                        }))
                    }),
            )
            .when_some(session_id.filter(|_| !admin), |d, sid| {
                d.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(self.chip("tab-chat", "대화", self.view == View::Chat, cx, |this, _, cx| {
                            this.view = View::Chat;
                            cx.notify();
                        }))
                        .child(self.chip(
                            "tab-art",
                            &format!("결과물 {artifacts}"),
                            self.view == View::Artifacts,
                            cx,
                            |this, _, cx| {
                                this.view = View::Artifacts;
                                cx.notify();
                            },
                        ))
                        .child(div().flex_1().min_w_0())
                        .child(self.button("close-session", "세션 종료", t.muted, cx, move |this, _, cx| {
                            this.send(Command::CloseSession { session_id: sid });
                            this.view = View::Chat;
                            cx.notify();
                        })),
                )
            })
            .when(admin, |d| {
                let mut chips = vec![];
                for (tab, label) in ADMIN_TABS {
                    let tab = *tab;
                    chips.push(self.chip(
                        format!("admin-{label}"),
                        label,
                        self.admin_tab == tab,
                        cx,
                        move |this, _, cx| this.open_admin(tab, cx),
                    ));
                }
                d.child(div().flex().flex_wrap().gap_1().children(chips))
            })
    }

    fn chat(&self, session: Option<&Session>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let items: Vec<AnyElement> = session
            .map(|s| s.items.iter().enumerate().map(|(i, it)| self.item(i, it, cx)).collect())
            .unwrap_or_default();
        let running = session.is_some_and(|s| s.busy());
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
        let focused = self.composer.read(cx).is_focused(window);
        let line = window.line_height();
        let edit_bar = (compact && focused).then(|| {
            let ops: [(&str, &str, EditOp); 4] = [
                ("sel-all", "전체 선택", TextInput::select_all_text),
                ("copy", "복사", TextInput::copy_text),
                ("cut", "잘라내기", TextInput::cut_text),
                ("paste", "붙여넣기", TextInput::paste_text),
            ];
            let mut chips = vec![];
            for (id, label, f) in ops {
                chips.push(self.chip(id, label, false, cx, move |this, window, cx| {
                    this.composer.update(cx, |c, cx| f(c, window, cx));
                }));
            }
            div().flex().gap_1().children(chips)
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(t.border)
            // GPUI has no native iOS edit menu yet; offer the basics as buttons.
            .children(edit_bar)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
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
                    .child(self.button("send", "전송", t.accent, cx, |this, window, cx| this.send_message(window, cx))),
            )
    }

    // ------------------------------------------------------------ artifacts

    fn artifacts(&self, session: &Session, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let sid = session.id;
        let shown = self.artifact.clone();
        let content = self.state.admin.artifact.as_ref();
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
                    _ => match &self.state.admin.error {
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
                            this.state.admin.artifact = None;
                            this.state.admin.error = None;
                            if image_format(&path).is_some() {
                                this.request_image(sid, &path);
                            } else {
                                this.query(Query::ReadArtifact { session_id: sid, path: path.clone() });
                            }
                            cx.notify();
                        })),
                );
            // Deleting removes the real file: ask once more before sending.
            let row = if confirming {
                row.child(self.button(format!("art-del-ok{i}"), "정말 삭제", t.danger, cx, move |this, _, cx| {
                    this.send(Command::DeleteArtifact { session_id: sid, path: del.clone() });
                    this.confirm_delete = None;
                    cx.notify();
                }))
                .child(self.button(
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
                row.child(self.chip(format!("art-del{i}"), "삭제", false, cx, move |this, _, cx| {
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

    fn admin(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = &self.state.admin;
        let body: AnyElement = match self.admin_tab {
            AdminTab::Devices => self.devices_view(cx),
            AdminTab::Workflows => self.workflows_view(cx),
            AdminTab::Accounts => self.accounts_view(cx),
            AdminTab::Skills => div()
                .flex()
                .flex_col()
                .gap_2()
                .children(a.skills.iter().flatten().map(|s| {
                    div()
                        .flex()
                        .flex_col()
                        .py_1()
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            div().flex().gap_2().child(div().font_weight(FontWeight::BOLD).child(s.id.clone())).child(
                                div().text_sm().text_color(t.muted).child(format!(
                                    "v{} · {}",
                                    s.version,
                                    if s.builtin { "기본" } else { "설치됨" }
                                )),
                            ),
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
                .children(self.state.audit.iter().rev().take(300).map(|e| {
                    let secs = (e.at / 1000) % 86_400;
                    div()
                        .flex()
                        .gap_3()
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

    fn devices_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = &self.state.admin;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.button(
                "invite",
                "+ 기기 추가 (페어링 초대 만들기)",
                t.accent,
                cx,
                |this, _, cx| {
                    this.state.admin.invite = None;
                    this.query(Query::CreateInvite);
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
                        .child(qr(&json))
                        .child(div().text_sm().child(
                            "iPhone 앱 첫 화면에서 '붙여넣기로 연결'을 누르세요. 5분 안에, 한 번만 쓸 수 있습니다.",
                        ))
                        .child(self.button("copy-invite", "초대 복사", t.accent, cx, move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                        })),
                )
            })
            .child(div().font_weight(FontWeight::BOLD).child("페어링된 기기"))
            .children(a.devices.iter().flatten().map(|d| {
                let id = d.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_1()
                    .child(div().flex_1().min_w_0().child(format!("{} ({})", d.name, d.id)))
                    .child(self.button(format!("revoke-{}", d.id), "폐기", t.danger, cx, move |this, _, _| {
                        this.query(Query::RevokeDevice { id: id.clone() });
                    }))
            }))
            .into_any_element()
    }

    fn workflows_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(self.state.workflows.is_empty(), |d| {
                d.child(
                    div().text_color(t.muted).child(
                        "실행한 워크플로가 없습니다. Claude가 workflow_run으로 제안하고 승인하면 여기에 보입니다.",
                    ),
                )
            })
            .children(self.state.workflows.iter().rev().map(|w| {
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
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().font_weight(FontWeight::BOLD).child(w.name.clone()))
                            .child(div().text_sm().text_color(color).child(status))
                            .child(div().flex_1().min_w_0())
                            .when(w.finished.is_none(), |d| {
                                d.child(self.button(format!("wfc{wid}"), "취소", t.danger, cx, move |this, _, _| {
                                    this.send(Command::CancelWorkflow { workflow_id: wid });
                                }))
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
                            .gap_2()
                            .text_sm()
                            .child(div().w(px(120.)).flex_none().font_family(MONO).child(id.clone()))
                            .child(div().flex_1().min_w_0().text_color(color).child(label))
                    }))
            }))
            .into_any_element()
    }

    fn stats_view(&self) -> AnyElement {
        let t = self.theme;
        let Some(s) = &self.state.admin.stats else {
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

    fn accounts_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = &self.state.admin;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().text_color(t.muted).child(
                "비밀번호는 암호화된 금고(vault.enc, 열쇠는 Keychain)에 저장됩니다. Claude는 비밀번호를 볼 수 없고, \
                 허용된 사이트 주소에서만 Host가 직접 입력합니다. 추가·수정은 Mac에서만 됩니다.",
            ))
            .when(self.account_form.is_none(), |d| {
                d.child(self.button("acc-new", "+ 계정 추가", t.accent, cx, |this, _, cx| {
                    this.account_form = Some(AccountForm::new(None, cx));
                    cx.notify();
                }))
            })
            .when_some(self.account_form.as_ref(), |d, form| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(t.border)
                        .children(form.fields.iter().map(|(label, input)| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xs().text_color(t.muted).child(*label))
                                .child(self.field(input))
                        }))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(self.button("acc-save", "저장", t.ok, cx, |this, window, cx| {
                                    this.save_account(window, cx)
                                }))
                                .child(self.button("acc-cancel", "취소", t.muted, cx, |this, _, cx| {
                                    this.account_form = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .children(a.accounts.iter().flatten().map(|acc| {
                let (edit, del) = (acc.clone(), acc.id.clone());
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(t.border)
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
                    .child(self.button(format!("acc-edit-{}", acc.id), "수정", t.accent, cx, move |this, _, cx| {
                        this.account_form = Some(AccountForm::new(Some(&edit), cx));
                        cx.notify();
                    }))
                    .child(self.button(format!("acc-del-{}", acc.id), "삭제", t.danger, cx, move |this, _, _| {
                        this.query(Query::DeleteAccount { id: del.clone() });
                    }))
            }))
            .into_any_element()
    }

    // ------------------------------------------------------------ onboarding (phone)

    fn onboarding(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            .child(self.button("paste-invite", "붙여넣기로 연결", t.accent, cx, |this, _, cx| {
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
    }
}

impl Render for ChatApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Fetch the images the visible chat refers to (once each).
        if let Some(s) = self.current().cloned() {
            for path in s.items.iter().filter_map(item_image) {
                if !self.images.contains_key(&path) {
                    self.request_image(s.id, &path);
                }
            }
        }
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
        if self.conn.is_none() {
            return root.child(self.onboarding(cx));
        }
        let session = self.current().cloned();
        let body: AnyElement = match (self.view, &session) {
            (View::Admin, _) => self.admin(cx),
            (View::Artifacts, Some(s)) => self.artifacts(s, cx).into_any_element(),
            _ => self.chat(session.as_ref(), cx).into_any_element(),
        };
        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.header(compact, session.as_ref(), cx))
            .child(body)
            .when_some(self.state.last_error.clone(), |d, e| {
                d.child(div().px_4().py_1().text_sm().text_color(t.danger).child(e))
            })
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
