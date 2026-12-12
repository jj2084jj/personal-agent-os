//! External HTTP MCP integrations tab (`AI 관리 → 연동(MCP)`, ADR-033).

use crate::input::TextInput;
use crate::tokens::{RADIUS_CARD_LG, RADIUS_PILL};
use crate::{ChatApp, ConfirmAction, IS_REMOTE_IOS};
use gpui::{AnyElement, Context, Entity, FontWeight, Window, div, prelude::*, px};
use pao_client::facade::{AdminResource, AppIntent};
use pao_protocol::{McpAuthKind, McpIntegrationInfo, McpWritePolicy};

pub(crate) struct McpForm {
    pub(crate) preset: Option<String>,
    pub(crate) id: Entity<TextInput>,
    pub(crate) display_name: Entity<TextInput>,
    pub(crate) url: Entity<TextInput>,
    pub(crate) header_name: Entity<TextInput>,
    pub(crate) secret: Entity<TextInput>,
    pub(crate) auth_kind: McpAuthKind,
    pub(crate) write_policy: McpWritePolicy,
    pub(crate) enabled: bool,
    pub(crate) editing: bool,
    pub(crate) has_secret: bool,
}

impl McpForm {
    pub(crate) fn from_preset(preset_id: &str, cx: &mut Context<ChatApp>) -> Self {
        let (id, name, url, auth_kind, preset) = match preset_id {
            "github" => (
                "github",
                "GitHub",
                "https://api.githubcopilot.com/mcp/",
                McpAuthKind::Bearer,
                Some("github".to_string()),
            ),
            "figma" => (
                "figma",
                "Figma",
                "https://mcp.figma.com/mcp",
                McpAuthKind::Bearer,
                Some("figma".to_string()),
            ),
            "figma-local" => (
                "figma-local",
                "Figma Desktop",
                "http://localhost:3845/mcp",
                McpAuthKind::None,
                Some("figma-local".to_string()),
            ),
            "clipflow" => (
                "clipflow",
                "ClipFlow",
                "http://localhost:8787/mcp",
                McpAuthKind::Bearer,
                Some("clipflow".to_string()),
            ),
            _ => ("", "", "https://", McpAuthKind::Bearer, Some("custom".to_string())),
        };
        Self {
            preset,
            id: cx.new(|cx| TextInput::new(cx, "ID (영문 소문자·숫자·하이픈, 예: github)", id).single_line()),
            display_name: cx.new(|cx| TextInput::new(cx, "표시 이름 (예: GitHub)", name).single_line()),
            url: cx.new(|cx| TextInput::new(cx, "MCP 서버 URL (https:// 또는 로컬 http://)", url).single_line()),
            header_name: cx.new(|cx| TextInput::new(cx, "커스텀 인증 헤더 이름", "").single_line()),
            secret: cx.new(|cx| TextInput::new(cx, "인증 토큰 입력", "").single_line().masked()),
            auth_kind,
            write_policy: McpWritePolicy::Allow,
            enabled: true,
            editing: false,
            has_secret: false,
        }
    }

    pub(crate) fn from_existing(info: &McpIntegrationInfo, cx: &mut Context<ChatApp>) -> Self {
        let secret_placeholder =
            if info.has_secret { "새 토큰 (비워두면 기존 토큰 유지)" } else { "인증 토큰 입력" };
        Self {
            preset: (!info.preset.is_empty()).then(|| info.preset.clone()),
            id: cx.new(|cx| TextInput::new(cx, "ID", &info.id).single_line()),
            display_name: cx.new(|cx| TextInput::new(cx, "표시 이름", &info.display_name).single_line()),
            url: cx.new(|cx| TextInput::new(cx, "MCP 서버 URL", &info.url).single_line()),
            header_name: cx.new(|cx| {
                TextInput::new(cx, "커스텀 인증 헤더 이름", info.auth_header.as_deref().unwrap_or("")).single_line()
            }),
            secret: cx.new(|cx| TextInput::new(cx, secret_placeholder, "").single_line().masked()),
            auth_kind: info.auth_kind,
            write_policy: info.write_policy,
            enabled: info.enabled,
            editing: true,
            has_secret: info.has_secret,
        }
    }
}

fn auth_kind_label(kind: McpAuthKind) -> &'static str {
    match kind {
        McpAuthKind::Bearer => "Bearer 토큰",
        McpAuthKind::None => "인증 없음",
        McpAuthKind::Header => "커스텀 헤더",
    }
}

fn write_policy_label(policy: McpWritePolicy) -> &'static str {
    match policy {
        McpWritePolicy::Allow => "자동 허용",
        McpWritePolicy::Ask => "쓰기만 승인",
        McpWritePolicy::ReadOnly => "읽기 전용",
    }
}

impl ChatApp {
    pub(crate) fn save_mcp_integration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.mcp_form else { return };
        let id = form.id.read(cx).text().trim().to_ascii_lowercase();
        let display_name = form.display_name.read(cx).text().trim().to_string();
        let url = form.url.read(cx).text().trim().to_string();
        let header_name = form.header_name.read(cx).text().trim().to_string();
        let mut secret = form.secret.read(cx).text().trim().to_string();
        if id.is_empty() || url.is_empty() {
            pao_client::zeroize_string(&mut secret);
            self.facade.set_admin_error(Some("ID와 MCP 서버 URL은 꼭 필요합니다".into()));
            return cx.notify();
        }
        if form.auth_kind == McpAuthKind::Header && header_name.is_empty() {
            pao_client::zeroize_string(&mut secret);
            self.facade.set_admin_error(Some("커스텀 헤더 인증에는 헤더 이름이 필요합니다".into()));
            return cx.notify();
        }
        if !form.editing && form.auth_kind != McpAuthKind::None && secret.is_empty() {
            pao_client::zeroize_string(&mut secret);
            self.facade.set_admin_error(Some("새 연동에는 인증 토큰이 필요합니다".into()));
            return cx.notify();
        }
        form.secret.update(cx, |i, cx| i.set_text("", window, cx));
        let secret_opt = if form.auth_kind == McpAuthKind::None || secret.is_empty() {
            pao_client::zeroize_string(&mut secret);
            None
        } else {
            Some(secret)
        };
        let integration = McpIntegrationInfo {
            id: id.clone(),
            preset: form.preset.clone().unwrap_or_else(|| "custom".into()),
            display_name: if display_name.is_empty() { id } else { display_name },
            url,
            auth_kind: form.auth_kind,
            auth_header: if form.auth_kind == McpAuthKind::Header { Some(header_name) } else { None },
            enabled: form.enabled,
            write_policy: form.write_policy,
            has_secret: form.has_secret || secret_opt.is_some(),
            cached_tools: Vec::new(),
            last_checked_at: None,
            last_error: None,
        };
        let _ = self.facade.dispatch(AppIntent::SaveMcpIntegration { integration, secret: secret_opt });
        self.mcp_form = None;
        self.show_toast("MCP 연동을 저장했습니다", cx);
        cx.notify();
    }

    pub(crate) fn integrations_view(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let integrations: Vec<McpIntegrationInfo> = a.mcp_integrations.clone().unwrap_or_default();

        let preset_bar = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .min_w_0()
            .child(self.btn_primary(compact, "mcp-add-github", "+ GitHub", cx, |this, _, cx| {
                this.mcp_form = Some(McpForm::from_preset("github", cx));
                cx.notify();
            }))
            .child(self.btn_secondary(compact, "mcp-add-figma", "+ Figma (원격)", cx, |this, _, cx| {
                this.mcp_form = Some(McpForm::from_preset("figma", cx));
                cx.notify();
            }))
            .child(self.btn_secondary(compact, "mcp-add-figma-local", "+ Figma (로컬 앱)", cx, |this, _, cx| {
                this.mcp_form = Some(McpForm::from_preset("figma-local", cx));
                cx.notify();
            }))
            .child(self.btn_secondary(compact, "mcp-add-clipflow", "+ ClipFlow", cx, |this, _, cx| {
                this.mcp_form = Some(McpForm::from_preset("clipflow", cx));
                cx.notify();
            }))
            .child(self.btn_secondary(compact, "mcp-add-custom", "+ 직접 추가", cx, |this, _, cx| {
                this.mcp_form = Some(McpForm::from_preset("custom", cx));
                cx.notify();
            }))
            .child(self.btn_secondary(compact, "mcp-refresh", "새로고침", cx, |this, _, _| {
                let _ = this.facade.dispatch(AppIntent::RefreshAdmin(AdminResource::McpIntegrations));
            }));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(div().text_sm().text_color(t.text_secondary).child(
                "GitHub, Figma 등 외부 HTTP MCP 서버를 한 번 연동해 두면 모든 AI 세션과 직원이 바로 도구를 호출할 수 있습니다. \
                 인증 토큰은 Mac 암호화 금고에만 저장되며 에이전트 환경이나 로그에는 노출되지 않습니다.",
            ))
            .when(IS_REMOTE_IOS, |d| d.child(self.read_only_owner_hint()))
            .when(!IS_REMOTE_IOS && self.mcp_form.is_none(), |d| d.child(preset_bar))
            .when(!IS_REMOTE_IOS, |d| {
                d.when_some(self.mcp_form.as_ref(), |d, form| {
                    let auth_row = div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .min_w_0()
                        .children([McpAuthKind::Bearer, McpAuthKind::None, McpAuthKind::Header].into_iter().map(
                            |kind| {
                                let active = form.auth_kind == kind;
                                let label = auth_kind_label(kind);
                                let id = format!("mcp-auth-{kind:?}");
                                if active {
                                    self.btn_primary(compact, id, label, cx, move |this, _, cx| {
                                        if let Some(f) = &mut this.mcp_form {
                                            f.auth_kind = kind;
                                        }
                                        cx.notify();
                                    })
                                } else {
                                    self.btn_secondary(compact, id, label, cx, move |this, _, cx| {
                                        if let Some(f) = &mut this.mcp_form {
                                            f.auth_kind = kind;
                                        }
                                        cx.notify();
                                    })
                                }
                            },
                        ));

                    let policy_row = div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .min_w_0()
                        .children(
                            [McpWritePolicy::Allow, McpWritePolicy::Ask, McpWritePolicy::ReadOnly].into_iter().map(
                                |policy| {
                                    let active = form.write_policy == policy;
                                    let label = write_policy_label(policy);
                                    let id = format!("mcp-policy-{policy:?}");
                                    if active {
                                        self.btn_primary(compact, id, label, cx, move |this, _, cx| {
                                            if let Some(f) = &mut this.mcp_form {
                                                f.write_policy = policy;
                                            }
                                            cx.notify();
                                        })
                                    } else {
                                        self.btn_secondary(compact, id, label, cx, move |this, _, cx| {
                                            if let Some(f) = &mut this.mcp_form {
                                                f.write_policy = policy;
                                            }
                                            cx.notify();
                                        })
                                    }
                                },
                            ),
                        );

                    let enabled_label = if form.enabled { "상태: 활성화됨" } else { "상태: 비활성화" };
                    let enabled_btn = if form.enabled {
                        self.btn_primary(compact, "mcp-form-enabled", enabled_label, cx, |this, _, cx| {
                            if let Some(f) = &mut this.mcp_form {
                                f.enabled = !f.enabled;
                            }
                            cx.notify();
                        })
                    } else {
                        self.btn_secondary(compact, "mcp-form-enabled", enabled_label, cx, |this, _, cx| {
                            if let Some(f) = &mut this.mcp_form {
                                f.enabled = !f.enabled;
                            }
                            cx.notify();
                        })
                    };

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
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.text_muted).child("ID (영문 소문자·숫자·하이픈)"))
                                    .child(self.field(&form.id, window, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.text_muted).child("표시 이름"))
                                    .child(self.field(&form.display_name, window, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.text_muted).child("MCP 서버 URL"))
                                    .child(self.field(&form.url, window, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.text_muted).child("인증 방식"))
                                    .child(auth_row),
                            )
                            .when(form.auth_kind == McpAuthKind::Header, |box_el| {
                                box_el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .min_w_0()
                                        .child(div().text_xs().text_color(t.text_muted).child("커스텀 헤더 이름"))
                                        .child(self.field(&form.header_name, window, cx)),
                                )
                            })
                            .when(form.auth_kind != McpAuthKind::None, |box_el| {
                                box_el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .min_w_0()
                                        .child(div().text_xs().text_color(t.text_muted).child(if form.editing && form.has_secret {
                                            "인증 토큰 (비워두면 기존 토큰 유지)"
                                        } else {
                                            "인증 토큰"
                                        }))
                                        .child(self.field(&form.secret, window, cx)),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_xs().text_color(t.text_muted).child(
                                        "쓰기 정책 (기본: 자동 허용 · 필요할 때만 서버별로 승인 또는 읽기 전용으로 잠글 수 있음)",
                                    ))
                                    .child(policy_row),
                            )
                            .child(div().flex().flex_wrap().gap_2().min_w_0().child(enabled_btn))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .pt_1()
                                    .min_w_0()
                                    .child(self.btn_primary(compact, "mcp-save", "저장", cx, |this, window, cx| {
                                        this.save_mcp_integration(window, cx)
                                    }))
                                    .child(self.btn_secondary(compact, "mcp-cancel", "취소", cx, |this, _, cx| {
                                        this.mcp_form = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                })
            })
            .when(integrations.is_empty(), |d| {
                d.child(
                    div()
                        .p_4()
                        .rounded(px(RADIUS_CARD_LG))
                        .border_1()
                        .border_color(t.border_subtle)
                        .text_sm()
                        .text_color(t.text_muted)
                        .child("아직 등록된 외부 MCP 연동이 없습니다. 위 프리셋 버튼으로 GitHub나 Figma를 바로 추가해 보세요."),
                )
            })
            .children(integrations.into_iter().map(|item| {
                let edit_item = item.clone();
                let toggle_item = item.clone();
                let test_id = item.id.clone();
                let del_id = item.id.clone();
                let is_testing = self.mcp_testing_id.as_deref() == Some(item.id.as_str());

                let (status_text, status_color) = if !item.enabled {
                    ("비활성".to_string(), t.text_muted)
                } else if item.last_error.is_some() {
                    ("연결 오류".to_string(), t.text_danger)
                } else if !item.cached_tools.is_empty() {
                    (format!("활성 · 도구 {}개", item.cached_tools.len()), t.status_ok)
                } else {
                    ("활성 · 미테스트".to_string(), t.text_accent)
                };

                let secret_badge = match item.auth_kind {
                    McpAuthKind::None => "인증 없음",
                    _ if item.has_secret => "토큰 저장됨",
                    _ => "토큰 없음",
                };

                let tool_preview = if item.cached_tools.is_empty() {
                    None
                } else {
                    let preview: Vec<&str> = item.cached_tools.iter().take(6).map(|tool| tool.name.as_str()).collect();
                    let extra = item.cached_tools.len().saturating_sub(preview.len());
                    if extra > 0 {
                        Some(format!("도구: {} 외 {}개", preview.join(", "), extra))
                    } else {
                        Some(format!("도구: {}", preview.join(", ")))
                    }
                };

                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(RADIUS_CARD_LG))
                    .border_1()
                    .border_color(t.border_subtle)
                    .bg(t.surface_elevated)
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(item.display_name.clone()))
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(status_color)
                                    .text_xs()
                                    .text_color(status_color)
                                    .child(status_text),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(write_policy_label(item.write_policy)),
                            ),
                    )
                    .child(div().text_xs().text_color(t.text_muted).truncate().child(format!(
                        "{} · {} · {} · {}",
                        item.id,
                        item.url,
                        auth_kind_label(item.auth_kind),
                        secret_badge
                    )))
                    .when_some(tool_preview, |d, line| {
                        d.child(div().text_xs().text_color(t.text_secondary).truncate().child(line))
                    })
                    .when_some(item.last_error.clone(), |d, err| {
                        d.child(div().text_xs().text_color(t.text_danger).child(format!("최근 오류: {err}")))
                    })
                    .when(!IS_REMOTE_IOS, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .min_w_0()
                                .child(self.btn_primary(
                                    compact,
                                    format!("mcp-test-{}", item.id),
                                    if is_testing { "테스트 중..." } else { "연결 테스트" },
                                    cx,
                                    move |this, _, cx| {
                                        this.mcp_testing_id = Some(test_id.clone());
                                        let _ = this.facade.dispatch(AppIntent::TestMcpIntegration(test_id.clone()));
                                        cx.notify();
                                    },
                                ))
                                .child(self.btn_secondary(
                                    compact,
                                    format!("mcp-toggle-{}", item.id),
                                    if item.enabled { "비활성화" } else { "활성화" },
                                    cx,
                                    move |this, _, cx| {
                                        let mut updated = toggle_item.clone();
                                        updated.enabled = !updated.enabled;
                                        let _ = this.facade.dispatch(AppIntent::SaveMcpIntegration {
                                            integration: updated,
                                            secret: None,
                                        });
                                        cx.notify();
                                    },
                                ))
                                .child(self.btn_secondary(
                                    compact,
                                    format!("mcp-edit-{}", item.id),
                                    "수정",
                                    cx,
                                    move |this, _, cx| {
                                        this.mcp_form = Some(McpForm::from_existing(&edit_item, cx));
                                        cx.notify();
                                    },
                                ))
                                .child(self.confirm_danger_btn(
                                    compact,
                                    format!("mcp-del-{}", item.id),
                                    "삭제",
                                    "정말 삭제",
                                    ConfirmAction::DeleteMcpIntegration(item.id.clone()),
                                    cx,
                                    move |this, _, cx| {
                                        let _ = this.facade.dispatch(AppIntent::DeleteMcpIntegration(del_id.clone()));
                                        this.show_toast("MCP 연동을 삭제했습니다", cx);
                                    },
                                )),
                        )
                    })
            }))
            .into_any_element()
    }
}
