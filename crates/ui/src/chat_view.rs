use crate::*;
use crate::helpers::*;
use gpui::{
    AnimationExt, AnyElement, Context, Focusable, FontWeight,
    MouseButton, SharedString, Window, deferred, div, px, relative,
};
use crate::icons::{LucideIcon, lucide_icon};
use crate::input::{selectable_text, selectable_text_fit};
use pao_client::facade::{
    ActiveSessionVm, AdminResource, AppIntent, AppSection,
    DEFAULT_CHAT_PAGE_SIZE,
    SessionNotificationBadge, UnifiedWorkflowCardVm, agent_display_label, agent_short_label,
};
use pao_client::{Item, TurnMetrics};
use std::collections::HashSet;

impl ChatApp {

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn item(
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

    pub(crate) fn header(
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
    pub(crate) fn unified_workflow_card(&self, compact: bool, wf: &UnifiedWorkflowCardVm, cx: &mut Context<Self>) -> AnyElement {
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
    pub(crate) fn chat(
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

    pub(crate) fn composer(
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

}
