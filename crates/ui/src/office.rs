//! AI Office 3-tab shared UI (`사무실` / `업무 현황` / `정기 업무`, `UX-07`, `ORCH-14`).
//!
//! Renders strictly from [`AppSnapshot`] and dispatches [`AppIntent`] through [`AppFacade`].
//! All colors bind to [`DesignTokens`] with zero emoji codepoints and zero business logic.

use crate::avatars;
use crate::icons::{LucideIcon, lucide_icon};
use crate::input::{Submitted, TextInput};
use crate::tokens::{RADIUS_CARD_LG, RADIUS_CARD_XL, RADIUS_INPUT_MD, RADIUS_PILL, TOUCH_TARGET_MIN_COMPACT};
use crate::{
    ChatApp, ConfirmAction, SubtaskDraftRow, SubtaskEditorTarget, collect_subtask_wires, default_employee_avatar_key,
    localize_error_message, new_subtask_row, render_progress_gauge,
};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, MouseButton, SharedString, Window, deferred, div, hsla,
    prelude::*, px, relative,
};
use pao_client::facade::{AppIntent, AppSnapshot, FacadeError, OfficeTab, OfficeTaskFilter};
use pao_protocol::{
    DateTime, OfficeRoomStatus, OfficeRoomWire, OfficeScheduleWire, OfficeTaskStatus, OfficeTaskWire, Utc,
};
use std::collections::HashSet;

const CRON_PRESETS: &[(&str, &str)] =
    &[("매일 오전 9시", "0 9 * * *"), ("매주 월 오전 9시", "0 9 * * 1"), ("매시간", "0 * * * *")];

const REPRESENTATIVE_SKILL_OPTIONS: &[(&str, Option<&str>)] = &[
    ("없음", None),
    ("video-producer", Some("video-producer")),
    ("naver-blog", Some("naver-blog")),
    ("tistory-blog", Some("tistory-blog")),
    ("browser-operator", Some("browser-operator")),
];

/// Local form & editor state for `AI 사무실` (`crates/ui/src/office.rs`).
pub(crate) struct OfficeUiState {
    pub show_room_editor: bool,
    pub editing_room_id: Option<String>,
    pub editing_room_is_default: bool,
    pub room_name_input: Entity<TextInput>,
    pub room_desc_input: Entity<TextInput>,
    pub room_avatar_key: String,
    pub room_skill_ids: Vec<String>,
    pub room_form_error: Option<String>,

    pub show_task_creator: bool,
    pub task_room_id: Option<String>,
    pub task_title_input: Entity<TextInput>,
    pub task_summary_input: Entity<TextInput>,
    pub task_form_error: Option<String>,

    /// Single-mounted subtask input paired with the active task card ID (`UX-A03`).
    pub active_subtask_task_id: Option<String>,
    pub subtask_title_input: Entity<TextInput>,

    pub show_schedule_editor: bool,
    pub editing_schedule_id: Option<String>,
    pub schedule_room_id: Option<String>,
    pub schedule_name_input: Entity<TextInput>,
    pub schedule_prompt_input: Entity<TextInput>,
    pub schedule_representative_skill: Option<String>,
    pub schedule_cron_input: Entity<TextInput>,
    pub schedule_enabled: bool,
    pub schedule_favorite: bool,
    pub schedule_avatar_key: String,
    pub schedule_subtasks: Vec<SubtaskDraftRow>,
    pub schedule_form_error: Option<String>,

    /// Task card IDs whose detail body (summary, artifacts, subtasks) is expanded (default collapsed).
    pub expanded_task_cards: HashSet<String>,
    /// Task card IDs whose full multiline summary is expanded (`UX-09`).
    pub expanded_task_summaries: HashSet<String>,
    /// Schedule card IDs whose full multiline prompt is expanded (`UX-09`).
    pub expanded_schedule_prompts: HashSet<String>,
}

impl OfficeUiState {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<ChatApp>) -> Self {
        let room_name_input = cx.new(|cx| TextInput::new(cx, "방 이름 (예: 콘텐츠 기획실)", "").single_line());
        let room_desc_input = cx.new(|cx| TextInput::new(cx, "방 설명 (담당 역할과 업무 범위)", "").single_line());
        let task_title_input =
            cx.new(|cx| TextInput::new(cx, "업무 제목 (예: 네이버 블로그 주간 초안)", "").single_line());
        let task_summary_input = cx.new(|cx| TextInput::new(cx, "업무 요약 또는 참고 메모 (선택)", "").single_line());
        let subtask_title_input = cx.new(|cx| TextInput::new(cx, "하위 작업 제목 입력", "").single_line());
        let schedule_name_input =
            cx.new(|cx| TextInput::new(cx, "정기 업무 이름 (예: 매일 아침 블로그 초안 준비)", "").single_line());
        let schedule_prompt_input =
            cx.new(|cx| TextInput::new(cx, "예약 시각에 실행할 지시 프롬프트를 입력하세요", ""));
        let schedule_cron_input =
            cx.new(|cx| TextInput::new(cx, "Cron 표현식 (예: 0 9 * * *)", "0 9 * * *").single_line());

        cx.subscribe_in(&room_name_input, window, |this, _, _: &Submitted, window, cx| {
            this.submit_office_room(window, cx);
        })
        .detach();
        cx.subscribe_in(&task_title_input, window, |this, _, _: &Submitted, window, cx| {
            this.submit_office_task(window, cx);
        })
        .detach();
        cx.subscribe_in(&subtask_title_input, window, |this, _, _: &Submitted, window, cx| {
            this.submit_active_subtask(window, cx);
        })
        .detach();
        cx.subscribe_in(&schedule_name_input, window, |this, _, _: &Submitted, window, cx| {
            window.focus(&this.office_ui.schedule_prompt_input.read(cx).focus_handle(cx), cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&schedule_prompt_input, window, |this, _, _: &Submitted, window, cx| {
            this.submit_office_schedule(window, cx);
        })
        .detach();
        cx.subscribe_in(&schedule_cron_input, window, |this, _, _: &Submitted, window, cx| {
            this.submit_office_schedule(window, cx);
        })
        .detach();

        Self {
            show_room_editor: false,
            editing_room_id: None,
            editing_room_is_default: false,
            room_name_input,
            room_desc_input,
            room_avatar_key: avatars::AVATAR_PRESET_KEYS
                .first()
                .map(|(k, _)| (*k).to_string())
                .unwrap_or_else(|| "custom-1".into()),
            room_skill_ids: Vec::new(),
            room_form_error: None,
            show_task_creator: false,
            task_room_id: None,
            task_title_input,
            task_summary_input,
            task_form_error: None,
            active_subtask_task_id: None,
            subtask_title_input,
            show_schedule_editor: false,
            editing_schedule_id: None,
            schedule_room_id: None,
            schedule_name_input,
            schedule_prompt_input,
            schedule_representative_skill: None,
            schedule_cron_input,
            schedule_enabled: true,
            schedule_favorite: true,
            schedule_avatar_key: default_employee_avatar_key(),
            schedule_subtasks: Vec::new(),
            schedule_form_error: None,
            expanded_task_cards: HashSet::new(),
            expanded_task_summaries: HashSet::new(),
            expanded_schedule_prompts: HashSet::new(),
        }
    }
}

fn room_status_label(status: OfficeRoomStatus) -> &'static str {
    match status {
        OfficeRoomStatus::Working => "작업 중",
        OfficeRoomStatus::AwaitingReview => "확인 필요",
        OfficeRoomStatus::Blocked => "차단됨",
        OfficeRoomStatus::Idle => "대기",
    }
}

fn task_status_label(status: OfficeTaskStatus) -> &'static str {
    match status {
        OfficeTaskStatus::InProgress => "진행 중",
        OfficeTaskStatus::AwaitingReview => "확인",
        OfficeTaskStatus::OnHold => "보류",
        OfficeTaskStatus::Done => "완성",
    }
}

fn filter_button_label(filter: OfficeTaskFilter) -> &'static str {
    match filter {
        OfficeTaskFilter::InProgress => "진행 중",
        OfficeTaskFilter::AwaitingReview => "확인",
        OfficeTaskFilter::OnHold => "보류",
        OfficeTaskFilter::Done => "완성",
        OfficeTaskFilter::All => "전부",
    }
}

fn format_hhmm(at: DateTime<Utc>) -> String {
    at.with_timezone(&chrono::Local).format("%H:%M").to_string()
}

fn format_schedule_time(at: Option<DateTime<Utc>>) -> String {
    at.map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "미예약".into())
}

impl ChatApp {
    fn dispatch_office_intent(
        &mut self,
        intent: AppIntent,
        success_toast: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.facade.dispatch(intent) {
            Ok(_) => {
                self.facade.set_last_error(None);
                if let Some(msg) = success_toast {
                    self.show_toast(msg, cx);
                } else {
                    cx.notify();
                }
                true
            }
            Err(FacadeError::OwnerOnlyForbidden) => {
                self.facade.set_last_error(Some(
                    "AI 사무실 관리 권한이 필요합니다. Mac의 AI 관리 → 기기에서 '관리 허용'으로 설정하세요.".into(),
                ));
                cx.notify();
                false
            }
            Err(err) => {
                self.facade.set_last_error(Some(localize_error_message(&err.to_string())));
                cx.notify();
                false
            }
        }
    }

    fn open_new_room_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.office_ui.show_room_editor = true;
        self.office_ui.editing_room_id = None;
        self.office_ui.editing_room_is_default = false;
        self.office_ui.room_avatar_key = "custom-1".to_string();
        self.office_ui.room_skill_ids.clear();
        self.office_ui.room_form_error = None;
        self.office_ui.room_name_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        self.office_ui.room_desc_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        window.focus(&self.office_ui.room_name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn open_edit_room_editor(&mut self, room: &OfficeRoomWire, window: &mut Window, cx: &mut Context<Self>) {
        self.office_ui.show_room_editor = true;
        self.office_ui.editing_room_id = Some(room.id.clone());
        self.office_ui.editing_room_is_default = room.is_default;
        self.office_ui.room_avatar_key = room.avatar_key.clone();
        self.office_ui.room_skill_ids = room.skill_ids.clone();
        self.office_ui.room_form_error = None;
        let name = room.name.clone();
        let desc = room.description.clone();
        self.office_ui.room_name_input.update(cx, |inp, cx| inp.set_text(&name, window, cx));
        self.office_ui.room_desc_input.update(cx, |inp, cx| inp.set_text(&desc, window, cx));
        window.focus(&self.office_ui.room_name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn submit_office_room(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.office_ui.room_name_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.office_ui.room_form_error = Some("방 이름을 입력해 주세요.".into());
            cx.notify();
            return;
        }
        let description = self.office_ui.room_desc_input.read(cx).text().trim().to_string();
        let intent = AppIntent::SaveOfficeRoom {
            room_id: self.office_ui.editing_room_id.clone(),
            name,
            description,
            avatar_key: self.office_ui.room_avatar_key.clone(),
            skill_ids: self.office_ui.room_skill_ids.clone(),
        };
        if self.dispatch_office_intent(intent, Some("AI 사무실 방을 저장했습니다"), cx) {
            self.office_ui.show_room_editor = false;
            self.office_ui.editing_room_id = None;
            self.office_ui.room_form_error = None;
            self.office_ui.room_name_input.update(cx, |inp, cx| inp.set_text("", window, cx));
            self.office_ui.room_desc_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        }
    }

    fn submit_office_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.office_ui.task_title_input.read(cx).text().trim().to_string();
        if title.is_empty() {
            self.office_ui.task_form_error = Some("업무 제목을 입력해 주세요.".into());
            cx.notify();
            return;
        }
        let room_id = self
            .office_ui
            .task_room_id
            .clone()
            .or_else(|| self.facade.selected_office_room_id().map(str::to_string))
            .or_else(|| self.facade.office().rooms.first().map(|r| r.id.clone()));
        let Some(room_id) = room_id else {
            self.office_ui.task_form_error = Some("먼저 사무실 방을 하나 이상 만들어 주세요.".into());
            cx.notify();
            return;
        };
        let summary = self.office_ui.task_summary_input.read(cx).text().trim().to_string();
        let intent = AppIntent::CreateOfficeTask { room_id, title, summary };
        if self.dispatch_office_intent(intent, Some("새 업무를 등록했습니다"), cx) {
            self.office_ui.show_task_creator = false;
            self.office_ui.task_form_error = None;
            self.office_ui.task_title_input.update(cx, |inp, cx| inp.set_text("", window, cx));
            self.office_ui.task_summary_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        }
    }

    fn submit_active_subtask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task_id) = self.office_ui.active_subtask_task_id.clone() else {
            return;
        };
        let title = self.office_ui.subtask_title_input.read(cx).text().trim().to_string();
        if title.is_empty() {
            return;
        }
        let intent = AppIntent::AddOfficeSubtask { task_id, title, assignee: "소유자".into() };
        if self.dispatch_office_intent(intent, Some("하위 작업을 추가했습니다"), cx) {
            self.office_ui.subtask_title_input.update(cx, |inp, cx| inp.set_text("", window, cx));
            self.office_ui.active_subtask_task_id = None;
        }
    }

    fn open_new_schedule_editor(
        &mut self,
        default_room_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.office_ui.show_schedule_editor = true;
        self.office_ui.editing_schedule_id = None;
        self.open_subtask_assignee_select = None;
        self.office_ui.schedule_room_id = default_room_id;
        self.office_ui.schedule_representative_skill = None;
        self.office_ui.schedule_enabled = false;
        self.office_ui.schedule_favorite = true;
        self.office_ui.schedule_avatar_key = default_employee_avatar_key();
        self.office_ui.schedule_subtasks.clear();
        self.office_ui.schedule_form_error = None;
        self.office_ui.schedule_name_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        self.office_ui.schedule_prompt_input.update(cx, |inp, cx| inp.set_text("", window, cx));
        self.office_ui.schedule_cron_input.update(cx, |inp, cx| inp.set_text("0 9 * * *", window, cx));
        window.focus(&self.office_ui.schedule_name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn open_edit_schedule_editor(&mut self, sched: &OfficeScheduleWire, window: &mut Window, cx: &mut Context<Self>) {
        self.office_ui.show_schedule_editor = true;
        self.office_ui.editing_schedule_id = Some(sched.id.clone());
        self.open_subtask_assignee_select = None;
        self.office_ui.schedule_room_id = Some(sched.room_id.clone());
        self.office_ui.schedule_representative_skill = sched.representative_skill.clone();
        self.office_ui.schedule_enabled = sched.enabled;
        self.office_ui.schedule_favorite = sched.favorite;
        self.office_ui.schedule_avatar_key =
            if sched.avatar_key.trim().is_empty() { default_employee_avatar_key() } else { sched.avatar_key.clone() };
        self.office_ui.schedule_subtasks =
            sched.subtasks.iter().enumerate().map(|(i, s)| new_subtask_row(Some(s), i, cx)).collect();
        self.office_ui.schedule_form_error = None;
        let name = sched.name.clone();
        let prompt = sched.prompt.clone();
        let cron = sched.cron_expr.clone();
        self.office_ui.schedule_name_input.update(cx, |inp, cx| inp.set_text(&name, window, cx));
        self.office_ui.schedule_prompt_input.update(cx, |inp, cx| inp.set_text(&prompt, window, cx));
        self.office_ui.schedule_cron_input.update(cx, |inp, cx| inp.set_text(&cron, window, cx));
        window.focus(&self.office_ui.schedule_name_input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn duplicate_office_schedule(&mut self, sched: &OfficeScheduleWire, cx: &mut Context<Self>) {
        let copy_name = format!("{} (복사)", sched.name.trim());
        let intent = AppIntent::SaveOfficeSchedule {
            schedule_id: None,
            room_id: sched.room_id.clone(),
            name: copy_name.clone(),
            prompt: sched.prompt.clone(),
            representative_skill: sched.representative_skill.clone(),
            cron_expr: sched.cron_expr.clone(),
            enabled: false,
            avatar_key: Some(sched.avatar_key.clone()),
            subtasks: sched.subtasks.clone(),
            favorite: Some(sched.favorite),
        };
        let toast = if sched.enabled {
            format!("'{copy_name}' 직원을 복사했습니다 (중복 실행 방지를 위해 수시 호출로 등록)")
        } else {
            format!("'{copy_name}' 직원을 복사했습니다")
        };
        self.dispatch_office_intent(intent, Some(&toast), cx);
    }

    fn submit_office_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.office_ui.schedule_name_input.read(cx).text().trim().to_string();
        let mut prompt = self.office_ui.schedule_prompt_input.read(cx).text().trim().to_string();
        let subtasks = collect_subtask_wires(&self.office_ui.schedule_subtasks, cx);
        if prompt.is_empty() && !subtasks.is_empty() {
            prompt = subtasks
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}. {}", i + 1, s.title))
                .collect::<Vec<_>>()
                .join("\n");
        }
        let raw_cron = self.office_ui.schedule_cron_input.read(cx).text().trim().to_string();
        let cron_expr =
            if raw_cron.is_empty() && !self.office_ui.schedule_enabled { "0 9 * * *".to_string() } else { raw_cron };
        if name.is_empty() || prompt.is_empty() || (self.office_ui.schedule_enabled && cron_expr.is_empty()) {
            self.office_ui.schedule_form_error =
                Some("직원 이름, 하위 작업 또는 업무 매뉴얼, Cron 표현식을 입력해 주세요.".into());
            cx.notify();
            return;
        }
        let room_id = self
            .office_ui
            .schedule_room_id
            .clone()
            .or_else(|| self.facade.selected_office_room_id().map(str::to_string))
            .or_else(|| self.facade.office().rooms.first().map(|r| r.id.clone()));
        let Some(room_id) = room_id else {
            self.office_ui.schedule_form_error = Some("먼저 직원을 배정할 방을 만들어 주세요.".into());
            cx.notify();
            return;
        };
        let intent = AppIntent::SaveOfficeSchedule {
            schedule_id: self.office_ui.editing_schedule_id.clone(),
            room_id,
            name,
            prompt,
            representative_skill: self.office_ui.schedule_representative_skill.clone(),
            cron_expr,
            enabled: self.office_ui.schedule_enabled,
            avatar_key: Some(self.office_ui.schedule_avatar_key.clone()),
            subtasks,
            favorite: Some(self.office_ui.schedule_favorite),
        };
        if self.dispatch_office_intent(intent, Some("직원(업무)을 저장했습니다"), cx) {
            self.office_ui.show_schedule_editor = false;
            self.office_ui.editing_schedule_id = None;
            self.open_subtask_assignee_select = None;
            self.office_ui.schedule_subtasks.clear();
            self.office_ui.schedule_form_error = None;
            self.office_ui.schedule_name_input.update(cx, |inp, cx| inp.set_text("", window, cx));
            self.office_ui.schedule_prompt_input.update(cx, |inp, cx| inp.set_text("", window, cx));
            self.office_ui.schedule_cron_input.update(cx, |inp, cx| inp.set_text("0 9 * * *", window, cx));
            cx.notify();
        }
    }

    /// Small icon+text neutral pill button used across AI Office action rows.
    #[allow(clippy::too_many_arguments)]
    fn office_icon_btn(
        &self,
        compact: bool,
        id: impl Into<SharedString>,
        icon: LucideIcon,
        label: &str,
        danger: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let fg = if danger { t.text_danger } else { t.text_primary };
        let icon_color = if danger { t.text_danger } else { t.text_secondary };
        let hover_border = if danger { t.text_danger } else { t.border_focus };
        div()
            .id(id.into())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap_1p5()
            .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).px_3().py_2())
            .when(!compact, |d| d.px_2p5().py_1())
            .rounded(px(RADIUS_PILL))
            .border_1()
            .border_color(if danger { t.border_strong } else { t.border_subtle })
            .bg(if danger { t.surface_elevated } else { t.surface_strong })
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .active(|s| s.opacity(0.72))
            .child(lucide_icon(icon, 13.0, icon_color))
            .child(label.to_string())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| on(this, window, cx)))
    }

    /// Main entry point for the `AI 사무실` view (`UX-07`, `ORCH-14`, `ORCH-15`).
    pub(crate) fn office_view(
        &self,
        compact: bool,
        snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let active_tab = snap.office_tab;
        let pending_total = snap.office_pending_review_count;
        let can_read = snap.is_owner || snap.office_access.can_read();
        let can_manage = snap.is_owner || snap.office_access.can_manage();

        let tab_bar = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(self.chip(
                compact,
                "office-tab-office",
                "사무실",
                active_tab == OfficeTab::Office,
                cx,
                |this, _, cx| {
                    let _ = this.facade.dispatch(AppIntent::SelectOfficeTab(OfficeTab::Office));
                    cx.notify();
                },
            ))
            .child(self.chip(
                compact,
                "office-tab-work",
                &if pending_total > 0 { format!("업무 현황 ({pending_total})") } else { "업무 현황".into() },
                active_tab == OfficeTab::WorkStatus,
                cx,
                |this, _, cx| {
                    let _ = this.facade.dispatch(AppIntent::SelectOfficeTab(OfficeTab::WorkStatus));
                    cx.notify();
                },
            ))
            .child(self.chip(
                compact,
                "office-tab-schedules",
                "정기 업무",
                active_tab == OfficeTab::Schedules,
                cx,
                |this, _, cx| {
                    let _ = this.facade.dispatch(AppIntent::SelectOfficeTab(OfficeTab::Schedules));
                    cx.notify();
                },
            ));

        let header = div()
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
                            .child(lucide_icon(LucideIcon::Building2, 18.0, t.text_accent))
                            .child(
                                div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child("AI 사무실"),
                            )
                            .when(can_read, |row| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .bg(t.surface_strong)
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .child(format!(
                                            "방 {}개 · 업무 {}건",
                                            snap.office.rooms.len(),
                                            snap.office.tasks.len()
                                        )),
                                )
                            })
                            .when(!can_read, |row| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .bg(t.surface_strong)
                                        .text_xs()
                                        .text_color(t.text_danger)
                                        .child("접근 차단"),
                                )
                            })
                            .when(can_read && !can_manage, |row| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .bg(t.surface_strong)
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .child("읽기 전용"),
                                )
                            }),
                    )
                    .when(can_read, |row| {
                        row.child(self.btn_secondary(compact, "office-refresh", "새로고침", cx, |this, _, cx| {
                            let _ = this.facade.dispatch(AppIntent::RefreshOffice);
                            this.show_toast("AI 사무실 상태를 새로고침했습니다", cx);
                        }))
                    }),
            )
            .when(can_read, |col| col.child(tab_bar));

        let readonly_banner = if !can_read {
            Some(
                div()
                    .id("office-readonly-banner")
                    .w_full()
                    .min_w_0()
                    .px_4()
                    .py_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_panel)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(t.text_secondary)
                    .child(div().size_2().flex_none().rounded_full().bg(t.status_danger))
                    .child(div().flex_1().min_w_0().child(
                        "이 기기에는 AI 사무실 접근 권한이 차단되어 있습니다. Mac의 AI 관리 → 기기에서 이 기기의 권한(읽기 전용 또는 관리 허용)을 켜면 바로 열립니다.",
                    )),
            )
        } else if !can_manage {
            Some(
                div()
                    .id("office-readonly-banner")
                    .w_full()
                    .min_w_0()
                    .px_4()
                    .py_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_panel)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(t.text_secondary)
                    .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                    .child(div().flex_1().min_w_0().child(
                        "읽기 전용 권한으로 AI 사무실을 보고 있습니다. 방·업무·정기 업무 관리는 Mac의 AI 관리 → 기기에서 '관리 허용'으로 바꾸면 사용할 수 있습니다.",
                    )),
            )
        } else {
            None
        };

        let tab_body = can_read.then(|| match active_tab {
            OfficeTab::Office => self.office_rooms_tab(compact, can_manage, snap, window, cx),
            OfficeTab::WorkStatus => self.office_work_status_tab(compact, can_manage, snap, window, cx),
            OfficeTab::Schedules => self.office_schedules_tab(compact, can_manage, snap, cx),
        });

        div()
            .id("office-view")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .when(compact, |d| d.p_3())
            .when(!compact, |d| d.p_4())
            .flex()
            .flex_col()
            .gap_4()
            .child(header)
            .when_some(readonly_banner, |d, b| d.child(b))
            .when_some(tab_body, |d, body| d.child(body))
            .into_any_element()
    }

    // ------------------------------------------------------------ Tab 1: 사무실

    fn office_rooms_tab(
        &self,
        compact: bool,
        can_manage: bool,
        snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let pending = snap.office_pending_review_count;

        let pending_banner = if pending > 0 {
            div()
                .id("office-pending-banner")
                .w_full()
                .min_w_0()
                .p_4()
                .rounded(px(RADIUS_CARD_XL))
                .border_1()
                .border_color(t.status_warn)
                .bg(t.surface_elevated)
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(div().size_2p5().flex_none().rounded_full().bg(t.status_warn))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(format!("확인할 업무 {pending}건")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .child("초안 또는 자동 준비가 끝난 업무를 검토하고 완료 처리하세요."),
                                ),
                        ),
                )
                .child(self.btn_primary(compact, "office-go-review", "확인하러 가기", cx, |this, _, cx| {
                    let _ = this.facade.dispatch(AppIntent::SetOfficeTaskFilter(OfficeTaskFilter::AwaitingReview));
                    let _ = this.facade.dispatch(AppIntent::SelectOfficeTab(OfficeTab::WorkStatus));
                    cx.notify();
                }))
        } else {
            div()
                .id("office-all-clear-banner")
                .w_full()
                .min_w_0()
                .px_4()
                .py_3()
                .rounded(px(RADIUS_CARD_LG))
                .border_1()
                .border_color(t.border_subtle)
                .bg(t.surface_panel)
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(t.text_secondary)
                .child(div().size_2().flex_none().rounded_full().bg(t.status_ok))
                .child(div().flex_1().min_w_0().child("확인할 업무 0건 · 모든 방이 정상 대기 또는 작업 중입니다."))
        };

        let toolbar = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(format!("사무실 방 ({})", snap.office.rooms.len())),
            )
            .when(can_manage, |d| {
                d.child(self.office_icon_btn(
                    compact,
                    "office-add-room-btn",
                    LucideIcon::Plus,
                    "새 방 추가",
                    false,
                    cx,
                    |this, window, cx| this.open_new_room_editor(window, cx),
                ))
            });

        let editor =
            (can_manage && self.office_ui.show_room_editor).then(|| self.office_room_editor(compact, window, cx));

        let rooms_grid: AnyElement = if snap.office.rooms.is_empty() {
            div()
                .w_full()
                .p_4()
                .rounded(px(RADIUS_CARD_LG))
                .border_1()
                .border_color(t.border_subtle)
                .bg(t.surface_panel)
                .text_sm()
                .text_color(t.text_muted)
                .child("등록된 사무실 방이 없습니다. 새 방을 추가하거나 호스트 연결을 확인하세요.")
                .into_any_element()
        } else if compact {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .children(snap.office.rooms.iter().map(|room| self.office_room_card(true, can_manage, snap, room, cx)))
                .into_any_element()
        } else {
            let mut rows = Vec::new();
            for pair in snap.office.rooms.chunks(2) {
                let mut row = div().w_full().min_w_0().flex().gap_3();
                row = row.child(
                    div().flex_1().min_w_0().child(self.office_room_card(false, can_manage, snap, &pair[0], cx)),
                );
                if let Some(second) = pair.get(1) {
                    row = row.child(
                        div().flex_1().min_w_0().child(self.office_room_card(false, can_manage, snap, second, cx)),
                    );
                } else {
                    row = row.child(div().flex_1().min_w_0());
                }
                rows.push(row);
            }
            div().w_full().min_w_0().flex().flex_col().gap_3().children(rows).into_any_element()
        };

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(pending_banner)
            .child(toolbar)
            .when_some(editor, |d, ed| d.child(ed))
            .child(rooms_grid)
            .into_any_element()
    }

    fn office_room_card(
        &self,
        compact: bool,
        can_manage: bool,
        snap: &AppSnapshot,
        room: &OfficeRoomWire,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let room_id = room.id.clone();
        let room_id_for_emp = room.id.clone();
        let room_for_edit = room.clone();
        let led = avatars::status_led_color(room.status, &t);
        let bubble_text =
            if room.status_bubble.trim().is_empty() { "대기 중".to_string() } else { room.status_bubble.clone() };
        let room_employees: Vec<&OfficeScheduleWire> =
            snap.office.schedules.iter().filter(|s| s.room_id == room.id).collect();

        div()
            .id(SharedString::from(format!("office-room-card-{}", room.id)))
            .w_full()
            .min_w_0()
            .p_4()
            .rounded(px(RADIUS_CARD_XL))
            .border_1()
            .border_color(if room.pending_review_count > 0 { t.status_warn } else { t.border_strong })
            .bg(t.surface_elevated)
            .cursor_pointer()
            .hover(move |s| s.border_color(t.border_focus))
            .active(|s| s.opacity(0.92))
            .on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.facade.dispatch(AppIntent::SelectOfficeRoom(Some(room_id.clone())));
                let _ = this.facade.dispatch(AppIntent::SelectOfficeTab(OfficeTab::WorkStatus));
                cx.notify();
            }))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(avatars::pixel_room_avatar(&room.avatar_key, room.status, 56.0, &t))
                    .child(
                        div()
                            .flex_1()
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
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(room.name.clone()),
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
                                            .child(div().size_1p5().flex_none().rounded_full().bg(led))
                                            .child(room_status_label(room.status)),
                                    )
                                    .when(room.pending_review_count > 0, |row| {
                                        row.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .px_2()
                                                .py_0p5()
                                                .rounded(px(RADIUS_PILL))
                                                .border_1()
                                                .border_color(t.status_warn)
                                                .bg(t.surface_panel)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_warn)
                                                .child(format!("확인 {}", room.pending_review_count)),
                                        )
                                    }),
                            )
                            .when(!room.description.trim().is_empty(), |col| {
                                col.child(div().text_xs().text_color(t.text_secondary).child(room.description.clone()))
                            }),
                    )
                    .when(can_manage, |row| {
                        row.child(self.office_icon_btn(
                            compact,
                            format!("office-edit-room-{}", room.id),
                            LucideIcon::Edit3,
                            "편집",
                            false,
                            cx,
                            move |this, window, cx| this.open_edit_room_editor(&room_for_edit, window, cx),
                        ))
                    }),
            )
            .child(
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
                    .child(bubble_text),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .child(format!("소속 직원 ({})", room_employees.len())),
                            )
                            .when(can_manage, |row| {
                                row.child(self.office_icon_btn(
                                    compact,
                                    format!("office-room-add-emp-{}", room.id),
                                    LucideIcon::Plus,
                                    "직원 추가",
                                    false,
                                    cx,
                                    move |this, window, cx| {
                                        this.open_new_schedule_editor(Some(room_id_for_emp.clone()), window, cx);
                                    },
                                ))
                            }),
                    )
                    .when(room_employees.is_empty(), |col| {
                        col.child(div().text_xs().text_color(t.text_muted).child("배정된 직원이 없습니다."))
                    })
                    .when(!room_employees.is_empty(), |col| {
                        col.child(div().flex().flex_wrap().items_stretch().gap_2().children(
                            room_employees.into_iter().map(|emp| {
                                let emp_for_edit = emp.clone();
                                let emp_id = emp.id.clone();
                                let is_running = emp.is_running;
                                let done = emp.completed_steps;
                                let total = emp.total_steps.max(emp.subtasks.len() as u32).max(1);
                                let step_meta = if is_running {
                                    emp.active_step_title.clone().unwrap_or_else(|| format!("작업 중 ({done}/{total})"))
                                } else if !emp.subtasks.is_empty() {
                                    format!(
                                        "{}단계 · {}",
                                        emp.subtasks.len(),
                                        if emp.enabled { "정기" } else { "수시" }
                                    )
                                } else if emp.enabled {
                                    "정기 실행".to_string()
                                } else {
                                    "수시 호출".to_string()
                                };
                                div()
                                    .id(SharedString::from(format!("office-room-emp-{emp_id}")))
                                    .min_w(px(148.))
                                    .max_w(px(230.))
                                    .px_2p5()
                                    .py_2()
                                    .rounded(px(RADIUS_CARD_LG))
                                    .border_1()
                                    .border_color(if is_running {
                                        t.border_focus
                                    } else if emp.favorite {
                                        t.text_accent
                                    } else {
                                        t.border_subtle
                                    })
                                    .bg(t.surface_panel)
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(avatars::pixel_employee_avatar(
                                                &emp.avatar_key,
                                                is_running,
                                                false,
                                                32.0,
                                                &t,
                                            ))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .when(emp.favorite, |r| {
                                                                r.child(lucide_icon(
                                                                    LucideIcon::Pin,
                                                                    11.0,
                                                                    t.text_accent,
                                                                ))
                                                            })
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_xs()
                                                                    .font_weight(FontWeight::SEMIBOLD)
                                                                    .text_color(t.text_primary)
                                                                    .child(emp.name.clone()),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(if is_running {
                                                                t.text_accent
                                                            } else {
                                                                t.text_muted
                                                            })
                                                            .truncate()
                                                            .child(step_meta),
                                                    ),
                                            ),
                                    )
                                    .when(is_running, |card| card.child(render_progress_gauge(done, total, &t)))
                                    .when(can_manage, |card| {
                                        card.cursor_pointer()
                                            .hover(move |s| s.border_color(t.border_focus).bg(t.surface_strong))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_edit_schedule_editor(&emp_for_edit, window, cx);
                                            }))
                                    })
                            }),
                        ))
                    }),
            )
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
                            .gap_1()
                            .min_w_0()
                            .when(room.skill_ids.is_empty(), |row| {
                                row.child(div().text_xs().text_color(t.text_muted).child("배정 스킬 없음"))
                            })
                            .children(room.skill_ids.iter().map(|skill| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .bg(t.surface_panel)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(skill.clone())
                            })),
                    )
                    .child(
                        div().text_xs().text_color(t.text_muted).child(format!("진행 {}건", room.active_task_count)),
                    ),
            )
            .into_any_element()
    }

    fn office_room_editor(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let is_editing = self.office_ui.editing_room_id.is_some();
        let can_delete = self.office_ui.editing_room_id.is_some() && !self.office_ui.editing_room_is_default;
        let delete_room_id = self.office_ui.editing_room_id.clone();

        let mut available_skills: Vec<String> =
            self.facade.admin_panel().skills.as_deref().unwrap_or(&[]).iter().map(|s| s.id.clone()).collect();
        for assigned in &self.office_ui.room_skill_ids {
            if !available_skills.iter().any(|s| s == assigned) {
                available_skills.push(assigned.clone());
            }
        }
        available_skills.sort();

        div()
            .id("office-room-editor")
            .w_full()
            .min_w_0()
            .p_4()
            .rounded(px(RADIUS_CARD_XL))
            .border_1()
            .border_color(t.border_focus)
            .bg(t.surface_elevated)
            .flex()
            .flex_col()
            .gap_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(if is_editing {
                "사무실 방 편집"
            } else {
                "새 사무실 방 만들기"
            }))
            .child(self.field(&self.office_ui.room_name_input, window, cx))
            .child(self.field(&self.office_ui.room_desc_input, window, cx))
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
                            .child("방 아바타 프리셋"),
                    )
                    .child(div().flex().flex_wrap().gap_2().children(avatars::AVATAR_PRESET_KEYS.iter().map(
                        |&(key, label)| {
                            let selected = self.office_ui.room_avatar_key == key;
                            let key_owned = key.to_string();
                            div()
                                .id(SharedString::from(format!("office-avatar-preset-{key}")))
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(RADIUS_INPUT_MD))
                                .border_1()
                                .border_color(if selected { t.border_focus } else { t.border_strong })
                                .bg(if selected { t.surface_strong } else { t.surface_panel })
                                .cursor_pointer()
                                .child(avatars::pixel_room_avatar(key, OfficeRoomStatus::Idle, 32.0, &t))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                        .text_color(if selected { t.text_accent } else { t.text_primary })
                                        .child(label),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.office_ui.room_avatar_key = key_owned.clone();
                                    cx.notify();
                                }))
                        },
                    ))),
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
                            .child("방에 배정할 스킬"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .when(available_skills.is_empty(), |row| {
                                row.child(div().text_xs().text_color(t.text_muted).child("설치된 스킬이 없습니다."))
                            })
                            .children(available_skills.into_iter().map(|skill_id| {
                                let active = self.office_ui.room_skill_ids.iter().any(|s| s == &skill_id);
                                let sid = skill_id.clone();
                                self.chip(
                                    compact,
                                    format!("office-room-skill-{skill_id}"),
                                    &skill_id,
                                    active,
                                    cx,
                                    move |this, _, cx| {
                                        if let Some(pos) = this.office_ui.room_skill_ids.iter().position(|s| s == &sid)
                                        {
                                            this.office_ui.room_skill_ids.remove(pos);
                                        } else {
                                            this.office_ui.room_skill_ids.push(sid.clone());
                                        }
                                        cx.notify();
                                    },
                                )
                            })),
                    ),
            )
            .when_some(self.office_ui.room_form_error.clone(), |d, err| {
                d.child(div().text_xs().text_color(t.text_danger).child(err))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.btn_primary(compact, "office-room-save", "저장", cx, |this, window, cx| {
                        this.submit_office_room(window, cx);
                    }))
                    .child(self.btn_secondary(compact, "office-room-cancel", "취소", cx, |this, _, cx| {
                        this.office_ui.show_room_editor = false;
                        this.office_ui.editing_room_id = None;
                        this.office_ui.room_form_error = None;
                        cx.notify();
                    }))
                    .when(can_delete, |row| {
                        if let Some(rid) = delete_room_id {
                            let rid_confirm = rid.clone();
                            row.child(self.confirm_danger_btn(
                                compact,
                                format!("office-room-delete-{rid}"),
                                "방 삭제",
                                "정말 방 삭제",
                                ConfirmAction::DeleteOfficeRoom(rid),
                                cx,
                                move |this, _, cx| {
                                    if this.dispatch_office_intent(
                                        AppIntent::DeleteOfficeRoom { room_id: rid_confirm.clone() },
                                        Some("방을 삭제했습니다"),
                                        cx,
                                    ) {
                                        this.office_ui.show_room_editor = false;
                                        this.office_ui.editing_room_id = None;
                                    }
                                },
                            ))
                        } else {
                            row
                        }
                    }),
            )
            .into_any_element()
    }

    // ------------------------------------------------------------ Tab 2: 업무 현황

    fn office_work_status_tab(
        &self,
        compact: bool,
        can_manage: bool,
        snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let selected_room_id = snap.selected_office_room_id.as_deref();
        let selected_room = selected_room_id.and_then(|rid| snap.office.rooms.iter().find(|r| r.id == rid));

        let room_filter_strip = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(self.chip(
                compact,
                "office-filter-room-all",
                "전체 방",
                selected_room_id.is_none(),
                cx,
                |this, _, cx| {
                    let _ = this.facade.dispatch(AppIntent::SelectOfficeRoom(None));
                    cx.notify();
                },
            ))
            .children(snap.office.rooms.iter().map(|room| {
                let active = selected_room_id == Some(room.id.as_str());
                let rid = room.id.clone();
                self.chip(
                    compact,
                    format!("office-filter-room-{}", room.id),
                    &room.name,
                    active,
                    cx,
                    move |this, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::SelectOfficeRoom(Some(rid.clone())));
                        cx.notify();
                    },
                )
            }));

        let selected_room_skills_bar = selected_room.map(|room| {
            div()
                .w_full()
                .min_w_0()
                .px_3()
                .py_2()
                .rounded(px(RADIUS_INPUT_MD))
                .border_1()
                .border_color(t.border_subtle)
                .bg(t.surface_panel)
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.text_secondary).child("소속 스킬"),
                )
                .when(room.skill_ids.is_empty(), |row| {
                    row.child(div().text_xs().text_color(t.text_muted).child("배정된 스킬이 없습니다."))
                })
                .children(room.skill_ids.iter().map(|skill| {
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded(px(RADIUS_PILL))
                        .bg(t.surface_strong)
                        .text_xs()
                        .text_color(t.text_primary)
                        .child(skill.clone())
                }))
        });

        let filters = [
            OfficeTaskFilter::InProgress,
            OfficeTaskFilter::AwaitingReview,
            OfficeTaskFilter::OnHold,
            OfficeTaskFilter::Done,
            OfficeTaskFilter::All,
        ];
        let status_filter_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().flex().flex_wrap().items_center().gap_1p5().children(filters.into_iter().map(|filter| {
                let active = snap.office_task_filter == filter;
                self.chip(
                    compact,
                    format!("office-task-filter-{filter:?}"),
                    filter_button_label(filter),
                    active,
                    cx,
                    move |this, _, cx| {
                        let _ = this.facade.dispatch(AppIntent::SetOfficeTaskFilter(filter));
                        cx.notify();
                    },
                )
            })))
            .when(can_manage, |row| {
                let default_rid =
                    selected_room_id.map(str::to_string).or_else(|| snap.office.rooms.first().map(|r| r.id.clone()));
                row.child(self.office_icon_btn(
                    compact,
                    "office-new-task-toggle",
                    LucideIcon::Plus,
                    "새 업무",
                    false,
                    cx,
                    move |this, window, cx| {
                        this.office_ui.show_task_creator = !this.office_ui.show_task_creator;
                        this.office_ui.task_form_error = None;
                        if this.office_ui.show_task_creator {
                            this.office_ui.task_room_id = default_rid.clone();
                            window.focus(&this.office_ui.task_title_input.read(cx).focus_handle(cx), cx);
                        }
                        cx.notify();
                    },
                ))
            });

        let task_creator = (can_manage && self.office_ui.show_task_creator).then(|| {
            let current_task_room = self
                .office_ui
                .task_room_id
                .as_deref()
                .or(selected_room_id)
                .or_else(|| snap.office.rooms.first().map(|r| r.id.as_str()));
            div()
                .id("office-task-creator")
                .w_full()
                .min_w_0()
                .p_4()
                .rounded(px(RADIUS_CARD_LG))
                .border_1()
                .border_color(t.border_focus)
                .bg(t.surface_elevated)
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child("새 업무 추가"))
                .child(div().flex().flex_wrap().items_center().gap_1p5().children(snap.office.rooms.iter().map(
                    |room| {
                        let active = current_task_room == Some(room.id.as_str());
                        let rid = room.id.clone();
                        self.chip(
                            compact,
                            format!("office-task-room-{}", room.id),
                            &room.name,
                            active,
                            cx,
                            move |this, _, cx| {
                                this.office_ui.task_room_id = Some(rid.clone());
                                cx.notify();
                            },
                        )
                    },
                )))
                .child(self.field(&self.office_ui.task_title_input, window, cx))
                .child(self.field(&self.office_ui.task_summary_input, window, cx))
                .when_some(self.office_ui.task_form_error.clone(), |d, err| {
                    d.child(div().text_xs().text_color(t.text_danger).child(err))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(self.btn_primary(
                            compact,
                            "office-task-submit",
                            "업무 추가",
                            cx,
                            |this, window, cx| {
                                this.submit_office_task(window, cx);
                            },
                        ))
                        .child(self.btn_secondary(compact, "office-task-cancel", "취소", cx, |this, _, cx| {
                            this.office_ui.show_task_creator = false;
                            this.office_ui.task_form_error = None;
                            cx.notify();
                        })),
                )
        });

        let filtered_tasks: Vec<&OfficeTaskWire> = snap
            .office
            .tasks
            .iter()
            .filter(|task| {
                let room_ok = selected_room_id.is_none_or(|rid| task.room_id == rid);
                room_ok && snap.office_task_filter.matches(task.status)
            })
            .collect();

        let tasks_section = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .when(filtered_tasks.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded(px(RADIUS_CARD_LG))
                        .border_1()
                        .border_color(t.border_subtle)
                        .bg(t.surface_panel)
                        .text_sm()
                        .text_color(t.text_muted)
                        .child("선택한 조건에 해당하는 업무가 없습니다."),
                )
            })
            .children(
                filtered_tasks
                    .into_iter()
                    .map(|task| self.office_task_card(compact, can_manage, snap, task, window, cx)),
            );

        let live_feed_section = self.office_live_feed_section(snap);

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(room_filter_strip)
            .when_some(selected_room_skills_bar, |d, bar| d.child(bar))
            .child(status_filter_row)
            .when_some(task_creator, |d, form| d.child(form))
            .child(tasks_section)
            .child(live_feed_section)
            .into_any_element()
    }

    fn office_task_card(
        &self,
        compact: bool,
        can_manage: bool,
        snap: &AppSnapshot,
        task: &OfficeTaskWire,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let room_name = snap
            .office
            .rooms
            .iter()
            .find(|r| r.id == task.room_id)
            .map(|r| r.name.as_str())
            .unwrap_or(task.room_id.as_str());
        let status_dot = match task.status {
            OfficeTaskStatus::InProgress => t.status_info,
            OfficeTaskStatus::AwaitingReview => t.status_warn,
            OfficeTaskStatus::OnHold => t.text_muted,
            OfficeTaskStatus::Done => t.status_ok,
        };
        let done_count = task.subtasks.iter().filter(|s| s.done).count();
        let total_count = task.subtasks.len();
        let is_expanded = self.office_ui.expanded_task_cards.contains(&task.id);
        let tid_card_toggle = task.id.clone();
        let tid_btn_toggle = task.id.clone();

        div()
            .id(SharedString::from(format!("office-task-card-{}", task.id)))
            .w_full()
            .min_w_0()
            .p_4()
            .rounded(px(RADIUS_CARD_XL))
            .border_1()
            .border_color(if task.status == OfficeTaskStatus::AwaitingReview { t.status_warn } else { t.border_strong })
            .bg(t.surface_elevated)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .id(SharedString::from(format!("office-task-header-{}", task.id)))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.office_ui.expanded_task_cards.remove(&tid_card_toggle) {
                            this.office_ui.expanded_task_cards.insert(tid_card_toggle.clone());
                        }
                        cx.notify();
                    }))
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
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(task.title.clone()),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(task_status_label(task.status)),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .bg(t.surface_panel)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(room_name.to_string()),
                            )
                            .when(total_count > 0, |row| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .bg(t.surface_panel)
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child(format!("{done_count}/{total_count}")),
                                )
                            }),
                    )
                    .child(self.office_icon_btn(
                        compact,
                        format!("office-task-toggle-{}", task.id),
                        if is_expanded { LucideIcon::ChevronUp } else { LucideIcon::ChevronDown },
                        if is_expanded { "접기" } else { "펼치기" },
                        false,
                        cx,
                        move |this, _, cx| {
                            if !this.office_ui.expanded_task_cards.remove(&tid_btn_toggle) {
                                this.office_ui.expanded_task_cards.insert(tid_btn_toggle.clone());
                            }
                            cx.notify();
                        },
                    )),
            )
            .when(is_expanded, |card| {
                card.child(self.office_task_card_details(compact, can_manage, task, window, cx))
            })
            .into_any_element()
    }

    /// Collapsible detail body for a single task card in `업무 현황` (collapsed by default).
    fn office_task_card_details(
        &self,
        compact: bool,
        can_manage: bool,
        task: &OfficeTaskWire,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let done_count = task.subtasks.iter().filter(|s| s.done).count();
        let total_count = task.subtasks.len();
        let progress_ratio = if total_count == 0 { 0.0 } else { done_count as f32 / total_count as f32 };
        let is_adding_subtask = self.office_ui.active_subtask_task_id.as_deref() == Some(task.id.as_str());
        let task_id_for_add = task.id.clone();
        let status_actions = [
            OfficeTaskStatus::InProgress,
            OfficeTaskStatus::AwaitingReview,
            OfficeTaskStatus::OnHold,
            OfficeTaskStatus::Done,
        ];

        div()
            .w_full()
            .min_w_0()
            .pt_2()
            .border_t_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_col()
            .gap_3()
            .when(can_manage, |col| {
                col.child(div().flex().flex_wrap().items_center().gap_1().children(status_actions.into_iter().map(
                    |st| {
                        let active = task.status == st;
                        let tid = task.id.clone();
                        self.chip(
                            compact,
                            format!("office-task-status-{}-{st:?}", task.id),
                            task_status_label(st),
                            active,
                            cx,
                            move |this, _, cx| {
                                this.dispatch_office_intent(
                                    AppIntent::UpdateOfficeTaskStatus { task_id: tid.clone(), status: st },
                                    Some("업무 상태를 변경했습니다"),
                                    cx,
                                );
                            },
                        )
                    },
                )))
            })
            .when(!task.summary.trim().is_empty(), |col| {
                let (summary_preview, summary_truncated) =
                    crate::preview_two_lines(&task.summary, if compact { 38 } else { 76 });
                let summary_expanded = self.office_ui.expanded_task_summaries.contains(&task.id);
                let summary_display = if summary_truncated && !summary_expanded {
                    summary_preview
                } else {
                    task.summary.trim_end().to_string()
                };
                let tid_summary = task.id.clone();
                col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(crate::render_multiline_text(&summary_display, t.text_secondary))
                        .when(summary_truncated, |d| {
                            d.child(div().flex().items_center().child(self.expand_collapse_toggle(
                                compact,
                                format!("office-task-summary-toggle-{}", task.id),
                                summary_expanded,
                                cx,
                                move |this, _, cx| {
                                    if !this.office_ui.expanded_task_summaries.remove(&tid_summary) {
                                        this.office_ui.expanded_task_summaries.insert(tid_summary.clone());
                                    }
                                    cx.notify();
                                },
                            )))
                        }),
                )
            })
            .when(!task.artifact_ids.is_empty(), |col| {
                col.child(div().flex().flex_wrap().items_center().gap_1p5().children(task.artifact_ids.iter().map(
                    |art| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_0p5()
                            .rounded(px(RADIUS_PILL))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_panel)
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child(lucide_icon(LucideIcon::FileText, 12.0, t.text_accent))
                            .child(art.clone())
                    },
                )))
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child(format!("하위 작업 {done_count}/{total_count} 완료"))
                            .child(format!("{}%", (progress_ratio * 100.0).round() as u8)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("office-task-progress-{}", task.id)))
                            .w_full()
                            .h(px(7.))
                            .rounded_full()
                            .bg(t.surface_strong)
                            .overflow_hidden()
                            .child(div().h_full().w(relative(progress_ratio)).rounded_full().bg(t.accent_primary)),
                    ),
            )
            .child(div().w_full().min_w_0().flex().flex_col().gap_1p5().children(task.subtasks.iter().map(|sub| {
                let tid_toggle = task.id.clone();
                let sid_toggle = sub.id.clone();
                let next_done = !sub.done;
                let tid_btn = task.id.clone();
                let sid_btn = sub.id.clone();
                let tid_del = task.id.clone();
                let sid_del = sub.id.clone();
                let time_str = format_hhmm(sub.updated_at);
                div()
                    .id(SharedString::from(format!("office-subtask-{}", sub.id)))
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_panel)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .id(SharedString::from(format!("office-subtask-check-{}", sub.id)))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(compact, |d| d.w(px(28.)).h(px(28.)))
                                    .when(can_manage, |d| {
                                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                            this.dispatch_office_intent(
                                                AppIntent::ToggleOfficeSubtask {
                                                    task_id: tid_toggle.clone(),
                                                    subtask_id: sid_toggle.clone(),
                                                    done: next_done,
                                                },
                                                None,
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(lucide_icon(
                                        if sub.done { LucideIcon::CheckCircle } else { LucideIcon::Circle },
                                        16.0,
                                        if sub.done { t.status_ok } else { t.text_muted },
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(if sub.done { t.text_muted } else { t.text_primary })
                                    .when(sub.done, |d| d.line_through())
                                    .child(sub.title.clone()),
                            ),
                    )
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
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .when(!sub.assignee.trim().is_empty(), |row| {
                                        row.child(
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded(px(RADIUS_PILL))
                                                .bg(t.surface_strong)
                                                .text_xs()
                                                .text_color(t.text_secondary)
                                                .child(sub.assignee.clone()),
                                        )
                                    })
                                    .child(div().text_xs().text_color(t.text_muted).child(time_str)),
                            )
                            .when(can_manage, |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(self.office_icon_btn(
                                            compact,
                                            format!("office-subtask-act-{}", sub.id),
                                            if sub.done { LucideIcon::RotateCcw } else { LucideIcon::CheckCircle },
                                            if sub.done { "되돌리기" } else { "확인" },
                                            false,
                                            cx,
                                            move |this, _, cx| {
                                                this.dispatch_office_intent(
                                                    AppIntent::ToggleOfficeSubtask {
                                                        task_id: tid_btn.clone(),
                                                        subtask_id: sid_btn.clone(),
                                                        done: next_done,
                                                    },
                                                    None,
                                                    cx,
                                                );
                                            },
                                        ))
                                        .child(self.office_icon_btn(
                                            compact,
                                            format!("office-subtask-del-{}", sub.id),
                                            LucideIcon::Trash2,
                                            "삭제",
                                            true,
                                            cx,
                                            move |this, _, cx| {
                                                this.dispatch_office_intent(
                                                    AppIntent::DeleteOfficeSubtask {
                                                        task_id: tid_del.clone(),
                                                        subtask_id: sid_del.clone(),
                                                    },
                                                    Some("하위 작업을 삭제했습니다"),
                                                    cx,
                                                );
                                            },
                                        )),
                                )
                            }),
                    )
            })))
            .when(can_manage, |col| {
                if is_adding_subtask {
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w(px(180.)).child(self.field(
                                &self.office_ui.subtask_title_input,
                                window,
                                cx,
                            )))
                            .child(self.btn_primary(
                                compact,
                                format!("office-subtask-submit-{}", task.id),
                                "추가",
                                cx,
                                |this, window, cx| this.submit_active_subtask(window, cx),
                            ))
                            .child(self.btn_secondary(
                                compact,
                                format!("office-subtask-cancel-{}", task.id),
                                "취소",
                                cx,
                                |this, _, cx| {
                                    this.office_ui.active_subtask_task_id = None;
                                    cx.notify();
                                },
                            )),
                    )
                } else {
                    col.child(div().flex().items_center().child(self.office_icon_btn(
                        compact,
                        format!("office-subtask-open-{}", task.id),
                        LucideIcon::Plus,
                        "하위 작업 추가",
                        false,
                        cx,
                        move |this, window, cx| {
                            this.office_ui.active_subtask_task_id = Some(task_id_for_add.clone());
                            this.office_ui.subtask_title_input.update(cx, |inp, cx| inp.set_text("", window, cx));
                            window.focus(&this.office_ui.subtask_title_input.read(cx).focus_handle(cx), cx);
                            cx.notify();
                        },
                    )))
                }
            })
            .into_any_element()
    }

    fn office_live_feed_section(&self, snap: &AppSnapshot) -> AnyElement {
        let t = self.theme;
        div()
            .id("office-live-feed")
            .w_full()
            .min_w_0()
            .p_4()
            .rounded(px(RADIUS_CARD_XL))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_elevated)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(lucide_icon(LucideIcon::Activity, 16.0, t.text_accent))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_primary)
                            .child("live.feed — 오늘의 기록"),
                    ),
            )
            .when(!snap.office.rooms.is_empty(), |col| {
                col.child(div().w_full().min_w_0().flex().flex_wrap().gap_2().children(snap.office.rooms.iter().map(
                    |room| {
                        let bubble = if room.status_bubble.trim().is_empty() {
                            "대기 중"
                        } else {
                            room.status_bubble.as_str()
                        };
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .p_2p5()
                            .rounded(px(RADIUS_INPUT_MD))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_panel)
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(avatars::pixel_room_avatar(&room.avatar_key, room.status, 32.0, &t))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child(room.name.clone()),
                                            )
                                            .when(room.pending_review_count > 0, |r| {
                                                r.child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(t.text_warn)
                                                        .child(format!("확인 {}", room.pending_review_count)),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_secondary)
                                            .truncate()
                                            .child(bubble.to_string()),
                                    ),
                            )
                    },
                )))
            })
            .when(snap.office.feed.is_empty(), |col| {
                col.child(div().text_xs().text_color(t.text_muted).child("아직 기록된 활동이 없습니다."))
            })
            .children(snap.office.feed.iter().map(|entry| {
                let dot = match entry.level.as_str() {
                    "warn" => t.status_warn,
                    "error" => t.status_danger,
                    "ok" => t.status_ok,
                    _ => t.status_info,
                };
                div()
                    .w_full()
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .rounded(px(RADIUS_INPUT_MD))
                    .bg(t.surface_panel)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().size_1p5().flex_none().rounded_full().bg(dot))
                    .child(div().text_xs().text_color(t.text_muted).child(format_hhmm(entry.at)))
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded(px(RADIUS_PILL))
                            .bg(t.surface_strong)
                            .text_xs()
                            .text_color(t.text_secondary)
                            .child(entry.room_name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_primary)
                            .child(entry.actor.clone()),
                    )
                    .child(div().flex_1().min_w_0().text_xs().text_color(t.text_secondary).child(entry.message.clone()))
            }))
            .into_any_element()
    }

    // ------------------------------------------------------------ Tab 3: 정기 업무

    fn office_schedules_tab(
        &self,
        compact: bool,
        can_manage: bool,
        snap: &AppSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;

        let safety_banner = div()
            .id("office-schedule-safety-banner")
            .w_full()
            .min_w_0()
            .p_4()
            .rounded(px(RADIUS_CARD_LG))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_panel)
            .flex()
            .items_start()
            .gap_2()
            .child(lucide_icon(LucideIcon::Clock, 16.0, t.text_accent))
            .child(
                div().flex_1().min_w_0().text_sm().text_color(t.text_secondary).child(
                    "등록된 정기 업무는 예약 시각에 초안·임시저장까지 자동 준비한 뒤 확인 대기 상태로 멈춥니다. 최종 외부 발행과 비밀번호 입력은 자동 실행되지 않습니다.",
                ),
            );

        let toolbar = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(format!("정기 업무 ({})", snap.office.schedules.len())),
            )
            .when(can_manage, |row| {
                let default_rid =
                    snap.selected_office_room_id.clone().or_else(|| snap.office.rooms.first().map(|r| r.id.clone()));
                row.child(self.office_icon_btn(
                    compact,
                    "office-add-schedule-btn",
                    LucideIcon::Plus,
                    "새 정기 업무",
                    false,
                    cx,
                    move |this, window, cx| this.open_new_schedule_editor(default_rid.clone(), window, cx),
                ))
            });

        let list = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .when(snap.office.schedules.is_empty(), |col| {
                col.child(
                    div()
                        .w_full()
                        .p_4()
                        .rounded(px(RADIUS_CARD_LG))
                        .border_1()
                        .border_color(t.border_subtle)
                        .bg(t.surface_panel)
                        .text_sm()
                        .text_color(t.text_muted)
                        .child("등록된 정기 업무가 없습니다."),
                )
            })
            .children(
                snap.office
                    .schedules
                    .iter()
                    .map(|sched| self.office_schedule_card(compact, can_manage, snap, sched, cx)),
            );

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(safety_banner)
            .child(toolbar)
            .child(list)
            .into_any_element()
    }

    pub(crate) fn office_schedule_editor_modal(
        &self,
        compact: bool,
        snap: &AppSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let is_editing = self.office_ui.editing_schedule_id.is_some();
        let current_room = self
            .office_ui
            .schedule_room_id
            .as_deref()
            .or(snap.selected_office_room_id.as_deref())
            .or_else(|| snap.office.rooms.first().map(|r| r.id.as_str()));
        let current_cron = self.office_ui.schedule_cron_input.read(cx).text().trim().to_string();

        let header = div()
            .flex_none()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(t.border_subtle)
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
                                &self.office_ui.schedule_avatar_key,
                                false,
                                false,
                                30.0,
                                &t,
                            ))
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_primary).child(
                                if is_editing {
                                    "소속 직원 · 하위 작업 설정"
                                } else {
                                    "새 직원(업무) 등록"
                                },
                            )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .when_some(self.office_ui.editing_schedule_id.clone(), |btns, sid| {
                        let sid_run = sid.clone();
                        let sched_for_copy = snap.office.schedules.iter().find(|s| s.id == sid).cloned();
                        let sid_del = sid;
                        btns.child(self.office_icon_btn(
                            compact,
                            "office-sched-editor-run",
                            LucideIcon::Play,
                            "지금 실행",
                            false,
                            cx,
                            move |this, _, cx| {
                                this.dispatch_office_intent(
                                    AppIntent::RunOfficeScheduleNow { schedule_id: sid_run.clone() },
                                    Some("직원 업무 즉시 실행을 요청했습니다"),
                                    cx,
                                );
                            },
                        ))
                        .when_some(sched_for_copy, |btns, sched_copy| {
                            btns.child(self.office_icon_btn(
                                compact,
                                "office-sched-editor-copy",
                                LucideIcon::Copy,
                                "복사",
                                false,
                                cx,
                                move |this, _, cx| {
                                    this.duplicate_office_schedule(&sched_copy, cx);
                                },
                            ))
                        })
                        .child(self.office_icon_btn(
                            compact,
                            "office-sched-editor-del",
                            LucideIcon::Trash2,
                            "삭제",
                            true,
                            cx,
                            move |this, _, cx| {
                                if this.dispatch_office_intent(
                                    AppIntent::DeleteOfficeSchedule { schedule_id: sid_del.clone() },
                                    Some("직원을 삭제했습니다"),
                                    cx,
                                ) {
                                    this.office_ui.show_schedule_editor = false;
                                    this.office_ui.editing_schedule_id = None;
                                    this.office_ui.schedule_subtasks.clear();
                                    this.open_subtask_assignee_select = None;
                                    cx.notify();
                                }
                            },
                        ))
                    })
                    .child(self.btn_secondary(compact, "office-schedule-close-x", "닫기", cx, |this, _, cx| {
                        this.office_ui.show_schedule_editor = false;
                        this.office_ui.editing_schedule_id = None;
                        this.office_ui.schedule_form_error = None;
                        this.open_subtask_assignee_select = None;
                        cx.notify();
                    })),
            );

        let body = div()
            .id("office-schedule-editor")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.avatar_picker(
                SubtaskEditorTarget::OfficeSchedule,
                &self.office_ui.schedule_avatar_key,
                "office-sched-avatar",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(t.text_secondary).child("소속 팀(방)"))
                    .child(div().flex().flex_wrap().gap_1p5().children(snap.office.rooms.iter().map(|room| {
                        let active = current_room == Some(room.id.as_str());
                        let rid = room.id.clone();
                        self.chip(
                            compact,
                            format!("office-sched-room-{}", room.id),
                            &room.name,
                            active,
                            cx,
                            move |this, _, cx| {
                                this.office_ui.schedule_room_id = Some(rid.clone());
                                cx.notify();
                            },
                        )
                    }))),
            )
            .child(self.field(&self.office_ui.schedule_name_input, window, cx))
            .child(self.subtask_list_editor(
                SubtaskEditorTarget::OfficeSchedule,
                &self.office_ui.schedule_subtasks,
                "office-sched-subtasks",
                compact,
                window,
                cx,
            ))
            .child(self.multiline_field(
                "office-schedule-prompt-scroll",
                &self.office_ui.schedule_prompt_input,
                window,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(t.text_secondary).child("대표 스킬"))
                    .child(div().flex().flex_wrap().gap_1p5().children(REPRESENTATIVE_SKILL_OPTIONS.iter().map(
                        |&(label, opt)| {
                            let active = self.office_ui.schedule_representative_skill.as_deref() == opt;
                            let opt_owned = opt.map(str::to_string);
                            self.chip(
                                compact,
                                format!("office-sched-skill-{label}"),
                                label,
                                active,
                                cx,
                                move |this, _, cx| {
                                    this.office_ui.schedule_representative_skill = opt_owned.clone();
                                    cx.notify();
                                },
                            )
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(t.text_secondary).child("실행 방식"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .child(self.chip(
                                compact,
                                "office-sched-mode-ondemand",
                                "수시 호출용",
                                !self.office_ui.schedule_enabled,
                                cx,
                                |this, _, cx| {
                                    this.office_ui.schedule_enabled = false;
                                    cx.notify();
                                },
                            ))
                            .child(self.chip(
                                compact,
                                "office-sched-mode-scheduled",
                                "정기 스케줄용",
                                self.office_ui.schedule_enabled,
                                cx,
                                |this, _, cx| {
                                    this.office_ui.schedule_enabled = true;
                                    cx.notify();
                                },
                            )),
                    ),
            )
            .when(self.office_ui.schedule_enabled, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(div().text_xs().text_color(t.text_secondary).child("실행 주기 (Cron · 로컬 시간 기준)"))
                        .child(div().flex().flex_wrap().gap_1p5().children(CRON_PRESETS.iter().map(
                            |&(label, expr)| {
                                let active = current_cron == expr;
                                let expr_owned = expr.to_string();
                                self.chip(
                                    compact,
                                    format!("office-cron-preset-{label}"),
                                    label,
                                    active,
                                    cx,
                                    move |this, window, cx| {
                                        this.office_ui
                                            .schedule_cron_input
                                            .update(cx, |inp, cx| inp.set_text(&expr_owned, window, cx));
                                        cx.notify();
                                    },
                                )
                            },
                        )))
                        .child(self.field(&self.office_ui.schedule_cron_input, window, cx)),
                )
            })
            .child(div().flex().items_center().gap_2().child(self.chip(
                compact,
                "office-sched-favorite-toggle",
                if self.office_ui.schedule_favorite {
                    "자주 쓰는 직원 (고정)"
                } else {
                    "자주 쓰는 직원 등록"
                },
                self.office_ui.schedule_favorite,
                cx,
                |this, _, cx| {
                    this.office_ui.schedule_favorite = !this.office_ui.schedule_favorite;
                    cx.notify();
                },
            )))
            );

        let footer = div()
            .flex_none()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(t.border_subtle)
            .flex()
            .flex_col()
            .gap_2()
            .when_some(self.office_ui.schedule_form_error.clone(), |d, err| {
                d.child(div().text_xs().text_color(t.text_danger).child(err))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(self.btn_secondary(compact, "office-schedule-cancel", "취소", cx, |this, _, cx| {
                        this.office_ui.show_schedule_editor = false;
                        this.office_ui.editing_schedule_id = None;
                        this.office_ui.schedule_form_error = None;
                        this.open_subtask_assignee_select = None;
                        cx.notify();
                    }))
                    .child(self.btn_primary(compact, "office-schedule-save", "저장", cx, |this, window, cx| {
                        this.submit_office_schedule(window, cx);
                    })),
            );

        deferred(
            div()
                .id("office-schedule-editor-backdrop")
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
                        .id("office-schedule-editor-modal")
                        .w_full()
                        .max_w(px(700.))
                        .h(relative(0.88))
                        .max_h(relative(0.9))
                        .rounded(px(RADIUS_CARD_XL))
                        .border_1()
                        .border_color(t.border_strong)
                        .bg(t.surface_elevated)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .child(header)
                        .child(body)
                        .child(footer),
                ),
        )
        .with_priority(35)
        .into_any_element()
    }

    fn office_schedule_card(
        &self,
        compact: bool,
        can_manage: bool,
        snap: &AppSnapshot,
        sched: &OfficeScheduleWire,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let room_name = snap
            .office
            .rooms
            .iter()
            .find(|r| r.id == sched.room_id)
            .map(|r| r.name.as_str())
            .unwrap_or(sched.room_id.as_str());
        let is_favorite = sched.favorite;
        let sched_fav = sched.clone();
        let sched_toggle = sched.clone();
        let sched_edit = sched.clone();
        let sched_run_id = sched.id.clone();
        let sched_del_id = sched.id.clone();
        let sched_del_confirm = sched.id.clone();
        let confirming_del = self.pending_confirm == Some(ConfirmAction::DeleteOfficeSchedule(sched.id.clone()));
        let (prompt_preview, prompt_truncated) = crate::preview_two_lines(&sched.prompt, if compact { 38 } else { 76 });
        let prompt_expanded = self.office_ui.expanded_schedule_prompts.contains(&sched.id);
        let prompt_display =
            if prompt_truncated && !prompt_expanded { prompt_preview } else { sched.prompt.trim_end().to_string() };
        let sid_prompt = sched.id.clone();

        div()
            .id(SharedString::from(format!("office-schedule-card-{}", sched.id)))
            .w_full()
            .min_w_0()
            .p_4()
            .rounded(px(RADIUS_CARD_XL))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface_elevated)
            .flex()
            .flex_col()
            .gap_2p5()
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
                            .child(avatars::pixel_employee_avatar(&sched.avatar_key, sched.is_running, false, 28.0, &t))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(sched.name.clone()),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(room_name.to_string()),
                            )
                            .when_some(sched.representative_skill.clone(), |row, skill| {
                                row.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(px(RADIUS_PILL))
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .bg(t.surface_panel)
                                        .text_xs()
                                        .text_color(t.text_accent)
                                        .child(skill),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if sched.enabled { t.status_ok } else { t.text_muted })
                            .child(if sched.enabled { "정기 실행" } else { "수시 호출" }),
                    ),
            )
            .when(sched.is_running, |card| {
                let done = sched.completed_steps;
                let total = sched.total_steps.max(sched.subtasks.len() as u32).max(1);
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when_some(sched.active_step_title.clone(), |c, step_title| {
                            c.child(div().text_xs().text_color(t.text_accent).child(format!("진행 중: {step_title}")))
                        })
                        .child(render_progress_gauge(done, total, &t)),
                )
            })
            .when(!sched.subtasks.is_empty(), |card| {
                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .child(format!("순차 하위 작업 ({}단계)", sched.subtasks.len())),
                        )
                        .children(sched.subtasks.iter().enumerate().map(|(i, sub)| {
                            div().text_xs().text_color(t.text_primary).child(format!("{}. {}", i + 1, sub.title))
                        })),
                )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(crate::render_multiline_text(&prompt_display, t.text_secondary))
                    .when(prompt_truncated, |d| {
                        d.child(div().flex().items_center().child(self.expand_collapse_toggle(
                            compact,
                            format!("office-sched-prompt-toggle-{}", sched.id),
                            prompt_expanded,
                            cx,
                            move |this, _, cx| {
                                if !this.office_ui.expanded_schedule_prompts.remove(&sid_prompt) {
                                    this.office_ui.expanded_schedule_prompts.insert(sid_prompt.clone());
                                }
                                cx.notify();
                            },
                        )))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(lucide_icon(LucideIcon::Clock, 12.0, t.text_muted))
                            .child(sched.cron_expr.clone()),
                    )
                    .child(format!("다음 실행: {}", format_schedule_time(sched.next_run_at)))
                    .child(format!("최근 실행: {}", format_schedule_time(sched.last_run_at)))
                    .when_some(sched.last_status.clone(), |row, st| row.child(format!("최근 결과: {st}")))
                    .when(sched.is_running, |row| {
                        let step_label = sched.active_step_title.as_deref().unwrap_or("실행 중");
                        row.child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_accent)
                                .child(format!("작업 중: {step_label}")),
                        )
                    })
                    .when_some(sched.eval_summary.clone(), |row, sum| {
                        let flag = if sum.kill_date_overdue {
                            " · Kill Date 만료"
                        } else if sum.needs_improvement {
                            " · 개선 권장"
                        } else {
                            ""
                        };
                        row.child(
                            div()
                                .text_color(if sum.kill_date_overdue || sum.needs_improvement {
                                    t.text_danger
                                } else {
                                    t.text_secondary
                                })
                                .child(format!(
                                    "성공률 {}% · Revert {}% ({}회){}",
                                    sum.success_rate_pct, sum.revert_rate_pct, sum.total_runs, flag
                                )),
                        )
                    }),
            )
            .when(can_manage, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.chip(
                            compact,
                            format!("office-sched-toggle-{}", sched.id),
                            if sched.enabled { "수시로 전환" } else { "정기 활성화" },
                            sched.enabled,
                            cx,
                            move |this, _, cx| {
                                this.dispatch_office_intent(
                                    AppIntent::SaveOfficeSchedule {
                                        schedule_id: Some(sched_toggle.id.clone()),
                                        room_id: sched_toggle.room_id.clone(),
                                        name: sched_toggle.name.clone(),
                                        prompt: sched_toggle.prompt.clone(),
                                        representative_skill: sched_toggle.representative_skill.clone(),
                                        cron_expr: sched_toggle.cron_expr.clone(),
                                        enabled: !sched_toggle.enabled,
                                        avatar_key: Some(sched_toggle.avatar_key.clone()),
                                        subtasks: sched_toggle.subtasks.clone(),
                                        favorite: Some(sched_toggle.favorite),
                                    },
                                    Some(if sched_toggle.enabled {
                                        "수시 호출 전용으로 전환했습니다"
                                    } else {
                                        "정기 실행을 활성화했습니다"
                                    }),
                                    cx,
                                );
                            },
                        ))
                        .child(self.chip(
                            compact,
                            format!("office-sched-fav-{}", sched.id),
                            if is_favorite { "자주 쓰는 직원 (고정)" } else { "자주 쓰는 직원 등록" },
                            is_favorite,
                            cx,
                            move |this, _, cx| {
                                let next_fav = !is_favorite;
                                this.dispatch_office_intent(
                                    AppIntent::SaveOfficeSchedule {
                                        schedule_id: Some(sched_fav.id.clone()),
                                        room_id: sched_fav.room_id.clone(),
                                        name: sched_fav.name.clone(),
                                        prompt: sched_fav.prompt.clone(),
                                        representative_skill: sched_fav.representative_skill.clone(),
                                        cron_expr: sched_fav.cron_expr.clone(),
                                        enabled: sched_fav.enabled,
                                        avatar_key: Some(sched_fav.avatar_key.clone()),
                                        subtasks: sched_fav.subtasks.clone(),
                                        favorite: Some(next_fav),
                                    },
                                    Some(if next_fav {
                                        "자주 쓰는 직원에 등록했습니다"
                                    } else {
                                        "자주 쓰는 직원에서 해제했습니다"
                                    }),
                                    cx,
                                );
                            },
                        ))
                        .child(self.office_icon_btn(
                            compact,
                            format!("office-sched-run-{}", sched.id),
                            LucideIcon::Play,
                            "지금 실행",
                            false,
                            cx,
                            move |this, _, cx| {
                                this.dispatch_office_intent(
                                    AppIntent::RunOfficeScheduleNow { schedule_id: sched_run_id.clone() },
                                    Some("직원 업무 즉시 실행을 요청했습니다"),
                                    cx,
                                );
                            },
                        ))
                        .child({
                            let sched_eval_id = sched.id.clone();
                            self.office_icon_btn(
                                compact,
                                format!("office-sched-improve-{}", sched.id),
                                LucideIcon::Sliders,
                                "개선안",
                                false,
                                cx,
                                move |this, _, cx| {
                                    this.dispatch_office_intent(
                                        AppIntent::ProposeEmployeeImprovement { schedule_id: sched_eval_id.clone() },
                                        Some("직원 실행 이력 기반 절차 개선안을 생성했습니다"),
                                        cx,
                                    );
                                },
                            )
                        })
                        .child({
                            let sched_copy = sched.clone();
                            self.office_icon_btn(
                                compact,
                                format!("office-sched-copy-{}", sched.id),
                                LucideIcon::Copy,
                                "복사",
                                false,
                                cx,
                                move |this, _, cx| this.duplicate_office_schedule(&sched_copy, cx),
                            )
                        })
                        .child(self.office_icon_btn(
                            compact,
                            format!("office-sched-edit-{}", sched.id),
                            LucideIcon::Edit3,
                            "편집",
                            false,
                            cx,
                            move |this, window, cx| this.open_edit_schedule_editor(&sched_edit, window, cx),
                        ))
                        .child(if confirming_del {
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(self.office_icon_btn(
                                    compact,
                                    format!("office-sched-del-ok-{sched_del_id}"),
                                    LucideIcon::Trash2,
                                    "정말 삭제",
                                    true,
                                    cx,
                                    move |this, _, cx| {
                                        this.pending_confirm = None;
                                        this.dispatch_office_intent(
                                            AppIntent::DeleteOfficeSchedule { schedule_id: sched_del_confirm.clone() },
                                            Some("직원(업무)을 삭제했습니다"),
                                            cx,
                                        );
                                    },
                                ))
                                .child(self.btn_secondary(
                                    compact,
                                    format!("office-sched-del-cancel-{sched_del_id}"),
                                    "취소",
                                    cx,
                                    |this, _, cx| {
                                        this.pending_confirm = None;
                                        cx.notify();
                                    },
                                ))
                                .into_any_element()
                        } else {
                            self.office_icon_btn(
                                compact,
                                format!("office-sched-del-{sched_del_id}"),
                                LucideIcon::Trash2,
                                "삭제",
                                true,
                                cx,
                                move |this, _, cx| {
                                    this.pending_confirm =
                                        Some(ConfirmAction::DeleteOfficeSchedule(sched_del_id.clone()));
                                    cx.notify();
                                },
                            )
                            .into_any_element()
                        }),
                )
            })
            .into_any_element()
    }
}
