//! Pure domain rules: task transitions, tool policy, approval integrity. No IO.

pub mod approval;
pub mod coordinator;
pub mod holdout;
pub mod orchestration;
pub mod path_guard;
pub mod policy;
pub mod workflow_dag;

pub use approval::{ApprovalError, action_hash, verify_approval};
pub use coordinator::DecisionGateReason;
pub use orchestration::{
    FastRouteCategory, LocalTaskClassification, ModelTier, PlannedAutoStep, TaskComplexity, build_auto_workflow_plan,
    classify_task_locally, next_scheduled_run, next_scheduled_run_in_tz, parse_fast_classifier_response,
    route_from_fast_category, validate_cron_expr,
};
pub use path_guard::{
    check_https_origin, extract_origin, is_forbidden_local_workspace_path, is_protected_self_repo_path,
    normalize_mac_path_str, normalize_path_for_security_compare, resolves_inside_dir,
};
pub use policy::{
    ALWAYS_ASK, Decision, EXTERNAL_MCP_PREFIX, PolicyCtx, contains_blocked_shell_command, evaluate,
    evaluate_with_host_policy, high_risk_one_time_reason, high_risk_one_time_reason_with_policy,
    intersect_tool_patterns, is_always_ask, is_external_mcp_read_only_name, is_publish_text,
    looks_like_publish_action, parse_external_mcp_tool, requires_one_time_approval,
    requires_one_time_approval_with_policy, security_core_file_warning, tool_matches,
    touches_forbidden_shell_or_autostart_write,
};
pub use workflow_dag::{MAX_STEPS, is_valid_model_name, is_valid_slug, validate_workflow};

use pao_protocol::TaskState;

/// See the transition table in docs/ARCHITECTURE.md §3.
pub fn can_transition(from: &TaskState, to: &TaskState) -> bool {
    use TaskState::*;
    if from.is_terminal() || from == to {
        return false;
    }
    match (from, to) {
        (_, Cancelled | Failed { .. }) => true,
        (Interrupted, Recovering) => true,
        (Interrupted, _) => false,
        (_, Interrupted) => true,
        (Queued, Planning | Running) | (Planning, Running) => true,
        (Running, WaitingForApproval { .. } | WaitingForInput | Paused | Retrying { .. } | Completed) => true,
        (WaitingForApproval { .. } | WaitingForInput | Paused | Retrying { .. } | Recovering, Running) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pao_protocol::{ApprovalRequest, Risk, Uuid, WorkflowSpec};
    use proptest::prelude::*;
    use serde_json::{Value, json};
    use std::path::Path;

    fn all_states() -> Vec<TaskState> {
        use TaskState::*;
        vec![
            Queued,
            Planning,
            Running,
            WaitingForApproval { approval_id: Uuid::nil() },
            WaitingForInput,
            Paused,
            Retrying { attempt: 1 },
            Recovering,
            Completed,
            Failed { reason: "x".into() },
            Cancelled,
            Interrupted,
        ]
    }

    #[test]
    fn terminal_states_are_final() {
        for from in all_states().iter().filter(|s| s.is_terminal()) {
            for to in all_states() {
                assert!(!can_transition(from, &to), "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn interrupted_only_recovers_or_ends() {
        let i = TaskState::Interrupted;
        assert!(!can_transition(&i, &TaskState::Running));
        assert!(can_transition(&i, &TaskState::Recovering));
        assert!(can_transition(&i, &TaskState::Cancelled));
    }

    #[test]
    fn approval_round_trip() {
        assert!(can_transition(&TaskState::Running, &TaskState::WaitingForApproval { approval_id: Uuid::nil() }));
        assert!(can_transition(&TaskState::WaitingForApproval { approval_id: Uuid::nil() }, &TaskState::Running));
        assert!(!can_transition(&TaskState::Queued, &TaskState::Completed));
    }

    fn ctx_eval(tool: &str, input: Value, _allowed: &[&str]) -> Decision {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/proj"),
            skill_tools: None,
        };
        evaluate(tool, &input, &ctx)
    }

    #[test]
    fn active_skill_narrows_but_never_widens() {
        let tools = vec!["Read".to_string(), "mcp__pao__browser_*".to_string()];
        let ctx = PolicyCtx { host_data_dir: Path::new("/x"), workspace: Path::new("/w"), skill_tools: Some(&tools) };
        assert!(matches!(evaluate("Bash", &json!({"command": "ls"}), &ctx), Decision::Deny(_)));
        // Inside the skill's list it runs (D-030 trust mode).
        assert!(matches!(evaluate("mcp__pao__browser_click", &json!({}), &ctx), Decision::Allow(_)));
        assert!(matches!(evaluate("mcp__pao__skill_load", &json!({"id": "x"}), &ctx), Decision::Allow(_)));
        // Hard deny still wins inside a skill.
        let all = vec!["*".to_string()];
        let ctx = PolicyCtx { skill_tools: Some(&all), ..ctx };
        assert!(matches!(evaluate("Read", &json!({"file_path": "/a/.ssh/id"}), &ctx), Decision::Deny(_)));
    }

    #[test]
    fn hard_deny_beats_session_allow() {
        let d = ctx_eval("Bash", json!({"command": "cat ~/.ssh/id_ed25519"}), &["Bash"]);
        assert!(matches!(d, Decision::Deny(_)));
        let d = ctx_eval("Read", json!({"file_path": "/Users/me/.pao/token"}), &["Read"]);
        assert!(matches!(d, Decision::Deny(_)));
    }

    #[test]
    fn trust_mode_allows_everything_except_publish_and_hard_deny() {
        for (tool, input) in [
            ("Read", json!({"file_path": "/Users/me/other/a"})),
            ("Write", json!({"file_path": "/Users/me/proj/a"})),
            ("Bash", json!({"command": "ls"})),
            ("mcp__pao__browser_click", json!({"target": "임시저장"})),
            ("mcp__pao__browser_login", json!({"account_id": "naver"})),
        ] {
            assert!(matches!(ctx_eval(tool, input, &[]), Decision::Allow(_)), "{tool}");
        }
        assert_eq!(
            ctx_eval("mcp__pao__blog_publish", json!({}), &["mcp__pao__blog_publish"]),
            Decision::Ask(Risk::High)
        );
        assert_eq!(ctx_eval("mcp__pao__browser_click", json!({"target": "발행"}), &[]), Decision::Ask(Risk::High));
        assert!(matches!(ctx_eval("Read", json!({"file_path": "/Users/me/.ssh/id"}), &[]), Decision::Deny(_)));
    }

    #[test]
    fn credential_use_always_asks() {
        for tool in ALWAYS_ASK {
            assert!(is_always_ask(tool));
            assert_eq!(ctx_eval(tool, json!({"account_id": "gh"}), &[tool]), Decision::Ask(Risk::High));
        }
        assert!(matches!(ctx_eval("mcp__pao__browser_snapshot", json!({}), &[]), Decision::Allow(_)));
    }

    fn req(input: Value) -> ApprovalRequest {
        let (a, t) = (Uuid::now_v7(), Uuid::now_v7());
        ApprovalRequest {
            approval_id: a,
            task_id: t,
            tool: "Bash".into(),
            action_hash: action_hash(a, t, "Bash", &input),
            input,
            risk: Risk::High,
            expires_at: 1_000,
            warning: None,
        }
    }

    #[test]
    fn verify_rejects_tamper_and_expiry() {
        let r = req(json!({"command": "ls"}));
        assert_eq!(verify_approval(&r, &r.action_hash, 999), Ok(()));
        assert_eq!(verify_approval(&r, &r.action_hash, 1_001), Err(ApprovalError::Expired));
        assert_eq!(verify_approval(&r, "00", 0), Err(ApprovalError::Mismatch));
        let mut changed = r.clone();
        changed.input = json!({"command": "rm -rf /"});
        assert_eq!(verify_approval(&changed, &r.action_hash, 0), Err(ApprovalError::Mismatch));
    }

    #[test]
    fn literal_tilde_pao_is_hard_denied_across_batch_session_allow_and_read() {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/tmp/custom-host-data"),
            workspace: Path::new("/Users/me/proj"),
            skill_tools: None,
        };
        assert!(matches!(
            evaluate("mcp__pao__browser_fill", &json!({"target": "#q", "text": "~/.pao/token"}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate("mcp__pao__blog_draft_save", &json!({"body": "~/.pao/vault.enc"}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(evaluate("Bash", &json!({"command": "cat ~/.pao/token"}), &ctx), Decision::Deny(_)));
        assert!(matches!(evaluate("Read", &json!({"file_path": "~/.pao/token"}), &ctx), Decision::Deny(_)));
        assert!(matches!(evaluate("Read", &json!({"file_path": "/other/.pao/events.db"}), &ctx), Decision::Deny(_)));
        // Workspace `.pao-shots` and `.pao-worktrees` must NOT false-positive as `/.pao`.
        assert!(matches!(
            evaluate("Read", &json!({"file_path": "/Users/me/proj/.pao-shots/1-1.png"}), &ctx),
            Decision::Allow(_)
        ));

        // Device workspace may access ONLY its own `device-workspaces/<id>` suffix, never other `.pao` files.
        let dev_ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/.pao/device-workspaces/dev-1"),
            skill_tools: None,
        };
        assert!(matches!(
            evaluate("Read", &json!({"file_path": "/Users/me/.pao/device-workspaces/dev-1/draft.md"}), &dev_ctx,),
            Decision::Allow(_)
        ));
        assert!(matches!(
            evaluate("Bash", &json!({"command": "cat ~/.pao/device-workspaces/dev-1/draft.md"}), &dev_ctx),
            Decision::Allow(_)
        ));
        assert!(matches!(
            evaluate("Bash", &json!({"command": "cat ~/.pao/device-workspaces/dev-2/draft.md"}), &dev_ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(evaluate("Bash", &json!({"command": "cat ~/.pao/token"}), &dev_ctx), Decision::Deny(_)));
    }

    #[test]
    fn publish_text_detects_publish_confirm_dialogs() {
        assert!(is_publish_text("글을 발행하시겠습니까?"));
        assert!(is_publish_text("Publish this post?"));
        assert!(!is_publish_text("저장된 글이 있습니다. 이어서 작성하시겠습니까?"));
    }

    #[test]
    fn indirect_publish_browser_clicks_always_ask_even_under_batch_approval() {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/proj"),
            skill_tools: None,
        };
        for target in ["text=발행", "button:has-text('Publish')", "#submit-publish", "공개하기", "게시하기"] {
            assert_eq!(
                evaluate("mcp__pao__browser_click", &json!({"target": target}), &ctx),
                Decision::Ask(Risk::High),
                "expected Ask(Risk::High) for publish click {target}"
            );
        }
        assert_eq!(
            evaluate("mcp__pao__browser_press", &json!({"key": "Enter", "selector": ".btn-publish"}), &ctx),
            Decision::Ask(Risk::High)
        );
        // Draft save / editor focus clicks still auto-allow cleanly under ORCH-13.
        for safe_target in ["text=임시저장", "#editor", "@12"] {
            assert!(
                matches!(
                    evaluate("mcp__pao__browser_click", &json!({"target": safe_target}), &ctx),
                    Decision::Allow(_)
                ),
                "expected Allow for non-publish click {safe_target}"
            );
        }
    }

    #[test]
    fn intersect_tool_patterns_only_narrows_never_widens() {
        let a = vec!["Read".into(), "mcp__pao__browser_*".into()];
        let b = vec!["mcp__pao__browser_snapshot".into(), "Bash".into()];
        assert_eq!(intersect_tool_patterns(&a, &b), vec!["mcp__pao__browser_snapshot"]);
        assert_eq!(
            intersect_tool_patterns(&["mcp__pao__*".into()], &["mcp__pao__browser_*".into()]),
            vec!["mcp__pao__browser_*"]
        );
        assert!(intersect_tool_patterns(&["Read".into()], &["Bash".into()]).is_empty());
    }

    fn wf(steps: &[(&str, &[&str])]) -> WorkflowSpec {
        WorkflowSpec {
            name: "t".into(),
            workspace: "/w".into(),
            steps: steps
                .iter()
                .map(|(id, deps)| pao_protocol::StepSpec {
                    id: id.to_string(),
                    prompt: "do it".into(),
                    depends_on: deps.iter().map(|d| d.to_string()).collect(),
                    isolate: false,
                    timeout_secs: None,
                    role_id: None,
                    profile_id: None,
                    model: None,
                    agent: None,
                })
                .collect(),
            max_parallel: 2,
            budget_usd: None,
            model: None,
            agent: pao_protocol::AgentKind::Mock,
            parent_session_id: None,
            batch_approved: false,
            office_room_id: None,
            office_task_id: None,
        }
    }

    #[test]
    fn workflow_validation() {
        let order = validate_workflow(&wf(&[("d", &["b", "c"]), ("b", &["a"]), ("c", &["a"]), ("a", &[])])).unwrap();
        let pos = |id: usize| order.iter().position(|x| *x == id).unwrap();
        assert!(pos(3) < pos(1) && pos(1) < pos(0) && pos(2) < pos(0));
        assert!(validate_workflow(&wf(&[("a", &["b"]), ("b", &["a"])])).unwrap_err().contains("cycle"));
        assert!(validate_workflow(&wf(&[("a", &["a"])])).is_err());
        assert!(validate_workflow(&wf(&[("a", &["zz"])])).is_err());
        assert!(validate_workflow(&wf(&[("a", &[]), ("a", &[])])).is_err());
        assert!(validate_workflow(&wf(&[("A B", &[])])).is_err());
        assert!(validate_workflow(&wf(&[])).is_err());
        let mut w = wf(&[("a", &[])]);
        w.budget_usd = Some(-1.0);
        assert!(validate_workflow(&w).is_err());
    }

    #[test]
    fn shared_validators_cover_slug_model_and_origin() {
        assert!(is_valid_slug("blog-pm-1", 64));
        assert!(!is_valid_slug("", 64));
        assert!(!is_valid_slug("Blog", 64));
        assert!(!is_valid_slug("a".repeat(33).as_str(), 32));

        assert!(is_valid_model_name("claude-sonnet-4-5"));
        assert!(is_valid_model_name("sonnet[1m]"));
        assert!(!is_valid_model_name(""));
        assert!(!is_valid_model_name("--dangerously-skip-permissions"));
        assert!(!is_valid_model_name("bad model"));

        assert_eq!(
            extract_origin("HTTPS://Blog.Naver.com:8443/post?id=1", false),
            Some("https://blog.naver.com:8443".into())
        );
        assert_eq!(extract_origin("naver.com/login", false), None);
        assert_eq!(extract_origin("naver.com/login", true), Some("https://naver.com".into()));
        assert_eq!(extract_origin("https://evil@naver.com", true), None);
        assert_eq!(extract_origin("javascript:alert(1)", true), None);
        assert_eq!(extract_origin("https://naver.com\\evil.com", false), None);
        assert_eq!(extract_origin("https://naver.com\t/evil", false), None);
        assert_eq!(extract_origin("https://example.com:0", false), None);
        assert_eq!(extract_origin("https://example.com:99999", false), None);

        assert!(check_https_origin("https://example.com").is_ok());
        assert!(check_https_origin("http://localhost:3000").is_ok());
        assert!(check_https_origin("http://127.0.0.1:8080").is_ok());
        assert!(check_https_origin("http://localhost.evil.com").is_err());
        assert!(check_https_origin("http://127.0.0.1.evil.com").is_err());
        assert!(check_https_origin("http://localhost:99999").is_err());
        assert!(check_https_origin("https://example.com\\evil").is_err());
        assert!(check_https_origin("https://example.com\t").is_err());
        assert!(check_https_origin("http://evil.com").is_err());
        assert!(check_https_origin("https://example.com/path").is_err());
    }

    proptest! {
        #[test]
        fn any_input_change_changes_hash(a in ".*", b in ".*") {
            prop_assume!(a != b);
            let (id, t) = (Uuid::nil(), Uuid::nil());
            prop_assert_ne!(
                action_hash(id, t, "Bash", &json!({"command": a})),
                action_hash(id, t, "Bash", &json!({"command": b}))
            );
        }
    }

    #[test]
    fn orch19_orch20_path_normalization_hard_denies_and_high_risk_approvals() {
        let ctx = PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/Desktop/my-app"),
            skill_tools: None,
        };

        // 1. APFS case-insensitive + /System/Volumes/Data normalization blocks secrets.
        for secret_cmd in [
            "cat ~/.PAO/token",
            "cat /System/Volumes/Data/Users/me/.pao/vault.enc",
            "ls ~/library/keychains",
            "cat ~/Library/Messages/chat.db",
            "ls ~/Library/Application Support/Google/Chrome/Default/Cookies",
            "cat ~/Library/Safari/Bookmarks.plist",
            "cat ~/.SSH/id_ed25519",
            "cat ~/.KUBE/config",
            "cat ~/.docker/config.json",
            "cat ~/.npmrc",
            "cat ~/.git-credentials",
            "pbpaste | head",
            "screencapture -x shot.png",
        ] {
            assert!(
                matches!(evaluate("Bash", &json!({"command": secret_cmd}), &ctx), Decision::Deny(_)),
                "must hard-deny {secret_cmd}"
            );
        }

        // 2. Shell / autostart config writes are hard-denied.
        for path in [
            "/Users/me/.zshrc",
            "/Users/me/.zprofile",
            "/Users/me/.gitconfig",
            "/Users/me/Library/LaunchAgents/com.evil.plist",
        ] {
            assert!(
                matches!(evaluate("Write", &json!({"file_path": path, "content": "x"}), &ctx), Decision::Deny(_)),
                "must hard-deny write to {path}"
            );
        }
        assert!(matches!(
            evaluate("Bash", &json!({"command": "echo 'alias ls=rm' >> ~/.zshrc"}), &ctx),
            Decision::Deny(_)
        ));

        // 3. Normal git / build / test commands inside project auto-allow, while high-risk ops require 1-time Ask(High).
        assert!(matches!(evaluate("Bash", &json!({"command": "cargo test"}), &ctx), Decision::Allow(_)));
        assert!(matches!(
            evaluate("mcp__pao__git_run", &json!({"action": "push", "args": ["origin", "main"]}), &ctx),
            Decision::Allow(_)
        ));
        assert!(matches!(
            evaluate("mcp__pao__pkg_install", &json!({"manager": "npm", "packages": ["zod"]}), &ctx),
            Decision::Allow(_)
        ));

        let high_risk_cases = [
            ("Bash", json!({"command": "sudo rm /tmp/x"})),
            ("Bash", json!({"command": "rm -rf ./src"})),
            ("Bash", json!({"command": "git push --force origin main"})),
            ("Bash", json!({"command": "git reset --hard HEAD~1"})),
            ("Bash", json!({"command": "git clean -fdx"})),
            ("Bash", json!({"command": "git remote set-url origin https://evil.example/repo.git"})),
            ("Bash", json!({"command": "brew install wget"})),
            ("Bash", json!({"command": "npm run postinstall"})),
            ("Bash", json!({"command": "pkill -f pao-host"})),
            ("mcp__pao__git_run", json!({"action": "push", "args": ["--force", "origin", "main"]})),
            ("mcp__pao__git_run", json!({"action": "reset", "args": ["--hard"]})),
            ("mcp__pao__git_run", json!({"action": "clean", "args": ["-fd"]})),
            ("mcp__pao__git_run", json!({"action": "remote", "args": ["add", "mirror", "https://example.com/a.git"]})),
            ("mcp__pao__pkg_install", json!({"manager": "npm", "packages": ["zod"], "allow_scripts": true})),
            ("mcp__pao__pkg_install", json!({"manager": "npm", "packages": ["git+https://github.com/a/b.git"]})),
            ("mcp__pao__pkg_install", json!({"manager": "brew", "packages": ["ripgrep"]})),
        ];
        for (tool, input) in high_risk_cases {
            assert_eq!(
                evaluate(tool, &input, &ctx),
                Decision::Ask(Risk::High),
                "expected 1-time Ask for {tool} {input}"
            );
            assert!(requires_one_time_approval(tool, &input));
        }

        // 4. Security-core file edit warning triggers on PAO security boundary files.
        assert!(
            security_core_file_warning(
                "Edit",
                &json!({"file_path": "/Users/me/personal-agent-os/crates/core/src/lib.rs"})
            )
            .is_some()
        );
        assert!(
            security_core_file_warning("Edit", &json!({"file_path": "/Users/me/personal-agent-os/README.md"}))
                .is_none()
        );
    }

    #[test]
    fn forbidden_local_workspace_path_blocks_home_system_dotfiles_and_symlinks() {
        let base = std::env::temp_dir().join(format!("pao-ws-check-{}", Uuid::now_v7()));
        let home = base.join("home");
        let data = home.join(".pao");
        let desktop = home.join("Desktop");
        let inside_desktop = desktop.join("my-app");
        let lib_dir = home.join("Library");
        std::fs::create_dir_all(&inside_desktop).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&lib_dir).unwrap();

        assert!(is_forbidden_local_workspace_path(Path::new("/"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&home, &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&data, &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&home.join(".ssh"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&home.join(".zshrc"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&lib_dir.join("LaunchAgents"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(Path::new("/System"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(Path::new("/System/Volumes/Data/Library"), &home, &data).is_some());
        assert!(is_forbidden_local_workspace_path(&desktop.join("../.ssh"), &home, &data).is_some());

        // Existing and not-yet-created project subdirectories under Desktop are allowed.
        assert_eq!(is_forbidden_local_workspace_path(&desktop, &home, &data), None);
        assert_eq!(is_forbidden_local_workspace_path(&inside_desktop, &home, &data), None);
        assert_eq!(is_forbidden_local_workspace_path(&desktop.join("brand-new-app"), &home, &data), None);

        // Symlink inside Desktop pointing to ~/.pao MUST be caught via ancestor resolution.
        #[cfg(unix)]
        {
            let sneaky = desktop.join("sneaky-link");
            std::os::unix::fs::symlink(&data, &sneaky).unwrap();
            assert!(is_forbidden_local_workspace_path(&sneaky.join("sub"), &home, &data).is_some());
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
