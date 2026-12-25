use crate::*;
use crate::helpers::*;
use gpui::{
    AnyElement, Context, FontWeight, SharedString, Window, div, px, relative,
};
use pao_client::facade::AppIntent;
use std::path::PathBuf;

impl ChatApp {
    // ------------------------------------------------------------ admin

    pub(crate) fn admin(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let body: AnyElement = match self.admin_tab {
            AdminTab::Devices => self.devices_view(compact, window, cx),
            AdminTab::Providers => self.providers_view(compact, cx),
            AdminTab::Workflows => self.workflows_view(compact, cx),
            AdminTab::Accounts => self.accounts_view(compact, window, cx),
            AdminTab::Integrations => self.integrations_view(compact, window, cx),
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
                    let sid_edit = s.id.clone();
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
                                ))
                                .child(self.btn_secondary(
                                    compact,
                                    format!("edit-skill-{}", s.id),
                                    if s.builtin || IS_REMOTE_IOS { "내용 보기" } else { "편집" },
                                    cx,
                                    move |this, window, cx| {
                                        this.open_skill_editor(sid_edit.clone(), window, cx);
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

    pub(crate) fn devices_view(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
            .child(self.host_policy_section(compact, window, cx))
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

    pub(crate) fn providers_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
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

    pub(crate) fn workflows_view(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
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

    pub(crate) fn stats_view(&self, compact: bool) -> AnyElement {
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

    pub(crate) fn accounts_view(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let raw_query = self.account_search_input.read(cx).text().trim().to_string();
        let query_lc = raw_query.to_lowercase();
        let filtered_accounts: Vec<&AccountInfo> = a
            .accounts
            .iter()
            .flatten()
            .filter(|acc| {
                if query_lc.is_empty() {
                    return true;
                }
                acc.allowed_origins.iter().any(|o| o.to_lowercase().contains(&query_lc))
                    || acc.service.to_lowercase().contains(&query_lc)
                    || acc.alias.to_lowercase().contains(&query_lc)
                    || acc.id.to_lowercase().contains(&query_lc)
                    || acc.purpose.to_lowercase().contains(&query_lc)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(div().text_sm().text_color(t.text_secondary).child(
                "비밀번호는 암호화된 금고(vault.enc, 열쇠는 OS 보안 저장소)에 저장됩니다. AI 에이전트는 비밀번호를 볼 수 없고, \
                 허용된 사이트 주소에서만 Host가 직접 입력합니다. 추가·수정은 PC(Mac·Windows)에서만 됩니다.",
            ))
            .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .overflow_hidden()
                            .px_3()
                            .py_1()
                            .rounded(px(RADIUS_INPUT_MD))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.surface_canvas)
                            .child(self.account_search_input.clone()),
                    )
                    .when(!raw_query.is_empty(), |d| {
                        d.child(self.btn_secondary(compact, "acc-search-clear", "초기화", cx, |this, window, cx| {
                            this.account_search_input.update(cx, |i, cx| i.set_text("", window, cx));
                            cx.notify();
                        }))
                    })
                    .when(!IS_REMOTE_IOS && self.account_form.is_none(), |d| {
                        d.child(self.btn_primary(compact, "acc-new", "+ 계정 추가", cx, |this, _, cx| {
                            this.account_form = Some(AccountForm::new(None, cx));
                            cx.notify();
                        }))
                    }),
            )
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
            .when(!raw_query.is_empty() && filtered_accounts.is_empty(), |d| {
                d.child(
                    div()
                        .py_3()
                        .text_sm()
                        .text_color(t.text_muted)
                        .child(format!("'{raw_query}'에 해당하는 계정이 없습니다.")),
                )
            })
            .children(filtered_accounts.into_iter().map(|acc| {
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

}
