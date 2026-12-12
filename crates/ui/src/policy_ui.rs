//! User-configurable Mac Host execution policy UI embedded in `AI 관리 → 기기`.

use crate::tokens::{RADIUS_CARD_LG, RADIUS_PILL};
use crate::{ChatApp, IS_REMOTE_IOS};
use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use pao_client::facade::AppIntent;
use pao_protocol::HostPolicy;

const WRITABLE_DIR_PRESETS: &[(&str, &str)] = &[
    ("~/Downloads", "다운로드"),
    ("~/Desktop", "데스크탑"),
    ("~/Documents", "문서"),
    ("~/Library/Caches", "사용자 캐시"),
    ("~/.Trash", "휴지통"),
];

impl ChatApp {
    pub(crate) fn host_policy_section(&self, compact: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let a = self.facade.admin_panel();
        let is_owner = self.facade.is_owner();
        let can_edit = !IS_REMOTE_IOS && is_owner;
        let policy = a.host_policy.clone().unwrap_or_default();

        type PolicyToggleRow = (&'static str, &'static str, &'static str, bool, fn(&mut HostPolicy, bool));
        let toggle_rows: Vec<PolicyToggleRow> = vec![
            (
                "allow-rm-rf",
                "대량 강제 삭제 (rm -rf) 자동 허용",
                "켜면 청소직원·에이전트가 rm -rf 실행 시 매번 1회 승인 없이 바로 실행합니다.",
                policy.allow_rm_rf,
                |p, v| p.allow_rm_rf = v,
            ),
            (
                "allow-non-dev-git-pkg",
                "비개발팀 Git·패키지 도구 허용",
                "켜면 개발팀 방이 아닌 직원(운영팀·마케팅·청소 등)도 git_run / pkg_install 도구를 사용할 수 있습니다.",
                policy.allow_non_dev_git_and_pkg,
                |p, v| p.allow_non_dev_git_and_pkg = v,
            ),
            (
                "allow-git-destructive",
                "Git 위험 명령 자동 허용",
                "git clean -fd, git reset --hard, git push --force, git remote 변경을 1회 승인 없이 허용합니다.",
                policy.allow_git_destructive,
                |p, v| p.allow_git_destructive = v,
            ),
            (
                "allow-pkg-scripts",
                "패키지 설치·스크립트 자동 허용",
                "brew install/uninstall, npm/pnpm/yarn run, 패키지 install 스크립트를 1회 승인 없이 허용합니다.",
                policy.allow_pkg_install_and_scripts,
                |p, v| p.allow_pkg_install_and_scripts = v,
            ),
            (
                "allow-sudo",
                "관리자 권한 (sudo) 자동 허용",
                "켜면 sudo 명령을 1회 승인 없이 실행합니다. 꼭 필요할 때만 켜세요.",
                policy.allow_sudo,
                |p, v| p.allow_sudo = v,
            ),
            (
                "allow-external-publish",
                "외부 공개 발행 자동 허용",
                "켜면 블로그 발행(blog_publish) 및 웹 게시 버튼 클릭을 1회 승인 없이 실행합니다.",
                policy.allow_external_publish,
                |p, v| p.allow_external_publish = v,
            ),
            (
                "allow-self-repo",
                "본체 프로젝트 (personal-agent-os) 쓰기 허용",
                "켜면 에이전트·직원이 personal-agent-os 코드도 직접 수정할 수 있습니다.",
                policy.allow_self_repo_write,
                |p, v| p.allow_self_repo_write = v,
            ),
            (
                "allow-external-mcp",
                "외부 MCP 도구 호출 허용",
                "AI 관리 → 연동(MCP)에 등록된 GitHub·Figma 등 외부 MCP 도구 호출 전역 스위치입니다.",
                policy.allow_external_mcp,
                |p, v| p.allow_external_mcp = v,
            ),
        ];

        let preset_chips = div().flex().flex_wrap().gap_2().min_w_0().children(
            WRITABLE_DIR_PRESETS.iter().map(|(path, label)| {
                let enabled = policy.extra_writable_dirs.iter().any(|d| d == path);
                let next_policy = {
                    let mut p = policy.clone();
                    if enabled {
                        p.extra_writable_dirs.retain(|d| d != path);
                    } else {
                        p.extra_writable_dirs.push((*path).to_string());
                    }
                    p
                };
                let chip_label = format!("{label} ({path})");
                let id = format!("policy-dir-preset-{}", label);
                let msg = if enabled {
                    format!("{path} 쓰기 허용 해제됨")
                } else {
                    format!("{path} 쓰기 허용 추가됨 (새 세션부터 적용)")
                };
                if can_edit {
                    if enabled {
                        self.btn_primary(compact, id, &chip_label, cx, move |this, _, cx| {
                            let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(next_policy.clone()));
                            this.show_toast(msg.clone(), cx);
                            cx.notify();
                        })
                        .into_any_element()
                    } else {
                        self.btn_secondary(compact, id, &chip_label, cx, move |this, _, cx| {
                            let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(next_policy.clone()));
                            this.show_toast(msg.clone(), cx);
                            cx.notify();
                        })
                        .into_any_element()
                    }
                } else {
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(RADIUS_PILL))
                        .border_1()
                        .border_color(if enabled { t.status_ok } else { t.border_subtle })
                        .text_xs()
                        .text_color(if enabled { t.status_ok } else { t.text_muted })
                        .child(chip_label)
                        .into_any_element()
                }
            }),
        );

        let custom_dirs: Vec<String> = policy
            .extra_writable_dirs
            .iter()
            .filter(|d| !WRITABLE_DIR_PRESETS.iter().any(|(p, _)| p == d))
            .cloned()
            .collect();

        let add_policy = policy.clone();
        let reset_allowed = can_edit && policy != HostPolicy::default();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(RADIUS_CARD_LG))
            .border_1()
            .border_color(t.border_subtle)
            .bg(t.surface_panel)
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child("이 Mac 실행 정책 (권한 설정)"))
                    .when(reset_allowed, |row| {
                        row.child(self.btn_secondary(compact, "policy-reset-default", "기본값 복원", cx, |this, _, cx| {
                            let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(HostPolicy::default()));
                            this.show_toast("실행 정책을 기본값으로 되돌렸습니다", cx);
                            cx.notify();
                        }))
                    }),
            )
            .child(div().text_xs().text_color(t.text_secondary).child(
                "에이전트·사무실 직원(청소직원 포함)의 파일 쓰기 범위와 고위험 명령 허용 여부를 항목별로 직접 켜고 끌 수 있습니다. \
                 금고(~/.pao), Keychain, ~/.ssh, ~/.aws, 브라우저 로그인 세션은 설정과 무관하게 항상 보호됩니다.",
            ))
            // 1. Extra writable directories
            .child(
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
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("추가 쓰기·정리 허용 폴더"))
                    .child(div().text_xs().text_color(t.text_muted).child(
                        "기본적으로 작업 폴더(workspace) 안에서만 수정·삭제할 수 있습니다. 청소직원이 정리할 폴더를 여기서 켜두면 OS 샌드박스 쓰기가 허용됩니다 (새 실행부터 적용).",
                    ))
                    .child(preset_chips)
                    .when(!custom_dirs.is_empty(), |col| {
                        col.child(div().flex().flex_wrap().gap_2().min_w_0().children(custom_dirs.into_iter().map(
                            |dir_path| {
                                let remove_path = dir_path.clone();
                                let mut next = policy.clone();
                                next.extra_writable_dirs.retain(|d| d != &remove_path);
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(RADIUS_PILL))
                                    .border_1()
                                    .border_color(t.status_ok)
                                    .text_xs()
                                    .text_color(t.text_primary)
                                    .child(dir_path.clone())
                                    .when(can_edit, |el| {
                                        el.child(self.btn_secondary(
                                            compact,
                                            format!("policy-dir-rm-{dir_path}"),
                                            "제거",
                                            cx,
                                            move |this, _, cx| {
                                                let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(next.clone()));
                                                this.show_toast(format!("{remove_path} 제거됨"), cx);
                                                cx.notify();
                                            },
                                        ))
                                    })
                            },
                        )))
                    })
                    .when(can_edit, |col| {
                        col.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(div().flex_1().min_w(px(180.0)).child(self.field(&self.policy_dir_input, window, cx)))
                                .child(self.btn_primary(
                                    compact,
                                    "policy-dir-add",
                                    "+ 폴더 추가",
                                    cx,
                                    move |this, window, cx| {
                                        let raw = this.policy_dir_input.read(cx).text().trim().to_string();
                                        if raw.is_empty() {
                                            return;
                                        }
                                        let mut next = add_policy.clone();
                                        if !next.extra_writable_dirs.iter().any(|d| d == &raw) {
                                            next.extra_writable_dirs.push(raw.clone());
                                        }
                                        this.policy_dir_input.update(cx, |i, cx| i.set_text("", window, cx));
                                        let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(next));
                                        this.show_toast(format!("{raw} 쓰기 허용 요청 전송됨"), cx);
                                        cx.notify();
                                    },
                                )),
                        )
                    }),
            )
            // 2. Granular permission toggles
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .min_w_0()
                    .children(toggle_rows.into_iter().map(|(id, title, desc, enabled, setter)| {
                        let mut next = policy.clone();
                        setter(&mut next, !enabled);
                        let status_label = if enabled { "허용됨" } else { "차단 / 승인 필요" };
                        let status_color = if enabled { t.status_ok } else { t.text_muted };
                        div()
                            .id(SharedString::from(format!("policy-row-{id}")))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .p_3()
                            .rounded(px(RADIUS_CARD_LG))
                            .border_1()
                            .border_color(t.border_subtle)
                            .bg(t.surface_elevated)
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(200.0))
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                                            .child(
                                                div()
                                                    .px_2()
                                                    .py(px(1.0))
                                                    .rounded(px(RADIUS_PILL))
                                                    .border_1()
                                                    .border_color(status_color)
                                                    .text_xs()
                                                    .text_color(status_color)
                                                    .child(status_label),
                                            ),
                                    )
                                    .child(div().text_xs().text_color(t.text_muted).child(desc)),
                            )
                            .when(can_edit, |row| {
                                let btn_id = format!("policy-toggle-{id}");
                                let btn_label = if enabled { "끄기" } else { "켜기" };
                                let toast_msg = format!("{title}: {}", if enabled { "해제됨" } else { "허용됨" });
                                if enabled {
                                    row.child(self.btn_secondary(compact, btn_id, btn_label, cx, move |this, _, cx| {
                                        let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(next.clone()));
                                        this.show_toast(toast_msg.clone(), cx);
                                        cx.notify();
                                    }))
                                } else {
                                    row.child(self.btn_primary(compact, btn_id, btn_label, cx, move |this, _, cx| {
                                        let _ = this.facade.dispatch(AppIntent::SaveHostPolicy(next.clone()));
                                        this.show_toast(toast_msg.clone(), cx);
                                        cx.notify();
                                    }))
                                }
                            })
                    })),
            )
            .into_any_element()
    }
}
