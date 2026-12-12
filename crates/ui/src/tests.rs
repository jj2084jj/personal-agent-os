use super::*;
use pao_client::TurnMetrics;
use pao_client::facade::{ActiveSessionVm, SessionSummaryVm};

const COMBINED_UI_SOURCES: &str = concat!(
    include_str!("helpers.rs"), "\n",
    include_str!("widgets.rs"), "\n",
    include_str!("employee_modal.rs"), "\n",
    include_str!("chat_view.rs"), "\n",
    include_str!("views.rs"), "\n",
    include_str!("settings_view.rs"), "\n",
    include_str!("admin_view.rs"), "\n",
    include_str!("sidebar.rs"), "\n",
    include_str!("lib.rs"),
);

fn req_with_tool(tool: &str) -> ApprovalRequest {
    ApprovalRequest {
        approval_id: Uuid::now_v7(),
        task_id: Uuid::now_v7(),
        tool: tool.to_string(),
        input: Default::default(),
        risk: Risk::Medium,
        action_hash: "0123456789abcdef0123456789abcdef".into(),
        expires_at: 0,
        warning: None,
    }
}

fn is_forbidden_ui_emoji_codepoint(cp: u32) -> bool {
    (0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp) || cp == 0xFE0F
}

#[test]
fn coinbase_design_tokens_match_design_md_and_ui_has_zero_emojis() {
    let light = DesignTokens::coinbase_light();
    assert!(!light.is_dark);
    assert_eq!(light.hex.surface_canvas, 0xffffff);
    assert_eq!(light.hex.surface_panel, 0xf7f7f7);
    assert_eq!(light.hex.surface_elevated, 0xffffff);
    assert_eq!(light.hex.surface_strong, 0xeef0f3);
    assert_eq!(light.hex.surface_user_bubble, 0xeef0f3);
    assert_eq!(light.hex.surface_code, 0xeef0f3);
    assert_eq!(light.hex.surface_sensitive, 0x0a0b0d);
    assert_eq!(light.hex.text_primary, 0x0a0b0d);
    assert_eq!(light.hex.text_secondary, 0x5b616e);
    assert_eq!(light.hex.text_muted, 0x7c828a);
    assert_eq!(light.hex.text_disabled, 0xa8acb3);
    assert_eq!(light.hex.text_inverse, 0xffffff);
    assert_eq!(light.hex.accent_primary, 0x0052ff);
    assert_eq!(light.hex.accent_active, 0x003ecc);
    assert_eq!(light.hex.accent_disabled, 0xa8b8cc);
    assert_eq!(light.hex.status_info, 0x0052ff);
    assert_eq!(light.hex.status_ok, 0x05b169);
    assert_eq!(light.hex.status_warn, 0xf4b000);
    assert_eq!(light.hex.status_danger, 0xcf202f);
    assert_eq!(light.hex.status_uncertain, 0x0a0b0d);
    assert_eq!(light.hex.border_subtle, 0xeef0f3);
    assert_eq!(light.hex.border_strong, 0xdee1e6);
    assert_eq!(light.hex.border_focus, 0x0052ff);

    let dark = DesignTokens::coinbase_dark();
    assert!(dark.is_dark);
    assert_eq!(dark.hex.surface_canvas, 0x0a0b0d);
    assert_eq!(dark.hex.surface_panel, 0x16181c);
    assert_eq!(dark.hex.surface_elevated, 0x16181c);
    assert_eq!(dark.hex.surface_strong, 0x22252b);
    assert_eq!(dark.hex.surface_user_bubble, 0x22252b);
    assert_eq!(dark.hex.surface_code, 0x22252b);
    assert_eq!(dark.hex.surface_sensitive, 0x0a0b0d);
    assert_eq!(dark.hex.text_primary, 0xffffff);
    assert_eq!(dark.hex.text_secondary, 0xa8acb3);
    assert_eq!(dark.hex.text_muted, 0x7c828a);
    assert_eq!(dark.hex.text_disabled, 0xa8acb3);
    assert_eq!(dark.hex.text_inverse, 0xffffff);
    assert_eq!(dark.hex.accent_primary, 0x0052ff);
    assert_eq!(dark.hex.accent_active, 0x003ecc);
    assert_eq!(dark.hex.accent_disabled, 0xa8b8cc);
    assert_eq!(dark.hex.status_info, 0x0052ff);
    assert_eq!(dark.hex.status_ok, 0x05b169);
    assert_eq!(dark.hex.status_warn, 0xf4b000);
    assert_eq!(dark.hex.status_danger, 0xcf202f);
    assert_eq!(dark.hex.status_uncertain, 0x0a0b0d);
    assert_eq!(dark.hex.border_subtle, 0x22252b);
    assert_eq!(dark.hex.border_strong, 0x32363f);
    assert_eq!(dark.hex.border_focus, 0x0052ff);

    assert_eq!(RADIUS_PILL, 100.0);
    assert_eq!(RADIUS_CARD_XL, 24.0);
    assert_eq!(RADIUS_CARD_LG, 16.0);
    assert_eq!(RADIUS_INPUT_MD, 12.0);
    assert_eq!(QR_SURFACE_LIGHT_HEX, 0xffffff);
    assert_eq!(QR_MODULE_DARK_HEX, 0x0a0b0d);

    assert_eq!(DesignTokens::resolve(AppearanceMode::Light, gpui::WindowAppearance::Dark), light);
    assert_eq!(DesignTokens::resolve(AppearanceMode::Dark, gpui::WindowAppearance::Light), dark);
    assert_eq!(DesignTokens::resolve(AppearanceMode::System, gpui::WindowAppearance::Dark), dark);
    assert_eq!(DesignTokens::resolve(AppearanceMode::System, gpui::WindowAppearance::Light), light);

    // Zero-emoji invariant across all `crates/ui/src/` source files.
    let ui_sources = [
        ("lib.rs", include_str!("lib.rs")),
            ("helpers.rs", include_str!("helpers.rs")),
            ("widgets.rs", include_str!("widgets.rs")),
            ("employee_modal.rs", include_str!("employee_modal.rs")),
            ("chat_view.rs", include_str!("chat_view.rs")),
            ("views.rs", include_str!("views.rs")),
            ("settings_view.rs", include_str!("settings_view.rs")),
            ("admin_view.rs", include_str!("admin_view.rs")),
            ("sidebar.rs", include_str!("sidebar.rs")),
        ("avatars.rs", include_str!("avatars.rs")),
        ("office.rs", include_str!("office.rs")),
        ("icons.rs", include_str!("icons.rs")),
        ("tokens.rs", include_str!("tokens.rs")),
        ("input.rs", include_str!("input.rs")),
        ("markdown.rs", include_str!("markdown.rs")),
        ("motion.rs", include_str!("motion.rs")),
        ("native_ios_input.rs", include_str!("native_ios_input.rs")),
        ("native_notifications.rs", include_str!("native_notifications.rs")),
    ];
    for (file, src) in ui_sources {
        for (line_no, line) in src.lines().enumerate() {
            for ch in line.chars() {
                let cp = ch as u32;
                assert!(
                    !is_forbidden_ui_emoji_codepoint(cp),
                    "forbidden emoji/pictogram U+{cp:04X} found in crates/ui/src/{file}:{}",
                    line_no + 1
                );
            }
        }
    }
}

#[test]
fn security_ux_forbids_session_approval_for_login_and_blog_publish() {
    assert!(!allows_session_approval(&req_with_tool("mcp__pao__browser_login")));
    assert!(!allows_session_approval(&req_with_tool("mcp__pao__browser_resume")));
    assert!(!allows_session_approval(&req_with_tool("mcp__pao__blog_publish")));
    assert!(allows_session_approval(&req_with_tool("Bash")));
    assert!(allows_session_approval(&req_with_tool("Write")));
    assert!(allows_session_approval(&req_with_tool("mcp__pao__blog_draft_save")));
    assert!(allows_session_approval(&req_with_tool("mcp__pao__workflow_run")));

    let mut force_git = req_with_tool("mcp__pao__git_run");
    force_git.input = r#"{"action":"push","args":["--force","origin","main"]}"#.parse().unwrap();
    assert!(!allows_session_approval(&force_git));

    let mut safe_git = req_with_tool("mcp__pao__git_run");
    safe_git.input = r#"{"action":"push","args":["origin","main"]}"#.parse().unwrap();
    assert!(allows_session_approval(&safe_git));
}

#[test]
fn friendly_approval_titles_map_known_and_unknown_tools() {
    assert_eq!(friendly_approval_title(&req_with_tool("Bash")).0, "터미널 명령 실행");
    for tool in ["Write", "Edit", "MultiEdit", "NotebookEdit"] {
        assert_eq!(friendly_approval_title(&req_with_tool(tool)).0, "파일 수정/저장");
    }
    assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__browser_login")).0, "계정 로그인 자동 입력");
    assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__blog_draft_save")).0, "블로그 임시저장");
    assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__blog_publish")).0, "블로그 최종 공개 발행");
    assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__workflow_run")).0, "멀티 에이전트 워크플로 실행");
    assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__git_run")).0, "Git 작업 실행 (Host 중계)");
    assert_eq!(friendly_approval_title(&req_with_tool("mcp__pao__pkg_install")).0, "패키지 설치 (Host 샌드박스)");
    assert_eq!(friendly_approval_title(&req_with_tool("CustomTool")).0, "CustomTool");
}

#[test]
fn model_label_and_ttl_and_unicode_truncation() {
    assert_eq!(model_display_label(None), "기본");
    assert_eq!(model_display_label(Some("")), "기본");
    assert_eq!(model_display_label(Some("sonnet")), "Sonnet");
    assert_eq!(model_display_label(Some("opus")), "Opus");
    assert_eq!(model_display_label(Some("haiku")), "Haiku");
    assert_eq!(model_display_label(Some("gemini-2.5-pro")), "Gemini 2.5 Pro");
    assert_eq!(model_display_label(Some("gpt-5-codex")), "GPT-5 Codex");
    assert_eq!(model_display_label(Some("claude-custom")), "claude-custom");
    assert!(models_for_agent(AgentKind::Agy).iter().any(|(_, m)| *m == Some("gemini-2.5-pro")));
    assert!(models_for_agent(AgentKind::Codex).iter().any(|(_, m)| *m == Some("gpt-5-codex")));

    assert_eq!(approval_ttl_hint(0), None);
    assert_eq!(approval_ttl_hint(1), Some("시간 만료됨 — 다시 요청하세요".into()));
    let future_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        + 120_000;
    let hint = approval_ttl_hint(future_ms).expect("future hint");
    assert!(hint.contains("분 남음"));

    assert_eq!(truncate_chars("가나다라마바사", 4), "가나다라…");
    assert_eq!(truncate_chars("짧음", 4), "짧음");
}

#[test]
fn localize_error_message_translates_known_english_errors_to_korean() {
    assert!(localize_error_message("unparseable message").contains("메시지 형식"));
    assert!(localize_error_message("host connection is not available").contains("호스트에 연결"));
    assert!(localize_error_message("no session is currently selected").contains("선택된 세션"));
    assert!(localize_error_message("failed to spawn codex: No such file or directory").contains("실행 파일"));
    assert!(localize_error_message("unauthorized").contains("권한"));
    assert!(
        localize_error_message(
            r#"API Error: 404 {"type":"error","error":{"type":"not_found_error","message":"model: gemini-2.5-pro"}}"#
        )
        .contains("404")
    );
    assert_eq!(localize_error_message("이미 한글 오류입니다"), "이미 한글 오류입니다");
}

#[test]
fn ux_auditor_regression_guards_pass() {
    let input_src = include_str!("input.rs");
    let markdown_src = include_str!("markdown.rs");
    let lib_full = COMBINED_UI_SOURCES;
    // Strip the unit-test tail so guard string literals don't match themselves.
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

    // 1. No vertical-collapse `.overflow_hidden()` in text/markdown blocks.
    assert!(
        !input_src.contains(".overflow_hidden()"),
        "input.rs must not use .overflow_hidden() (causes Taffy vertical collapse)"
    );
    assert!(
        !markdown_src.contains(".overflow_hidden()"),
        "markdown.rs must not use .overflow_hidden() (causes Taffy vertical collapse)"
    );

    // 2. Every floating popover & dim backdrop must occlude and stop scroll propagation.
    for popover_id in ["composer-favorites-tray", "composer-model-menu", "select-dim-backdrop"] {
        let needle = format!(".id(\"{popover_id}\")");
        let idx = lib_src.find(&needle).unwrap_or_else(|| panic!("missing floating popover `{popover_id}`"));
        let window_slice = &lib_src[idx..(idx + 1100).min(lib_src.len())];
        assert!(
            window_slice.contains(".occlude()"),
            "floating popover `{popover_id}` must call .occlude() to block scroll/pointer passthrough"
        );
        assert!(
            window_slice.contains(".on_scroll("),
            "floating popover `{popover_id}` must call .on_scroll(|_, _, cx| cx.stop_propagation())"
        );
    }
    let select_menu_idx =
        lib_src.find("select-menu-{key}").expect("missing floating select_dropdown menu `select-menu-{key}`");
    let select_menu_slice = &lib_src[select_menu_idx..(select_menu_idx + 1100).min(lib_src.len())];
    assert!(select_menu_slice.contains(".occlude()"), "select_dropdown menu must call .occlude()");
    assert!(select_menu_slice.contains(".on_scroll("), "select_dropdown menu must stop scroll propagation");

    // 3. Aside overlay must respect top safe area / notch inset.
    assert!(lib_src.contains("safe_top + px("), "aside_nav must apply safe_top inset padding below the notch");

    // 4. Native iOS composer bridge hooks must stay wired.
    for hook in [
        "native_ios_input::sync(",
        "native_ios_input::hide()",
        "native_ios_input::blur()",
        "native_ios_input::is_focused()",
        "native_ios_input::set_on_focus_change(",
    ] {
        assert!(lib_src.contains(hook), "missing iOS native composer hook `{hook}`");
    }

    // 5. Removed manual mode / inline composer custom model input must not regress back into the UI.
    for forbidden in ["composer-apply-custom-model", "새 세션 기본 모드:"] {
        assert!(!lib_src.contains(forbidden), "removed UI element `{forbidden}` regressed into lib.rs");
    }
}

#[test]
fn settings_accounts_card_uses_two_line_layout_and_mobile_full_width_refresh() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

    let sec5_idx =
        lib_src.find("// 5. 연결 · 허용 계정 요약 (읽기 전용)").expect("missing section 5 in settings_view");
    let sec5_end =
        lib_src[sec5_idx..].find(".children(accounts_list)").expect("missing accounts_list in section 5");
    let sec5 = &lib_src[sec5_idx..sec5_idx + sec5_end + 30];

    // 1) Each account item in section 5 must render in a vertical 2-line column (`flex_col()`), not a single wrapping row.
    assert!(
        sec5.contains("settings-account-row-") && sec5.contains(".flex_col()"),
        "section 5 account row must use a 2-line vertical flex_col() layout"
    );
    let purpose_idx = sec5.find("용도: {} · 허용 Origin: {}").expect("missing account purpose/origin line");
    let detail_start = sec5[..purpose_idx].rfind(".child(").expect("missing account detail child");
    let purpose_prefix = &sec5[detail_start..purpose_idx];
    assert!(
        !purpose_prefix.contains(".truncate()"),
        "section 5 account detail line must not force single-line .truncate() overflow"
    );

    // 2) On compact (mobile), the refresh button row stacks vertically and the refresh button takes full width.
    let refresh_start = sec5.find("현재 실행 권한:").expect("missing role summary before refresh row");
    let refresh_window = &sec5[refresh_start..];
    assert!(
        refresh_window.contains("\"refresh-settings-accounts\""),
        "missing refresh-settings-accounts button in section 5"
    );
    assert!(
        refresh_window.contains("flex_col().items_stretch()"),
        "section 5 refresh header must stack vertically on compact width"
    );
    assert!(
        refresh_window.contains(".when(compact, |b| b.w_full())"),
        "section 5 refresh accounts button must span full width on compact width"
    );
}

#[test]
fn session_list_moved_from_header_menu_into_aside_nav_below_settings() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

    // 1) Header must no longer render the compact "목록" button or separate show_sessions state.
    assert!(!lib_src.contains("\"목록\","), "header compact '목록' button must be removed");
    assert!(!lib_src.contains("show_sessions"), "obsolete show_sessions toggle must be removed");

    // 2) aside_nav must be scrollable, occluded, stop scroll propagation, and render the session list below "내설정".
    let aside_idx = lib_src.find("fn aside_nav(").expect("missing aside_nav");
    let render_idx = lib_src[aside_idx..].find("impl Render for ChatApp").expect("missing Render impl");
    let aside_src = &lib_src[aside_idx..aside_idx + render_idx];

    assert!(aside_src.contains(".overflow_y_scroll()"), "aside_nav must scroll vertically");
    assert!(aside_src.contains(".occlude()"), "aside_nav must occlude pointer/scroll behind drawer");
    assert!(aside_src.contains(".on_scroll("), "aside_nav must stop scroll propagation");

    let settings_item_idx = aside_src.find("\"내설정\"").expect("missing 내설정 nav item in aside_nav");
    let after_settings = &aside_src[settings_item_idx..];
    for needle in [
        "\"세션 목록\"",
        "session_search_input",
        "\"filter-all\"",
        "\"filter-busy\"",
        ".id(\"sessions\")",
        "\"긴급 중지 (모든 작업 취소)\"",
    ] {
        assert!(after_settings.contains(needle), "aside_nav must render `{needle}` below the 내설정 menu item");
    }
}

#[test]
fn clicking_outside_focused_input_blurs_text_input_and_ios_keyboard() {
    let input_full = include_str!("input.rs");
    let input_src = input_full.split("#[cfg(test)]").next().unwrap_or(input_full);
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

    assert!(
        input_src.contains("fn on_mouse_down_out("),
        "TextInput must define on_mouse_down_out to blur when clicking other elements"
    );
    assert!(
        input_src.contains(".on_mouse_down_out(cx.listener(Self::on_mouse_down_out))"),
        "TextInput::render must bind .on_mouse_down_out"
    );
    let blur_idx = input_src.find("fn on_mouse_down_out(").unwrap();
    let blur_end = input_src[blur_idx..].find("fn on_mouse_up(").expect("missing on_mouse_up");
    let blur_body = &input_src[blur_idx..blur_idx + blur_end];
    assert!(
        blur_body.contains("self.focus_handle.is_focused(window)") && blur_body.contains("window.blur(cx)"),
        "TextInput::on_mouse_down_out must guard focus and call window.blur(cx)"
    );

    let root_idx = lib_src.find(".id(\"pao-root\")").expect("missing pao-root");
    let root_end = lib_src[root_idx..].find(".on_action(").expect("missing on_action on pao-root");
    let root_slice = &lib_src[root_idx..root_idx + root_end];
    assert!(
        root_slice.contains(".capture_any_mouse_down(") && root_slice.contains("native_ios_input::blur()"),
        "pao-root must capture taps outside native iOS input to dismiss the keyboard/cursor"
    );
}

fn sample_provider(id: &str, display_name: &str, connected: bool, gate_ready: bool) -> ProviderStatusWire {
    ProviderStatusWire {
        id: id.to_string(),
        provider: "anthropic".to_string(),
        runtime: "cli".to_string(),
        billing: "subscription".to_string(),
        egress: "zero_retention".to_string(),
        gate_ready,
        gate_reason: (!gate_ready).then(|| "Unverified".to_string()),
        display_name: display_name.to_string(),
        default_model: "sonnet".to_string(),
        models: vec![
            ProviderModelWire {
                model_id: "sonnet".to_string(),
                label: "Sonnet".to_string(),
                verification: "verified".to_string(),
                failure_reason: None,
            },
            ProviderModelWire {
                model_id: "opus".to_string(),
                label: "Opus".to_string(),
                verification: "verified".to_string(),
                failure_reason: None,
            },
        ],
        connected,
        connection_reason: (!connected).then(|| "CLI 미설치".to_string()),
        quota: None,
    }
}

#[test]
fn composer_model_menu_hides_disconnected_providers_and_includes_auto_option() {
    let providers = vec![
        sample_provider("claude-cli", "Claude Code", true, true),
        sample_provider("codex-cli", "Codex CLI", false, true),
        sample_provider("agy-cli", "Antigravity (agy)", true, false),
    ];
    let visible = selectable_providers(&providers);
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, "claude-cli");

    let opts = provider_model_options(visible[0]);
    assert_eq!(opts[0].model_id, AUTO_MODEL_ID);
    assert_eq!(opts[0].label, AUTO_MODEL_OPTION_LABEL);
    assert_eq!(opts[0].verification, "verified");
    assert_eq!(opts.len(), 3);
    assert_eq!(model_display_label(Some(AUTO_MODEL_ID)), "Auto");
    assert_eq!(model_display_label(Some("AUTO")), "Auto");

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(lib_src.contains("selectable_providers("));
    assert!(lib_src.contains("provider_model_options("));
    assert!(lib_src.contains("연결된 AI 플랫폼이 없습니다 (AI 관리 > 프로바이더 확인)"));
    assert!(lib_src.contains("AUTO_MODEL_ID"));
}

#[test]
fn active_work_status_displays_running_model_and_activity_under_stream() {
    let mut vm = ActiveSessionVm {
        summary: SessionSummaryVm {
            id: Uuid::now_v7(),
            profile_id: Some("claude-cli".to_string()),
            agent: AgentKind::Claude,
            model: Some(AUTO_MODEL_ID.to_string()),
            workspace: PathBuf::from("/work"),
            title: None,
            mode: SessionMode::Orchestration,
            busy: true,
            pending_approvals: 0,
            cost_usd: 0.0,
            artifact_count: 0,
            notification: None,
            employee_id: None,
            progress: None,
        },
        items: vec![],
        has_more_history: false,
        total_items: 0,
        streaming: "작업 중".to_string(),
        task: None,
        artifacts: vec![],
        active_route: Some(RouteAttributionWire {
            role_id: "developer".to_string(),
            role_label: "개발자".to_string(),
            tier: "standard".to_string(),
            profile_id: "claude-cli".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            mode: "auto".to_string(),
            activity: Some("코드 분석 및 구현 중".to_string()),
            downgraded_from: None,
            cross_fallback_from: None,
        }),
        active_activity: Some("Read 실행 중 (crates/ui/src/lib.rs)".to_string()),
        assistant_routes: HashMap::new(),
        assistant_metrics: HashMap::new(),
        unified_workflows: vec![],
    };
    let (model_info, activity_info) = format_active_work_status(&vm);
    assert_eq!(model_info, "claude-cli · claude-sonnet-4-5 (개발자 · standard)");
    assert_eq!(activity_info, "자료 확인 중…");

    vm.active_route = None;
    vm.active_activity = None;
    vm.summary.profile_id = None;
    let (fallback_model, fallback_activity) = format_active_work_status(&vm);
    assert_eq!(fallback_model, "Claude · Auto");
    assert_eq!(fallback_activity, "작업 처리 중…");

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let pulse_idx = lib_src.find("\"thinking-dot-pulse\"").expect("missing thinking-dot-pulse");
    let status_idx = lib_src.find(".id(\"active-work-status\")").expect("missing active-work-status");
    assert!(status_idx > pulse_idx, "active-work-status must render below thinking-dot-pulse");
}

#[test]
fn assistant_message_displays_right_aligned_duration_and_tokens_and_route_badge() {
    assert_eq!(format_duration_compact(450), "450ms");
    assert_eq!(format_duration_compact(1800), "1.8s");
    assert_eq!(format_duration_compact(72_000), "1m 12s");

    assert_eq!(format_tokens_compact(0, 0), None);
    assert_eq!(format_tokens_compact(840, 400), Some("1,240 tok (in 840 · out 400)".to_string()));

    assert_eq!(format_turn_metrics_compact(&TurnMetrics::default()), None);
    assert_eq!(
        format_turn_metrics_compact(&TurnMetrics { elapsed_ms: Some(0), input_tokens: 0, output_tokens: 0 }),
        None
    );
    assert_eq!(
        format_turn_metrics_compact(&TurnMetrics { elapsed_ms: Some(1800), input_tokens: 840, output_tokens: 400 }),
        Some("1.8s · 1,240 tok (in 840 · out 400)".to_string())
    );

    let route = RouteAttributionWire {
        role_id: "developer".to_string(),
        role_label: "개발자".to_string(),
        tier: "standard".to_string(),
        profile_id: "codex-cli".to_string(),
        model: "gpt-5-codex".to_string(),
        mode: "auto".to_string(),
        activity: None,
        downgraded_from: Some("heavy".to_string()),
        cross_fallback_from: Some("claude-cli".to_string()),
    };
    let badge = format_route_badge_label(&route);
    assert!(badge.contains("개발자 · standard · gpt-5-codex"));
    assert!(badge.contains("하위 티어 폴백 (heavy)"));
    assert!(badge.contains("교차 전환 (claude-cli)"));

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let asst_idx = lib_src.find("Item::Assistant(text) =>").expect("missing Item::Assistant arm");
    let notice_idx = lib_src[asst_idx..].find("Item::Notice(text) =>").expect("missing Item::Notice arm");
    let asst_slice = &lib_src[asst_idx..asst_idx + notice_idx];
    assert!(asst_slice.contains("assistant-route-"));
    assert!(asst_slice.contains("assistant-metrics-"));
    assert!(asst_slice.contains(".justify_between()"));
}

#[test]
fn workflow_plan_card_and_admin_quota_and_routing_settings_exist_without_emojis() {
    let quota = ProviderQuotaStatusWire {
        supported: true,
        summary: "5시간 한도 78% 남음".to_string(),
        buckets: vec![ProviderQuotaBucketWire {
            label: "5h".to_string(),
            window: "5시간".to_string(),
            remaining_percent: Some(78),
            reset_at: Some("18:00".to_string()),
        }],
        pao_input_tokens: 1200,
        pao_output_tokens: 340,
        pao_cost_micros: 12_500,
        note: None,
    };
    let usage = format_pao_usage_line(&quota);
    assert!(usage.contains("입력 1,200 · 출력 340 토큰"));
    assert!(usage.contains("$0.0125"));

    let p1 = toggle_fallback_priority(&[], "claude-cli");
    assert_eq!(p1, vec!["claude-cli"]);
    let p2 = toggle_fallback_priority(&p1, "codex-cli");
    assert_eq!(p2, vec!["claude-cli", "codex-cli"]);
    let p3 = reorder_fallback_priority(&p2, "codex-cli", true);
    assert_eq!(p3, vec!["codex-cli", "claude-cli"]);
    let p4 = reorder_fallback_priority(&p3, "codex-cli", false);
    assert_eq!(p4, vec!["claude-cli", "codex-cli"]);
    let p5 = toggle_fallback_priority(&p4, "claude-cli");
    assert_eq!(p5, vec!["codex-cli"]);

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    for required in [
        "Item::WorkflowPlan",
        "\"작업 계획표\"",
        "Wave {}",
        "AppIntent::RespondWorkflowPlan",
        "\"승인되어 실행됨\"",
        "\"취소됨\"",
        "AppIntent::RefreshProviderQuotas",
        "\"잔여량 조회 중...\"",
        "\"잔여량 조회 미지원\"",
        "\"연결됨\"",
        "\"미연결\"",
        "\"Auto 모델 라우팅 설정\"",
        "\"pref-complex-plan-confirm\"",
        "\"pref-cross-platform-fallback\"",
        "기본 꺼짐 · 켠 경우에만 선택한 우선순위의 다른 승인·연결 AI로 맥락을 이어받아 전환합니다",
        "AppIntent::UpdateRoutingPreferences",
        "\"위로\"",
        "\"아래로\"",
    ] {
        assert!(lib_src.contains(required), "missing required UI contract token `{required}`");
    }

    for ch in lib_full.chars() {
        let cp = ch as u32;
        assert!(
            !is_forbidden_ui_emoji_codepoint(cp),
            "forbidden emoji/pictogram U+{cp:04X} found in crates/ui/src/lib.rs"
        );
    }
}

#[test]
fn sending_without_active_session_auto_creates_session_instead_of_blocking() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(
        !lib_src.contains("먼저 세션을 만드세요"),
        "composer send must auto-create a session instead of blocking with '먼저 세션을 만드세요'"
    );
    assert!(
        lib_src.contains("AppIntent::CreateSessionAndSend"),
        "composer send without an active session must dispatch AppIntent::CreateSessionAndSend"
    );
}

#[test]
fn quota_gauge_bar_calculates_used_and_output_ratios_and_renders_bars() {
    // Bucket gauge: remaining 78% => used 22% out of 100%.
    let (used, rem, ratio) = quota_bucket_gauge(Some(78)).expect("some remaining pct");
    assert_eq!(used, 22);
    assert_eq!(rem, 78);
    assert!((ratio - 0.22).abs() < 1e-5);

    // Clamps out-of-range values safely and omits bar when unknown.
    assert_eq!(quota_bucket_gauge(Some(120)), Some((0, 100, 0.0)));
    assert_eq!(quota_bucket_gauge(Some(0)), Some((100, 0, 1.0)));
    assert_eq!(quota_bucket_gauge(None), None);

    // PAO cumulative output-vs-total token gauge.
    assert_eq!(pao_token_output_gauge(0, 0), None);
    let (total, out_pct, out_ratio) = pao_token_output_gauge(750, 250).expect("non-zero tokens");
    assert_eq!(total, 1000);
    assert_eq!(out_pct, 25);
    assert!((out_ratio - 0.25).abs() < 1e-5);

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    for required in ["quota-gauge-", "pao-output-gauge-", "총량 대비 출력", "사용 {used}% / 100%"] {
        assert!(lib_src.contains(required), "missing quota gauge UI token `{required}`");
    }
}

#[test]
fn offline_banner_exposes_reconnect_paste_invite_button_for_mobile() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(
        lib_src.contains("reconnect-paste-invite"),
        "offline_banner must render a reconnect-paste-invite button when mobile connector is available"
    );
    assert!(
        lib_src.contains("초대 붙여넣기"),
        "offline_banner must display explicit Korean label '초대 붙여넣기' for mobile re-pairing"
    );
    assert!(
        lib_src.contains("connection_gen"),
        "App::attach must guard old event loops with a connection generation counter"
    );
}

#[test]
fn ai_office_three_tabs_aside_seven_menus_and_unified_card_have_zero_emojis() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let office_src = include_str!("office.rs");

    // 1. Aside navigation exposes AI Office with LucideIcon::Building2 and all 7 primary menus (`UX-03@3`).
    let aside_idx = lib_src.find("fn aside_nav(").expect("missing aside_nav");
    let render_idx = lib_src[aside_idx..].find("impl Render for ChatApp").expect("missing Render impl");
    let aside_src = &lib_src[aside_idx..aside_idx + render_idx];
    assert!(aside_src.contains("LucideIcon::Building2"), "aside_nav must render AI Office with Building2 icon");
    let primary_menus =
        ["\"대화\"", "\"AI 사무실\"", "\"승인함\"", "\"브라우저 관전\"", "\"결과물\"", "\"AI 관리\"", "\"내설정\""];
    let mut prev_pos = 0usize;
    for menu in primary_menus {
        let pos = aside_src.find(menu).unwrap_or_else(|| panic!("aside_nav missing menu {menu}"));
        assert!(pos >= prev_pos, "aside_nav menu {menu} out of expected order");
        prev_pos = pos;
    }

    // 2. AI Office 3-tab UI markers and zero forbidden emojis.
    for token in ["사무실", "업무 현황", "정기 업무", "live.feed", "하위 작업 추가", "pixel_room_avatar"]
    {
        assert!(office_src.contains(token), "office.rs missing required token `{token}`");
    }
    for (line_no, line) in office_src.lines().enumerate() {
        for ch in line.chars() {
            let cp = ch as u32;
            assert!(
                !is_forbidden_ui_emoji_codepoint(cp),
                "forbidden emoji/pictogram U+{cp:04X} found in crates/ui/src/office.rs:{}",
                line_no + 1
            );
        }
    }

    // 3. Parent chat renders collapsible unified_workflows card and batch_approval_notice.
    for token in [
        "unified_workflows",
        "ToggleWorkflowCardCollapsed",
        "batch_approval_notice",
        "representative_skill",
        "일괄 승인",
    ] {
        assert!(lib_src.contains(token), "lib.rs missing required unified workflow token `{token}`");
    }

    // 4. OwnerOnlyForbidden localizes cleanly to Korean.
    assert_eq!(localize_error_message(&FacadeError::OwnerOnlyForbidden.to_string()), "소유자 전용 기능입니다.");
}

#[test]
fn session_display_name_prefers_title_and_falls_back_to_new_chat_instead_of_device_id() {
    let base = SessionSummaryVm {
        id: Uuid::now_v7(),
        profile_id: None,
        agent: AgentKind::Claude,
        model: None,
        workspace: PathBuf::from("/Users/me/.pao/devices/5210bbb02cf4"),
        title: None,
        mode: SessionMode::Orchestration,
        busy: false,
        pending_approvals: 0,
        cost_usd: 0.0,
        artifact_count: 0,
        notification: None,
        employee_id: None,
        progress: None,
    };
    assert_eq!(session_display_name(&base), "새 대화");
    assert!(!session_display_name(&base).contains("5210bbb02cf4"));

    let mut blank = base.clone();
    blank.title = Some("   ".to_string());
    assert_eq!(session_display_name(&blank), "새 대화");

    let mut titled = base;
    titled.title = Some("네이버 블로그 주간 초안".to_string());
    assert_eq!(session_display_name(&titled), "네이버 블로그 주간 초안");
}

#[test]
fn aside_new_session_appears_after_session_search_input() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let aside_idx = lib_src.find("fn aside_nav(").expect("missing aside_nav");
    let render_idx = lib_src[aside_idx..].find("impl Render for ChatApp").expect("missing Render impl");
    let aside_src = &lib_src[aside_idx..aside_idx + render_idx];

    let search_idx = aside_src.find("session_search_input").expect("missing session_search_input in aside_nav");
    let new_session_idx = aside_src.find("\"aside-new-session\"").expect("missing aside-new-session in aside_nav");
    let filter_all_idx = aside_src.find("\"filter-all\"").expect("missing filter-all in aside_nav");
    let nav_heading_idx = aside_src.find("\"탐색\"").expect("missing 탐색 heading in aside_nav");

    assert!(
        search_idx < new_session_idx && new_session_idx < filter_all_idx,
        "aside-new-session must appear directly below session_search_input and above filter-all"
    );
    // Ensure aside-new-session is not rendered above the navigation heading in the root container.
    let root_nav_section = &aside_src[aside_src.find(".id(\"aside-nav\")").expect("missing aside-nav id")..];
    let root_heading_idx = root_nav_section.find("\"탐색\"").expect("missing 탐색 in root aside-nav");
    assert!(
        !root_nav_section[..root_heading_idx].contains("aside-new-session"),
        "aside-new-session must be removed from the top of aside-nav above 탐색"
    );
    let _ = nav_heading_idx;
}

#[test]
fn office_ui_supports_per_device_read_only_and_manage_controls() {
    assert_eq!(office_access_label(OfficeAccessLevel::Off), "차단");
    assert_eq!(office_access_label(OfficeAccessLevel::ReadOnly), "읽기 전용");
    assert_eq!(office_access_label(OfficeAccessLevel::Manage), "관리 허용");

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let office_src = include_str!("office.rs");

    for token in [
        "AppIntent::SetDeviceOfficeAccess",
        "OfficeAccessLevel::Off",
        "OfficeAccessLevel::ReadOnly",
        "OfficeAccessLevel::Manage",
        "\"AI 사무실 권한\"",
    ] {
        assert!(lib_src.contains(token), "lib.rs missing ORCH-15 device office access token `{token}`");
    }

    for token in [
        "snap.office_access.can_read()",
        "snap.office_access.can_manage()",
        "이 기기에는 AI 사무실 접근 권한이 차단되어 있습니다. Mac의 AI 관리 → 기기에서 이 기기의 권한(읽기 전용 또는 관리 허용)을 켜면 바로 열립니다.",
        "읽기 전용 권한으로 AI 사무실을 보고 있습니다. 방·업무·정기 업무 관리는 Mac의 AI 관리 → 기기에서 '관리 허용'으로 바꾸면 사용할 수 있습니다.",
    ] {
        assert!(office_src.contains(token), "office.rs missing ORCH-15@2 token `{token}`");
    }
    assert!(
        !office_src.contains("office-schedule-owner-only-notice"),
        "office.rs must remove owner-only schedule notice once Manage devices can edit schedules (ORCH-15@2)"
    );
    assert!(
        !office_src.contains(".when(snap.is_owner,"),
        "office.rs room/task/schedule mutation controls must gate on can_manage"
    );
}

#[test]
fn preview_two_lines_collapses_long_korean_and_multiline_text_without_losing_short_text() {
    // Short single-line and 2-line texts remain untouched and not truncated.
    assert_eq!(preview_two_lines("", 38), (String::new(), false));
    assert_eq!(preview_two_lines("   \n  ", 38), (String::new(), false));
    assert_eq!(
        preview_two_lines("성수동 카페 후기 초안 작성해줘", 38),
        ("성수동 카페 후기 초안 작성해줘".into(), false)
    );
    assert_eq!(
        preview_two_lines("첫째 줄 요약입니다.\n둘째 줄 요약입니다.", 38),
        ("첫째 줄 요약입니다.\n둘째 줄 요약입니다.".into(), false)
    );
    // Trailing newline alone does not count as a 3rd visible line.
    assert_eq!(preview_two_lines("첫째 줄\n둘째 줄\n\n", 38), ("첫째 줄\n둘째 줄".into(), false));

    // 3+ explicit lines collapse to 2 lines while preserving the newline between line 1 and line 2.
    let three_lines = "실패 원인: 네이버 로그인 세션 만료\n조치 방법: 브라우저에서 재로그인\n추가 로그: HTTP 401";
    let (preview, truncated) = preview_two_lines(three_lines, 38);
    assert!(truncated);
    assert_eq!(preview, "실패 원인: 네이버 로그인 세션 만료\n조치 방법: 브라우저에서 재로그인…");
    assert!(preview.contains('\n'), "explicit newline between lines 1 and 2 must be preserved");

    // Long single-line Korean string (> 2 * width chars) truncates cleanly on UTF-8 char boundaries.
    let long_korean = "가".repeat(90);
    let (preview_long, truncated_long) = preview_two_lines(&long_korean, 38);
    assert!(truncated_long);
    assert!(preview_long.ends_with('…'));
    assert_eq!(preview_long.chars().count(), 38 * 2);

    // Exact 2 * width chars fits without truncation.
    let exact_two = "나".repeat(76);
    assert_eq!(preview_two_lines(&exact_two, 38), (exact_two.clone(), false));

    // Line 1 short + line 2 longer than width truncates line 2 within width chars and keeps newline.
    let mixed = format!("제목 요약\n{}", "다".repeat(50));
    let (preview_mixed, truncated_mixed) = preview_two_lines(&mixed, 38);
    assert!(truncated_mixed);
    let mut lines = preview_mixed.split('\n');
    assert_eq!(lines.next(), Some("제목 요약"));
    let second = lines.next().expect("second line must exist");
    assert!(second.ends_with('…'));
    assert_eq!(second.chars().count(), 38);
    assert!(lines.next().is_none());
}

#[test]
fn office_and_chat_support_two_line_expand_collapse_and_no_double_plus_buttons() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let office_src = include_str!("office.rs");

    // Chat user bubble uses preview_two_lines + expanded_chat_prompts + chat-prompt-toggle-{i}.
    for token in
        ["expanded_chat_prompts", "preview_two_lines(text,", "chat-prompt-toggle-{i}", "\"더 보기\"", "\"접기\""]
    {
        assert!(lib_src.contains(token), "lib.rs missing UX-09 chat collapsible token `{token}`");
    }

    // Office task summary & schedule prompt use preview_two_lines + toggle buttons.
    for token in [
        "expanded_task_summaries",
        "expanded_schedule_prompts",
        "office-task-summary-toggle-",
        "office-sched-prompt-toggle-",
        "crate::preview_two_lines(&task.summary,",
        "crate::preview_two_lines(&sched.prompt,",
        "\"새 방 추가\"",
        "\"새 업무\"",
        "\"새 정기 업무\"",
    ] {
        assert!(office_src.contains(token), "office.rs missing UX-09 / ORCH-15@2 token `{token}`");
    }

    // Duplicate '+' labels next to LucideIcon::Plus must never appear in office.rs.
    for forbidden in ["\"+ 새 방 추가\"", "\"+ 새 업무\"", "\"+ 새 정기 업무\""] {
        assert!(
            !office_src.contains(forbidden),
            "office.rs must not duplicate '+' alongside LucideIcon::Plus: found {forbidden}"
        );
    }
}

#[test]
fn awaiting_review_workflow_card_renders_confirm_and_ask_buttons() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);

    for token in [
        "unified-workflow-review-actions-",
        "wf-review-confirm-",
        "wf-review-ask-",
        "\"확인\"",
        "\"질문하기\"",
        "AppIntent::ResolveWorkflowReview",
    ] {
        assert!(lib_src.contains(token), "lib.rs missing awaiting_review action token `{token}`");
    }
}

#[test]
fn employee_subtasks_notifications_and_gauge_tokens_present_without_emoji() {
    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    let office_src = include_str!("office.rs");

    for token in [
        "RequestEmployeeDraftFromChat",
        "in_app_alert_banner",
        "take_pending_os_notifications",
        "render_progress_gauge",
        "SessionNotificationBadge::NeedsInput",
        "SessionNotificationBadge::CompletedUnread",
        "avatar_picker",
        "subtask_list_editor",
    ] {
        assert!(lib_src.contains(token), "lib.rs missing UX-11/UX-12/ORCH-18 token `{token}`");
    }
    for token in ["pixel_employee_avatar", "render_progress_gauge", "schedule_subtasks"] {
        assert!(office_src.contains(token), "office.rs missing UX-11/ORCH-18 token `{token}`");
    }
}

#[test]
fn ios_native_composer_hides_for_all_modals_and_subtasks_use_multiline_scroll() {
    assert!(compute_show_native_composer(true, false, false, false, false, false, false, true));
    assert!(!compute_show_native_composer(false, false, false, false, false, false, false, true));
    assert!(!compute_show_native_composer(true, true, false, false, false, false, false, true));
    assert!(!compute_show_native_composer(true, false, true, false, false, false, false, true));
    assert!(!compute_show_native_composer(true, false, false, true, false, false, false, true));
    assert!(!compute_show_native_composer(true, false, false, false, true, false, false, true));
    assert!(!compute_show_native_composer(true, false, false, false, false, true, false, true));
    assert!(!compute_show_native_composer(true, false, false, false, false, false, true, true));
    assert!(!compute_show_native_composer(true, false, false, false, false, false, false, false));

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(lib_src.contains("should_show_native_composer()"));
    assert!(lib_src.contains("self.multiline_field("));
    let mf_idx = lib_src.find("pub(crate) fn multiline_field(").expect("multiline_field must exist");
    let mf_slice = &lib_src[mf_idx..(mf_idx + 900).min(lib_src.len())];
    assert!(!mf_slice.contains("overflow_y_scroll()"), "multiline_field must auto-grow without nested scroll");
    assert!(lib_src.contains("AppIntent::SetDeviceLocalCliControl"));
    assert!(lib_src.contains("AppIntent::LoadLocalWorkspaces"));
    assert!(lib_src.contains("ws-preset-"));
    assert!(lib_src.contains("ws-recent-"));
}

#[test]
fn chat_model_menu_scopes_models_to_selected_platform_and_sanitizes_mismatched_models() {
    let mut google = sample_provider("google-direct", "Google Direct", true, true);
    google.provider = "google".to_string();
    google.default_model = "gemini-2.5-pro".to_string();
    google.models = vec![
        ProviderModelWire {
            model_id: "gemini-2.5-pro".to_string(),
            label: "Gemini 2.5 Pro".to_string(),
            verification: "verified".to_string(),
            failure_reason: None,
        },
        ProviderModelWire {
            model_id: "claude-sonnet-4-5".to_string(),
            label: "Claude leak".to_string(),
            verification: "verified".to_string(),
            failure_reason: None,
        },
    ];
    assert_eq!(provider_agent_kind(&google), AgentKind::Agy);
    let google_opts = provider_model_options(&google);
    assert_eq!(google_opts.len(), 2);
    assert_eq!(google_opts[0].model_id, AUTO_MODEL_ID);
    assert_eq!(google_opts[1].model_id, "gemini-2.5-pro");

    let mut agy = sample_provider("agy-cli", "Antigravity CLI (agy)", true, true);
    agy.provider = "google".to_string();
    agy.default_model = "gemini-4-neon-high".to_string();
    agy.models = vec![
        ProviderModelWire {
            model_id: "gemini-4-neon-high".to_string(),
            label: "Gemini 4 Neon (High)".to_string(),
            verification: "verified".to_string(),
            failure_reason: None,
        },
        ProviderModelWire {
            model_id: "claude-opus-5-5-high".to_string(),
            label: "Claude Opus 5.5 (High)".to_string(),
            verification: "verified".to_string(),
            failure_reason: None,
        },
        ProviderModelWire {
            model_id: "claude-sonnet-5-5-high".to_string(),
            label: "Claude Sonnet 5.5 (High)".to_string(),
            verification: "verified".to_string(),
            failure_reason: None,
        },
    ];
    let agy_opts = provider_model_options(&agy);
    assert_eq!(agy_opts.len(), 4);
    assert!(agy_opts.iter().any(|m| m.model_id == "claude-opus-5-5-high"));
    assert!(agy_opts.iter().any(|m| m.model_id == "claude-sonnet-5-5-high"));
    assert_eq!(
        sanitized_model_for_chat(Some("claude-opus-5-5-high"), Some(&agy), AgentKind::Agy),
        Some("claude-opus-5-5-high")
    );

    let mut codex = sample_provider("codex-cli", "Codex CLI", true, true);
    codex.provider = "openai".to_string();
    codex.default_model = "o3".to_string();
    codex.models = vec![ProviderModelWire {
        model_id: "o3".to_string(),
        label: "o3".to_string(),
        verification: "verified".to_string(),
        failure_reason: None,
    }];
    assert_eq!(provider_agent_kind(&codex), AgentKind::Codex);
    assert_eq!(sanitized_model_for_chat(Some("claude-sonnet-4-5"), Some(&codex), AgentKind::Codex), None);
    assert_eq!(sanitized_model_for_chat(Some("o3"), Some(&codex), AgentKind::Codex), Some("o3"));
    assert_eq!(sanitized_model_for_chat(Some("gemini-2.5-pro"), None, AgentKind::Claude), None);
    assert_eq!(sanitized_model_for_chat(Some(AUTO_MODEL_ID), Some(&codex), AgentKind::Codex), Some(AUTO_MODEL_ID));

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(!lib_src.contains("settings-create-session"), "settings must not contain session_create_card");
    assert!(!lib_src.contains("pref-def-agent"), "settings must not contain execution_card");
    assert!(lib_src.contains("pref-test-notif"), "settings must contain test notification button");
    assert!(lib_src.contains("aside-workspace-toggle"), "aside_nav must host local workspace picker toggle");
    assert!(lib_src.contains("composer-platform-tab-"), "composer model menu must use single-platform tabs");
}

#[test]
fn mobile_alert_banner_attachments_and_toolbar_prevent_overflow() {
    assert_eq!(
        display_attachment_name(Path::new(
            "/tmp/clipflow-uploads/upl_5a5530e00e0845f196db1234567890ab_01937c8b-1234-7000-8000-000000000001_IMG_1024.mov"
        )),
        "IMG_1024.mov"
    );
    assert_eq!(
        display_attachment_name(Path::new("/tmp/uploads/upl_0123456789abcdef0123456789abcdef_샘플_사진.png")),
        "샘플_사진.png"
    );
    assert_eq!(
        display_attachment_name(Path::new("/tmp/01937c8b-1234-7000-8000-000000000001_demo.jpg")),
        "demo.jpg"
    );
    assert_eq!(display_attachment_name(Path::new("/Users/example/Desktop/demo.mp4")), "demo.mp4");

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(lib_src.contains("display_attachment_name(path)"));
    assert!(lib_src.contains("overflow_y_scroll()"));
    assert!(lib_src.contains("when(compact, |d| d.flex_1().min_w_0())"));
}

#[test]
fn tc05_running_and_paused_employee_bar_scoped_to_active_session_and_labeled() {
    let sid_a = Uuid::now_v7();
    let sid_b = Uuid::now_v7();
    let emp = OfficeScheduleWire {
        id: "emp-1".into(),
        room_id: "marketing-room".into(),
        name: "리서치 직원".into(),
        prompt: "조사".into(),
        representative_skill: None,
        cron_expr: "0 9 * * *".into(),
        enabled: false,
        last_run_at: None,
        next_run_at: None,
        last_status: Some("paused".into()),
        last_task_id: None,
        avatar_key: "emp-writer".into(),
        subtasks: Vec::new(),
        favorite: false,
        is_running: true,
        completed_steps: 0,
        total_steps: 2,
        active_session_id: Some(sid_a),
        active_step_title: Some("자료 수집".into()),
        experimental: false,
        kill_date: None,
        target_success_rate_pct: None,
        eval_summary: None,
    };
    assert!(should_show_running_employee_in_session(&emp, Some(sid_a)));
    assert!(!should_show_running_employee_in_session(&emp, Some(sid_b)));
    assert!(!should_show_running_employee_in_session(&emp, None));

    assert_eq!(
        running_employee_bar_label("리서치 직원", "자료 수집", true, false),
        "리서치 직원 일시 중지 (대화 입력 시 재개) · 자료 수집"
    );
    assert_eq!(
        running_employee_bar_label("리서치 직원", "자료 수집", false, true),
        "리서치 직원 (확인 필요) · 자료 수집"
    );
    assert_eq!(
        running_employee_bar_label("리서치 직원", "자료 수집", false, false),
        "리서치 직원 작업 중 · 자료 수집"
    );

    let lib_full = COMBINED_UI_SOURCES;
    let lib_src = lib_full.split("#[cfg(test)]").next().unwrap_or(lib_full);
    assert!(lib_src.contains("settings-api-keys-card"), "settings must contain Direct API keys card");
    for pid in ["anthropic-direct", "google-direct", "raon-direct", "openai-direct"] {
        assert!(lib_src.contains(pid), "settings API keys card must include {pid}");
    }
}

#[test]
fn tc06_provider_labels_session_sync_and_connected_draft_default() {
    let make_provider = |id: &str, provider: &str, name: &str, connected: bool| ProviderStatusWire {
        id: id.into(),
        provider: provider.into(),
        runtime: "api".into(),
        billing: "metered".into(),
        egress: "cloud".into(),
        gate_ready: connected,
        gate_reason: None,
        display_name: name.into(),
        default_model: String::new(),
        models: Vec::new(),
        connected,
        connection_reason: None,
        quota: None,
    };
    let providers = vec![
        make_provider("claude-cli", "anthropic", "Claude Code", false),
        make_provider("agy-cli", "antigravity", "Antigravity CLI (agy)", true),
        make_provider("raon-direct", "openai", "Krafton Raon API", true),
    ];

    // 1. Profile display label prefers profile_id (raon-direct -> Krafton Raon API, not Codex CLI)
    assert_eq!(profile_display_label(Some("raon-direct"), AgentKind::Codex), "Krafton Raon API");
    assert_eq!(profile_display_label(Some("google-direct"), AgentKind::Agy), "Google Gemini API");
    assert_eq!(profile_display_label(None, AgentKind::Codex), "Codex CLI");

    // 2. Existing session with profile_id == None NEVER inherits local draft_profile_id
    let (agent, pid) = resolve_composer_provider(
        Some((AgentKind::Codex, None)),
        AgentKind::Codex,
        Some("raon-direct"),
        Some(&providers),
    );
    assert_eq!(agent, AgentKind::Codex);
    assert_eq!(pid, "codex-cli");

    // Existing session with explicit profile_id preserves it across devices
    let (agent, pid) = resolve_composer_provider(
        Some((AgentKind::Codex, Some("raon-direct"))),
        AgentKind::Claude,
        None,
        Some(&providers),
    );
    assert_eq!(agent, AgentKind::Codex);
    assert_eq!(pid, "raon-direct");

    // 3. New draft chat never defaults to disconnected Claude; picks first connected provider
    let (draft_agent, draft_pid) =
        resolve_draft_provider(AgentKind::Claude, None, Some(&providers));
    assert_eq!(draft_agent, AgentKind::Agy);
    assert_eq!(draft_pid.as_deref(), Some("agy-cli"));

    // Disconnected draft_profile_id falls back to first connected provider
    let (draft_agent, draft_pid) =
        resolve_draft_provider(AgentKind::Claude, Some("claude-cli"), Some(&providers));
    assert_eq!(draft_agent, AgentKind::Agy);
    assert_eq!(draft_pid.as_deref(), Some("agy-cli"));

    // Connected draft_profile_id is preserved
    let (draft_agent, draft_pid) =
        resolve_draft_provider(AgentKind::Claude, Some("raon-direct"), Some(&providers));
    assert_eq!(draft_agent, AgentKind::Codex);
    assert_eq!(draft_pid.as_deref(), Some("raon-direct"));
}
