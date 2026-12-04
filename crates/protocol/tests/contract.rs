//! Frozen v1 wire fixtures: every message must round-trip unchanged.
//! Breaking one of these means a protocol major bump.
use pao_protocol::{ClientMsg, ErrorCode, HostMsg};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

fn round_trip<T: Serialize + DeserializeOwned>(file: &str) {
    let all: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    for v in all {
        let msg: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"));
        assert_eq!(serde_json::to_value(&msg).unwrap(), v);
    }
}

#[test]
fn client_v1() {
    round_trip::<ClientMsg>("tests/fixtures/client_v1.json");
}

#[test]
fn host_v1() {
    round_trip::<HostMsg>("tests/fixtures/host_v1.json");
}

#[test]
fn unknown_error_code_from_newer_host() {
    let c: ErrorCode = serde_json::from_str("\"quota_exceeded\"").unwrap();
    assert_eq!(c, ErrorCode::Unknown);
}

#[test]
fn query_v1_round_trip() {
    use pao_protocol::{Query, QueryResult};
    for q in [r#"{"type":"devices"}"#, r#"{"type":"create_invite"}"#, r#"{"type":"revoke_device","id":"ab12"}"#] {
        let v: serde_json::Value = serde_json::from_str(q).unwrap();
        let parsed: Query = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), v);
    }
    let r = r#"{"type":"devices","devices":[{"id":"ab","name":"iPhone","paired_at":1}]}"#;
    let v: serde_json::Value = serde_json::from_str(r).unwrap();
    let parsed: QueryResult = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
}

#[test]
fn v21_additive_query_and_result_round_trip() {
    use pao_protocol::{PromptFavoriteWire, ProviderStatusWire, Query, QueryResult, UncertainPublishWire};

    let queries = [
        Query::PromptFavorites,
        Query::SavePromptFavorite {
            id: "fav-1".into(),
            label: "Summary".into(),
            body: "Summarize key facts".into(),
            mode: "blog_post".into(),
            pinned: true,
        },
        Query::DeletePromptFavorite { id: "fav-1".into() },
        Query::Providers,
        Query::UncertainPublishes,
    ];
    for q in queries {
        let json = serde_json::to_value(&q).unwrap();
        let parsed: Query = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(parsed, q);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), json);
    }

    let results = [
        QueryResult::PromptFavorites {
            favorites: vec![PromptFavoriteWire {
                id: "fav-1".into(),
                label: "Summary".into(),
                body: "Summarize key facts".into(),
                mode: "blog_post".into(),
                pinned: true,
                shared: false,
            }],
        },
        QueryResult::Providers {
            providers: vec![
                ProviderStatusWire {
                    id: "claude-cli".into(),
                    provider: "anthropic".into(),
                    runtime: "claude_cli".into(),
                    billing: "unknown (CLI)".into(),
                    egress: "approved_cloud".into(),
                    gate_ready: true,
                    gate_reason: None,
                    display_name: "Claude Code CLI".into(),
                    default_model: "sonnet".into(),
                    models: vec![pao_protocol::ProviderModelWire {
                        model_id: "sonnet".into(),
                        label: "Sonnet".into(),
                        verification: "verified".into(),
                        failure_reason: None,
                    }],
                },
                ProviderStatusWire {
                    id: "agy-cli".into(),
                    provider: "google".into(),
                    runtime: "agy_cli".into(),
                    billing: "unknown (CLI)".into(),
                    egress: "approved_cloud".into(),
                    gate_ready: false,
                    gate_reason: Some("UnverifiedHostApproval".into()),
                    display_name: "Antigravity CLI (agy)".into(),
                    default_model: "gemini-2.5-pro".into(),
                    models: vec![],
                },
            ],
        },
        QueryResult::UncertainPublishes {
            publishes: vec![UncertainPublishWire {
                id: "pub-1".into(),
                channel: "naver-blog".into(),
                account_alias: "main".into(),
                revision_hash: "abc123".into(),
            }],
        },
    ];
    for r in results {
        let json = serde_json::to_value(&r).unwrap();
        let parsed: QueryResult = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(parsed, r);
        assert_eq!(serde_json::to_value(&parsed).unwrap(), json);
    }

    let sid = pao_protocol::Uuid::now_v7();
    let switch_cmd = pao_protocol::Command::SwitchProvider {
        session_id: sid,
        profile_id: "openai-direct".into(),
        model: Some("gpt-4.1".into()),
    };
    let switch_json = serde_json::to_value(&switch_cmd).unwrap();
    assert_eq!(serde_json::from_value::<pao_protocol::Command>(switch_json).unwrap(), switch_cmd);

    let switched_ev = pao_protocol::EventBody::ProviderChanged {
        profile_id: "openai-direct".into(),
        agent: pao_protocol::AgentKind::Codex,
        model: Some("gpt-4.1".into()),
        handoff_messages: 4,
    };
    let ev_json = serde_json::to_value(&switched_ev).unwrap();
    assert_eq!(serde_json::from_value::<pao_protocol::EventBody>(ev_json).unwrap(), switched_ev);
}
