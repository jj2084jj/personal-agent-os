use crate::*;
use crate::helpers::*;
use gpui::{
    AnyElement, Context, FontWeight, SharedString, Window, div, px,
};
use crate::icons::{LucideIcon, lucide_icon};
use pao_client::facade::{
    AdminResource, AppIntent, AppearanceMode,
};

impl ChatApp {
    // ------------------------------------------------------------ Personal Settings Sheet

    pub(crate) fn settings_view(&self, compact: bool, connected: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let prefs = self.facade.user_preferences().clone();
        let overview = self.facade.overview();
        let admin = self.facade.admin_panel();
        let favorites = self.facade.prompt_favorites();

        let card_box = || {
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .when(compact, |d| d.p_3())
                .when(!compact, |d| d.p_4())
                .rounded(px(RADIUS_CARD_LG))
                .border_1()
                .border_color(t.border_strong)
                .bg(t.surface_elevated)
        };

        // 1. 화면 · 알림
        let appearance_card = {
            let p_notif = prefs.clone();
            card_box()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("1. 화면 · 알림"))
                .child(
                    self.select_dropdown(
                        compact,
                        "pref-theme",
                        "화면 테마",
                        prefs.appearance.label(),
                        [AppearanceMode::System, AppearanceMode::Light, AppearanceMode::Dark]
                            .into_iter()
                            .map(|mode| (mode.label().to_string(), prefs.appearance == mode, mode))
                            .collect(),
                        cx,
                        |this, mode, window, cx| {
                            this.set_appearance(mode, window, cx);
                            this.show_toast(format!("화면 테마: {}", mode.label()), cx);
                        },
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(div().text_sm().text_color(t.text_secondary).child("승인·완료 알림:"))
                        .child(self.chip(
                            compact,
                            "pref-notif-toggle",
                            if prefs.notifications_enabled { "알림 켜짐" } else { "알림 꺼짐" },
                            prefs.notifications_enabled,
                            cx,
                            move |this, _, cx| {
                                let mut next = p_notif.clone();
                                next.notifications_enabled = !next.notifications_enabled;
                                let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(next));
                                cx.notify();
                            },
                        ))
                        .child(self.btn_secondary(
                            compact,
                            "pref-test-notif",
                            "테스트 알림 보내기",
                            cx,
                            |this, _, cx| {
                                native_notifications::send_local_notification(
                                    "PAO 테스트 알림",
                                    "승인 및 작업 완료 알림이 정상 동작합니다.",
                                );
                                this.show_toast("테스트 알림 전송됨", cx);
                            },
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("앱 활성/로컬 알림 한정 (백그라운드 APNs/FCM 미지원)"),
                )
        };

        // Auto 모델 라우팅 설정 (`ORCH-09`, `ORCH-10`)
        let routing_card = {
            let routing_base = prefs.routing_preferences();
            let routing_for_plan = routing_base.clone();
            let routing_for_compact = routing_base.clone();
            let routing_for_threshold = routing_base.clone();
            let routing_for_cross = routing_base.clone();
            let connected_providers: Vec<(String, String)> = self
                .facade
                .connected_providers()
                .into_iter()
                .map(|p| (p.id.clone(), provider_display_name(p).to_string()))
                .collect();
            let priority_snapshot = routing_base.cross_platform_priority.clone();
            let priority_len = priority_snapshot.len();
            let priority_rows: Vec<AnyElement> = if prefs.cross_platform_fallback {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (rank, pid) in priority_snapshot.iter().enumerate() {
                    let pname = connected_providers
                        .iter()
                        .find(|(id, _)| id == pid)
                        .map(|(_, name)| name.clone())
                        .unwrap_or_else(|| pid.clone());
                    let r_remove = routing_base.clone();
                    let r_up = routing_base.clone();
                    let r_down = routing_base.clone();
                    let pid_remove = pid.clone();
                    let pid_up = pid.clone();
                    let pid_down = pid.clone();
                    rows.push(
                        div()
                            .id(SharedString::from(format!("fallback-priority-row-{rank}")))
                            .w_full()
                            .min_w_0()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .bg(t.surface_panel)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(t.surface_strong)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_accent)
                                    .child(format!("#{}", rank + 1)),
                            )
                            .child(div().flex_1().min_w_0().text_sm().text_color(t.text_primary).child(pname))
                            .when(rank > 0, |row| {
                                row.child(self.btn_secondary(
                                    compact,
                                    format!("fallback-up-{rank}"),
                                    "위로",
                                    cx,
                                    move |this, _, cx| {
                                        let mut next = r_up.clone();
                                        next.cross_platform_priority =
                                            reorder_fallback_priority(&next.cross_platform_priority, &pid_up, true);
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                        cx.notify();
                                    },
                                ))
                            })
                            .when(rank + 1 < priority_len, |row| {
                                row.child(self.btn_secondary(
                                    compact,
                                    format!("fallback-down-{rank}"),
                                    "아래로",
                                    cx,
                                    move |this, _, cx| {
                                        let mut next = r_down.clone();
                                        next.cross_platform_priority =
                                            reorder_fallback_priority(&next.cross_platform_priority, &pid_down, false);
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(self.chip(
                                compact,
                                format!("fallback-remove-{rank}"),
                                "제외",
                                true,
                                cx,
                                move |this, _, cx| {
                                    let mut next = r_remove.clone();
                                    next.cross_platform_priority =
                                        toggle_fallback_priority(&next.cross_platform_priority, &pid_remove);
                                    let _ =
                                        this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                    cx.notify();
                                },
                            ))
                            .into_any_element(),
                    );
                }
                for (c_idx, (cid, cname)) in connected_providers.iter().enumerate() {
                    if priority_snapshot.iter().any(|p| p == cid) {
                        continue;
                    }
                    let r_add = routing_base.clone();
                    let cid_add = cid.clone();
                    rows.push(
                        div()
                            .id(SharedString::from(format!("fallback-candidate-row-{c_idx}")))
                            .w_full()
                            .min_w_0()
                            .p_2()
                            .rounded(px(RADIUS_INPUT_MD))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_elevated)
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().text_sm().text_color(t.text_secondary).child(cname.clone()))
                            .child(self.chip(
                                compact,
                                format!("fallback-add-{c_idx}"),
                                "허용 추가",
                                false,
                                cx,
                                move |this, _, cx| {
                                    let mut next = r_add.clone();
                                    next.cross_platform_priority =
                                        toggle_fallback_priority(&next.cross_platform_priority, &cid_add);
                                    let _ =
                                        this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                    cx.notify();
                                },
                            ))
                            .into_any_element(),
                    );
                }
                if rows.is_empty() {
                    rows.push(
                        div()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child("연결 및 게이트 검증을 통과한 AI 플랫폼이 없습니다 (AI 관리 > 프로바이더 확인)")
                            .into_any_element(),
                    );
                }
                rows
            } else {
                Vec::new()
            };

            card_box()
                .id("settings-routing-card")
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Auto 모델 라우팅 설정"))
                .child(div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2().child(self.chip(
                    compact,
                    "pref-complex-plan-confirm",
                    if prefs.complex_plan_confirm {
                        "복합 작업 실행 전 계획표 확인: 켜짐"
                    } else {
                        "복합 작업 실행 전 계획표 확인: 꺼짐"
                    },
                    prefs.complex_plan_confirm,
                    cx,
                    move |this, _, cx| {
                        let mut next = routing_for_plan.clone();
                        next.complex_plan_confirm = !next.complex_plan_confirm;
                        let _ = this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("복합 요청 시 단계·역할·모델 계획표를 먼저 표시하고 실행 승인을 받습니다 (기본 켜짐)."),
                )
                .child(div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2().child(self.chip(
                    compact,
                    "pref-auto-compact-enabled",
                    if prefs.auto_compact_enabled {
                        "긴 대화 자동 70% 압축: 켜짐"
                    } else {
                        "긴 대화 자동 70% 압축: 꺼짐"
                    },
                    prefs.auto_compact_enabled,
                    cx,
                    move |this, _, cx| {
                        let mut next = routing_for_compact.clone();
                        next.auto_compact_enabled = !next.auto_compact_enabled;
                        let _ = this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                        cx.notify();
                    },
                )))
                .when(prefs.auto_compact_enabled, |col| {
                    let presets: &[(&str, u32)] = &[
                        ("16,000자 (빠름)", 16_000),
                        ("24,000자 (기본)", 24_000),
                        ("40,000자 (여유)", 40_000),
                    ];
                    col.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .child(div().text_xs().text_color(t.text_secondary).child("압축 임계치:"))
                            .children(presets.iter().map(|&(label, chars)| {
                                let active = prefs.auto_compact_threshold_chars == chars;
                                let base = routing_for_threshold.clone();
                                self.chip(
                                    compact,
                                    format!("pref-auto-compact-threshold-{chars}"),
                                    label,
                                    active,
                                    cx,
                                    move |this, _, cx| {
                                        let mut next = base.clone();
                                        next.auto_compact_threshold_chars = chars;
                                        let _ = this
                                            .facade
                                            .dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                                        cx.notify();
                                    },
                                )
                            })),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("임계치 초과 시 중간 대화 핵심을 구조화해 맨 앞에 고정하고 최근 6개 메시지는 원문 유지합니다. 완료 시 상단 알림으로 안내합니다."),
                )
                .child(div().w_full().min_w_0().flex().flex_wrap().items_center().gap_2().child(self.chip(
                    compact,
                    "pref-cross-platform-fallback",
                    if prefs.cross_platform_fallback {
                        "플랫폼 소진 시 교차 AI 자동 폴백 (Opt-in): 켜짐"
                    } else {
                        "플랫폼 소진 시 교차 AI 자동 폴백 (Opt-in): 꺼짐"
                    },
                    prefs.cross_platform_fallback,
                    cx,
                    move |this, _, cx| {
                        let mut next = routing_for_cross.clone();
                        next.cross_platform_fallback = !next.cross_platform_fallback;
                        let _ = this.facade.dispatch(AppIntent::UpdateRoutingPreferences { preferences: next });
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(if prefs.cross_platform_fallback { t.text_warn } else { t.text_muted })
                        .child(
                            "기본 꺼짐 · 켠 경우에만 선택한 우선순위의 다른 승인·연결 AI로 맥락을 이어받아 전환합니다",
                        ),
                )
                .when(prefs.cross_platform_fallback, |card| {
                    card.child(
                        div()
                            .id("cross-platform-priority-list")
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_secondary)
                                    .child("교차 폴백 허용 플랫폼 우선순위"),
                            )
                            .children(priority_rows),
                    )
                })
        };

        // 2-B. AI API 키 설정 (클로드 · 제미나이 · Raon · 코덱스/OpenAI Direct API)
        let api_keys_card = {
            let is_owner = self.facade.is_owner();
            let providers_snap = self
                .facade
                .admin_panel()
                .providers
                .as_ref()
                .map(|list| list.to_vec())
                .unwrap_or_default();
            let api_specs: &[(&'static str, &'static str, &'static str)] = &[
                ("anthropic-direct", "클로드 API (Anthropic)", "ANTHROPIC_API_KEY"),
                ("google-direct", "제미나이 API (Google Gemini)", "GOOGLE_API_KEY"),
                ("raon-direct", "Raon API (Krafton)", "RAON_API_KEY"),
                ("openai-direct", "코덱스 API (OpenAI)", "OPENAI_API_KEY"),
            ];
            let mut rows: Vec<AnyElement> = Vec::with_capacity(api_specs.len());
            for &(profile_id, label, env_hint) in api_specs {
                let prov = providers_snap.iter().find(|p| p.id == profile_id);
                let is_configured = prov.is_some_and(|p| p.connected);
                let status_text = prov
                    .and_then(|p| p.connection_reason.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if is_configured { "설정됨" } else { "미설정" })
                    .to_string();
                let input_entity = self.api_key_inputs.get(profile_id).cloned();
                let mut row = div()
                    .id(SharedString::from(format!("settings-api-key-row-{profile_id}")))
                    .w_full()
                    .min_w_0()
                    .p_2p5()
                    .rounded(px(RADIUS_INPUT_MD))
                    .border_1()
                    .border_color(if is_configured { t.border_focus } else { t.border_subtle })
                    .bg(t.surface_panel)
                    .flex()
                    .flex_col()
                    .gap_1p5()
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
                                    .items_center()
                                    .gap_2()
                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(label))
                                    .child(div().text_xs().text_color(t.text_muted).child(env_hint)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_configured { t.text_accent } else { t.text_muted })
                                    .child(if is_configured {
                                        format!("연결됨 · {status_text}")
                                    } else {
                                        format!("미설정 · {status_text}")
                                    }),
                            ),
                    );
                if is_owner
                    && let Some(input) = input_entity
                {
                    let input_for_save = input.clone();
                    row = row.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(self.field(&input, window, cx)))
                            .child(self.btn_primary(
                                compact,
                                format!("settings-api-key-save-{profile_id}"),
                                "저장",
                                cx,
                                move |this, window, cx| {
                                    let key = input_for_save.read(cx).text().trim().to_string();
                                    if key.is_empty() {
                                        this.show_toast("API 키를 입력해 주세요", cx);
                                        return;
                                    }
                                    match this.facade.dispatch(AppIntent::SaveProviderApiKey {
                                        profile_id: profile_id.to_string(),
                                        api_key: key,
                                    }) {
                                        Ok(_) => {
                                            input_for_save.update(cx, |inp, cx| inp.set_text("", window, cx));
                                            this.show_toast(format!("{label} 키를 암호화 볼트에 저장했습니다"), cx);
                                        }
                                        Err(err) => this.show_toast(localize_error_message(&err.to_string()), cx),
                                    }
                                    cx.notify();
                                },
                            ))
                            .when(is_configured, |bar| {
                                bar.child(self.btn_secondary(
                                    compact,
                                    format!("settings-api-key-delete-{profile_id}"),
                                    "삭제",
                                    cx,
                                    move |this, _, cx| {
                                        match this.facade.dispatch(AppIntent::SaveProviderApiKey {
                                            profile_id: profile_id.to_string(),
                                            api_key: String::new(),
                                        }) {
                                            Ok(_) => this.show_toast(format!("{label} 키를 삭제했습니다"), cx),
                                            Err(err) => this.show_toast(localize_error_message(&err.to_string()), cx),
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                    );
                }
                rows.push(row.into_any_element());
            }
            card_box()
                .id("settings-api-keys-card")
                .child(div().font_weight(FontWeight::SEMIBOLD).child("AI API 키 설정"))
                .child(div().text_xs().text_color(t.text_muted).child(if is_owner {
                    "클로드 · 제미나이 · Raon · 코덱스(OpenAI) API 키를 암호화 볼트에 안전하게 저장합니다. 저장 즉시 모델 선택 메뉴에 연결됩니다."
                } else {
                    "보안상 API 키 등록·삭제는 Mac 본체 앱의 내 설정에서만 가능합니다."
                }))
                .children(rows)
        };

        // 3. 내 저장 프롬프트 (`PromptFavorite`) 관리
        let favorites_card = card_box()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("3. 내 저장 프롬프트 (PromptFavorite) 관리"))
            .child(div().text_xs().text_color(t.text_secondary).child(
                "POL-UI-03: API 키(sk-ant-), Bearer 토큰, 비밀번호(password=) 등 비밀은 저장할 수 없으며, 즐겨찾기 클릭 시 자동 전송하지 않고 입력창에만 삽입합니다.",
            ))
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
                        .text_xs()
                        .text_color(t.text_primary)
                        .child(div().size_2().flex_none().rounded_full().bg(t.status_warn))
                        .child("오프라인 상태 주의: 현재 변경 사항은 이 기기에만 임시 유지되며 호스트 재연결 전까지 동기화되지 않습니다."),
                )
            })
            .when_some(self.favorite_error.clone(), |d, err| {
                d.child(div().text_xs().text_color(t.text_danger).child(err))
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(RADIUS_INPUT_MD))
                    .bg(t.surface_panel)
                    .child(div().text_xs().text_color(t.text_muted).child("새 프롬프트 추가"))
                    .child(self.field(&self.fav_label_input, window, cx))
                    .child(self.multiline_field(
                        "fav-body-scroll",
                        &self.fav_body_input,
                        window,
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().flex_1().min_w_0())
                            .child(self.btn_secondary(
                                compact,
                                "fav-pull-composer",
                                "현재 입력창 초안 가져오기",
                                cx,
                                |this, window, cx| {
                                    #[cfg(target_os = "ios")]
                                    let draft = native_ios_input::get_text();
                                    #[cfg(not(target_os = "ios"))]
                                    let draft = this.composer.read(cx).text().to_string();
                                    this.fav_body_input.update(cx, |i, cx| i.set_text(&draft, window, cx));
                                    cx.notify();
                                },
                            ))
                            .child(self.btn_primary(
                                compact,
                                "fav-add-submit",
                                "+ 프롬프트 추가",
                                cx,
                                |this, window, cx| this.add_favorite_from_settings(window, cx),
                            )),
                    ),
            )
            .children(favorites.into_iter().map(|fav| {
                let (id_pin, id_del, body_ins) = (fav.id.clone(), fav.id.clone(), fav.body.clone());
                let pin_badge = if fav.pinned { "[고정] " } else { "" };
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_2()
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{pin_badge}{}", fav.label)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(self.chip(
                                        compact,
                                        format!("fav-insert-{}", fav.id),
                                        "입력창에 넣기",
                                        false,
                                        cx,
                                        move |this, window, cx| {
                                            this.insert_into_composer(&body_ins, window, cx);
                                        },
                                    ))
                                    .child(
                                        div()
                                            .id(format!("fav-pin-{}", fav.id))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(compact, |d| {
                                                d.w(px(TOUCH_TARGET_MIN_COMPACT)).h(px(TOUCH_TARGET_MIN_COMPACT))
                                            })
                                            .when(!compact, |d| d.p_1())
                                            .rounded(px(RADIUS_PILL))
                                            .border_1()
                                            .border_color(if fav.pinned { t.accent_primary } else { t.border_strong })
                                            .bg(if fav.pinned { t.surface_strong } else { t.surface_panel })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(t.surface_strong))
                                            .active(|s| s.opacity(0.72))
                                            .child(lucide_icon(
                                                if fav.pinned { LucideIcon::Pin } else { LucideIcon::PinOff },
                                                14.0,
                                                if fav.pinned { t.text_accent } else { t.text_secondary },
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let intent = AppIntent::TogglePromptFavoritePin { id: id_pin.clone() };
                                                let _ = this.facade.dispatch(intent);
                                                cx.notify();
                                            })),
                                    )
                                    .child(self.confirm_danger_btn(
                                        compact,
                                        format!("fav-del-{}", fav.id),
                                        "삭제",
                                        "정말 삭제",
                                        ConfirmAction::DeleteFavorite(fav.id.clone()),
                                        cx,
                                        move |this, _, cx| {
                                            let intent = AppIntent::DeletePromptFavorite { id: id_del.clone() };
                                            let _ = this.facade.dispatch(intent);
                                            this.show_toast("즐겨찾기에서 삭제됨", cx);
                                        },
                                    )),
                            ),
                    )
                    .child(div().w_full().min_w_0().text_xs().text_color(t.text_secondary).child(fav.body))
            }));

        // 4. 브라우저 관전(S6) 데이터 절약
        let cellular_card = {
            let p_cell = prefs.clone();
            card_box()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("4. 브라우저 관전(S6) 데이터 절약"),
                )
                .child(div().w_full().flex().flex_wrap().items_center().gap_2().min_w_0().child(self.chip(
                    compact,
                    "pref-cellular-fallback",
                    if prefs.cellular_preview_fallback {
                        "셀룰러 데이터 절약: 켜짐"
                    } else {
                        "셀룰러 데이터 절약: 꺼짐"
                    },
                    prefs.cellular_preview_fallback,
                    cx,
                    move |this, _, cx| {
                        let mut next = p_cell.clone();
                        next.cellular_preview_fallback = !next.cellular_preview_fallback;
                        let _ = this.facade.dispatch(AppIntent::UpdateUserPreferences(next));
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("셀룰러 연결 시 저대역폭 암호화 프리뷰로 트래픽을 절약합니다."),
                )
        };

        // 5. 연결 · 허용 계정 요약 (읽기 전용)
        let role_summary = if IS_REMOTE_IOS {
            "원격 기기 (Role::Device · Noise IK 종단간 암호화)"
        } else {
            "데스크톱 클라이언트 (Mac Host 연결)"
        };
        let conn_label = if overview.connected {
            "연결됨".to_string()
        } else if overview.status.is_empty() {
            "연결 대기 중".to_string()
        } else {
            format!("오프라인/재연결 중 ({})", overview.status)
        };
        let accounts_list: Vec<AnyElement> = match admin.accounts {
            Some(accs) if !accs.is_empty() => accs
                .iter()
                .map(|acc| {
                    div()
                        .id(SharedString::from(format!("settings-account-row-{}", acc.id)))
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .py_1p5()
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("{} · {}", acc.service, acc.alias)),
                        )
                        .child(div().w_full().min_w_0().text_xs().text_color(t.text_muted).child(format!(
                            "용도: {} · 허용 Origin: {}",
                            acc.purpose,
                            acc.allowed_origins.join(", ")
                        )))
                        .into_any_element()
                })
                .collect(),
            _ => vec![
                div()
                    .text_xs()
                    .text_color(t.text_muted)
                    .child("등록된 허용 계정 별칭이 없거나 아직 조회되지 않았습니다.")
                    .into_any_element(),
            ],
        };

        let connection_card = card_box()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("5. 연결 · 허용 계정 요약 (읽기 전용)"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().size_2().flex_none().rounded_full().bg(if overview.connected {
                        t.status_ok
                    } else {
                        t.status_warn
                    }))
                    .child(format!("연결 상태: {conn_label}")),
            )
            .child(div().text_xs().text_color(t.text_secondary).child(format!("현재 실행 권한: {role_summary}")))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .when(compact, |d| d.flex_col().items_stretch())
                    .when(!compact, |d| d.items_center())
                    .gap_2()
                    .mt_1()
                    .child(
                        div()
                            .when(compact, |d| d.w_full())
                            .when(!compact, |d| d.flex_1())
                            .min_w_0()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(
                                "허용 계정 별칭 (비밀번호는 Mac Host vault.enc에만 보관되며 단말에 노출되지 않습니다)",
                            ),
                    )
                    .child(
                        self.btn_secondary(
                            compact,
                            "refresh-settings-accounts",
                            "계정 새로고침",
                            cx,
                            |this, _, _| {
                                let _ = this.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::Accounts));
                            },
                        )
                        .when(compact, |b| b.w_full()),
                    ),
            )
            .children(accounts_list);

        div()
            .id("settings")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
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
                            .text_size(px(22.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(t.text_primary)
                            .child("내 설정"),
                    )
                    .child(self.btn_secondary(
                        compact,
                        "settings-top-close",
                        "이전 화면으로 돌아가기",
                        cx,
                        |this, _, cx| this.close_settings(cx),
                    )),
            )
            .child(appearance_card)
            .child(routing_card)
            .child(api_keys_card)
            .child(favorites_card)
            .child(cellular_card)
            .child(connection_card)
            .into_any_element()
    }

}
