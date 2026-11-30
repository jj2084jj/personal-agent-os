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
