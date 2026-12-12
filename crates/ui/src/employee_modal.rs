use crate::*;
use crate::helpers::*;
use gpui::{
    AnyElement, Context, Focusable, FontWeight,
    MouseButton, SharedString, Window, deferred, div, hsla, px, relative,
};
use crate::icons::{LucideIcon, lucide_icon};
use pao_client::facade::{
    AppIntent, AppSnapshot,
};
use std::collections::HashMap;

impl ChatApp {
    pub(crate) fn subtask_rows_mut(&mut self, target: SubtaskEditorTarget) -> &mut Vec<SubtaskDraftRow> {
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
                                    .when_some(assigned_display.clone(), |d, emp_label| {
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
                                                this.open_subtask_assignee_select = None;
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
                                                this.open_subtask_assignee_select = None;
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
                                            this.open_subtask_assignee_select = None;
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
                        let select_key = format!("{id_prefix}-assignee-{idx}");
                        let is_open = self.open_subtask_assignee_select.as_deref() == Some(select_key.as_str());
                        let current_label = assigned_display.unwrap_or_else(|| "본인 (기본)".to_string());
                        let toggle_key = select_key.clone();
                        let mut select_entries: Vec<(Option<String>, String, bool)> = Vec::with_capacity(assignee_options.len() + 1);
                        select_entries.push((None, "본인 (기본)".to_string(), row.assignee_employee_id.is_none()));
                        for (emp_id, emp_label) in assignee_options {
                            let active = row.assignee_employee_id.as_deref() == Some(emp_id.as_str());
                            select_entries.push((Some(emp_id), emp_label, active));
                        }
                        card.child(
                            div()
                                .flex_none()
                                .w_full()
                                .min_w_0()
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
                                        .id(SharedString::from(format!("{select_key}-trigger")))
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .px_3()
                                        .when(compact, |d| d.min_h(px(TOUCH_TARGET_MIN_COMPACT)).py_2())
                                        .when(!compact, |d| d.min_h(px(34.)).py_1())
                                        .rounded(px(RADIUS_INPUT_MD))
                                        .border_1()
                                        .border_color(if is_open { t.border_focus } else { t.border_strong })
                                        .bg(t.surface_elevated)
                                        .text_sm()
                                        .text_color(t.text_primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.border_color(t.border_focus))
                                        .active(|s| s.opacity(0.78))
                                        .child(div().flex_1().min_w_0().truncate().child(current_label))
                                        .child(lucide_icon(
                                            if is_open { LucideIcon::ChevronUp } else { LucideIcon::ChevronDown },
                                            14.0,
                                            t.text_secondary,
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.open_subtask_assignee_select.as_deref() == Some(toggle_key.as_str()) {
                                                this.open_subtask_assignee_select = None;
                                            } else {
                                                this.open_subtask_assignee_select = Some(toggle_key.clone());
                                            }
                                            cx.notify();
                                        })),
                                )
                                .when(is_open, |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("{select_key}-menu")))
                                            .w_full()
                                            .min_w_0()
                                            .max_h(px(220.))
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
                                            .on_scroll(|_, _, cx| cx.stop_propagation())
                                            .children(select_entries.into_iter().enumerate().map(
                                                |(opt_idx, (opt_emp_id, opt_label, active))| {
                                                    div()
                                                        .id(SharedString::from(format!("{select_key}-opt-{opt_idx}")))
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
                                                        .cursor_pointer()
                                                        .hover(move |s| s.bg(t.surface_strong))
                                                        .child(div().flex_1().min_w_0().truncate().child(opt_label))
                                                        .when(active, |el| {
                                                            el.child(lucide_icon(LucideIcon::CheckCircle, 14.0, t.text_accent))
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if let Some(r) = this.subtask_rows_mut(target).get_mut(idx) {
                                                                r.assignee_employee_id = opt_emp_id.clone();
                                                            }
                                                            this.open_subtask_assignee_select = None;
                                                            cx.notify();
                                                        }))
                                                },
                                            )),
                                    )
                                }),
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

    pub(crate) fn sync_employee_draft_into_hire_modal(&mut self, snap: &AppSnapshot, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(crate) fn open_hire_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.open_subtask_assignee_select = None;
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

    pub(crate) fn submit_hire_employee(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                self.open_subtask_assignee_select = None;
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

    pub(crate) fn hire_employee_modal(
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
                                        this.open_subtask_assignee_select = None;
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
}
