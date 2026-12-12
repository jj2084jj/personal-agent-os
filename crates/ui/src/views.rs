use crate::*;
use crate::helpers::*;
use gpui::{
    AnyElement, Context, FontWeight, SharedString, Window, div, px,
};
use crate::icons::{LucideIcon, lucide_icon};
use crate::input::selectable_text;
use pao_client::facade::{
    ActiveSessionVm, AppIntent, AppSection, AppSnapshot, MediaViewState, MediaViewVm, SessionMode, agent_display_label,
};

impl ChatApp {
    // ------------------------------------------------------------ S2 Home Dashboard

    pub(crate) fn home_view(&self, compact: bool, snap: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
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

    pub(crate) fn approvals_view(&self, compact: bool, snap: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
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
    pub(crate) fn sync_live_frame(&mut self, mv: &MediaViewVm, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(crate) fn browser_view(&self, compact: bool, snap: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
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


    // ------------------------------------------------------------ artifacts

    pub(crate) fn artifacts(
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


    // ------------------------------------------------------------ onboarding (phone)

    pub(crate) fn onboarding(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
