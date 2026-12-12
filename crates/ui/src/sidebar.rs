use crate::*;
use crate::helpers::*;
use gpui::{
    AnyElement, Context, Focusable, FontWeight, SharedString, Window, div, px,
};
use crate::icons::{LucideIcon, lucide_icon};
use pao_client::facade::{
    AppIntent, AppSection,
    SessionNotificationBadge,
};

impl ChatApp {
    pub(crate) fn aside_nav(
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
                    .when(snap.syncing_history, |d| {
                        d.child(div().py_2().text_xs().text_color(t.text_muted).child("최신 세션 동기화 중…"))
                    })
                    .when(!snap.syncing_history && filtered.is_empty(), |d| {
                        d.child(div().py_2().text_xs().text_color(t.text_muted).child("표시할 세션이 없습니다."))
                    })
                    .children((!snap.syncing_history).then_some(()).into_iter().flat_map(|_| filtered.iter().rev()).map(
                        |s| {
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
