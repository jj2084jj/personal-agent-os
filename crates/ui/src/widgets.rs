use crate::*;
use gpui::{
    AnimationExt, AnyElement, ClipboardItem, Context, FontWeight, Hsla,
    MouseButton, SharedString, Window, deferred, div, px,
};
use crate::icons::{LucideIcon, lucide_icon};
use crate::input::TextInput;
use pao_client::facade::{
    AppIntent, AppSection, InAppAlertVm,
};

impl ChatApp {
    // ------------------------------------------------------------ Coinbase semantic widgets

    pub(crate) fn copy_button(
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
    pub(crate) fn confirm_danger_btn(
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
    pub(crate) fn btn_primary(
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
    pub(crate) fn btn_secondary(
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
    pub(crate) fn btn_danger_outline(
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
    pub(crate) fn select_option(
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
    pub(crate) fn btn_status_pill(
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

    pub(crate) fn chip(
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
    pub(crate) fn select_dropdown<T: Clone + 'static>(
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

    pub(crate) fn offline_banner(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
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

    pub(crate) fn in_app_alert_banner(&self, compact: bool, alert: &InAppAlertVm, cx: &mut Context<Self>) -> AnyElement {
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

    pub(crate) fn toast_banner(&self, msg: &str, cx: &mut Context<Self>) -> AnyElement {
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

    pub(crate) fn read_only_owner_hint(&self) -> impl IntoElement {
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
            .flex_none()
            .w_full()
            .min_w_0()
            .min_h(px(38.))
            .flex()
            .items_center()
            .px_3()
            .py_1()
            .rounded(px(RADIUS_INPUT_MD))
            .when(focused, |d| d.border_2().border_color(t.border_focus))
            .when(!focused, |d| d.border_1().border_color(t.border_strong))
            .bg(t.surface_canvas)
            .text_sm()
            .text_color(t.text_primary)
            .overflow_hidden()
            .child(div().w_full().min_w_0().child(input.clone()))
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
            .flex_none()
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

    pub(crate) fn nav_pills(&self, compact: bool, id: &'static str, badge_count: usize, cx: &mut Context<Self>) -> AnyElement {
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
}
