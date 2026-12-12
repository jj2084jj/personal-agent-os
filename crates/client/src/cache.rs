//! Persistent local client snapshot cache (`$PAO_HOME/client_cache.json`).
//!
//! Enables instant KakaoTalk-style launch on iOS and macOS: the UI hydrates the last known
//! sessions/workflows/office state at 0ms and sends `resume_from: Some(last_seq)` so the host
//! only delivers incremental deltas produced while the app was closed.

use crate::{Session, State, Target, WorkflowView};
use pao_protocol::{OfficeAccessLevel, OfficeSnapshotWire};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CACHE_VERSION: u32 = 1;
const CACHE_FILE_NAME: &str = "client_cache.json";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CachedClientState {
    pub version: u32,
    pub cache_key: String,
    pub last_seq: u64,
    #[serde(default)]
    pub is_owner: bool,
    #[serde(default)]
    pub office_access: OfficeAccessLevel,
    #[serde(default)]
    pub local_cli_control: bool,
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub workflows: Vec<WorkflowView>,
    #[serde(default)]
    pub office: OfficeSnapshotWire,
}

/// Stable cache key per host/target so switching hosts never mixes cached sessions.
pub fn target_cache_key(target: &Target) -> String {
    match target {
        Target::Direct { url, .. } => format!("direct:{}", url.trim()),
        Target::Relay { relay, host_public, .. } => {
            format!("relay:{}:{}", relay.trim_end_matches('/'), pao_e2e::room_of(host_public))
        }
    }
}

pub fn default_cache_path() -> Option<PathBuf> {
    #[cfg(target_os = "ios")]
    {
        // iOS container root (`$HOME`) is read-only; `$HOME/Library/Caches` is writable and sandboxed.
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches/pao").join(CACHE_FILE_NAME))
    }
    #[cfg(not(target_os = "ios"))]
    {
        pao_vault::pao_home().map(|d| d.join(CACHE_FILE_NAME))
    }
}

pub fn load(path: &Path, expected_key: &str) -> Option<CachedClientState> {
    let bytes = std::fs::read(path).ok()?;
    let mut cached: CachedClientState = serde_json::from_slice(&bytes).ok()?;
    if cached.version != CACHE_VERSION || cached.cache_key != expected_key || cached.last_seq == 0 {
        return None;
    }
    // Never restore half-streamed text from a killed process.
    for s in &mut cached.sessions {
        s.streaming.clear();
    }
    Some(cached)
}

pub fn load_default(expected_key: &str) -> Option<CachedClientState> {
    let path = default_cache_path()?;
    load(&path, expected_key)
}

pub fn snapshot_from_state(cache_key: &str, state: &State) -> CachedClientState {
    let mut sessions = state.sessions.clone();
    for s in &mut sessions {
        s.streaming.clear();
    }
    CachedClientState {
        version: CACHE_VERSION,
        cache_key: cache_key.to_string(),
        last_seq: state.last_seq,
        is_owner: state.is_owner,
        office_access: state.office_access,
        local_cli_control: state.local_cli_control,
        sessions,
        workflows: state.workflows.clone(),
        office: state.office.clone(),
    }
}

pub fn save(path: &Path, cache_key: &str, state: &State) -> Result<(), String> {
    if state.last_seq == 0 {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create cache dir: {e}"))?;
    }
    let snap = snapshot_from_state(cache_key, state);
    pao_vault::write_json_atomic(path, &snap)
}

pub fn save_default(cache_key: &str, state: &State) {
    if let Some(path) = default_cache_path() {
        let _ = save(&path, cache_key, state);
    }
}

pub fn clear(path: &Path) {
    let _ = std::fs::remove_file(path);
}

pub fn clear_default() {
    if let Some(path) = default_cache_path() {
        clear(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Item, Session};
    use pao_protocol::{AgentKind, Uuid};

    fn sample_state(last_seq: u64) -> State {
        let mut st = State::default();
        st.last_seq = last_seq;
        st.is_owner = false;
        st.office_access = OfficeAccessLevel::Manage;
        st.local_cli_control = true;
        st.sessions.push(Session {
            id: Uuid::now_v7(),
            profile_id: Some("claude".into()),
            agent: AgentKind::Claude,
            model: Some("sonnet".into()),
            workspace: PathBuf::from("/tmp/ws"),
            parent_session_id: None,
            hidden_from_sidebar: false,
            office_room_id: None,
            items: vec![Item::User("hello".into()), Item::Assistant("world".into())],
            streaming: "partial stream must be stripped".into(),
            task: None,
            cost_usd: 0.01,
            artifacts: vec![],
            active_route: None,
            active_tool: None,
            pending_route: None,
            assistant_routes: Default::default(),
            current_task_started_at: None,
            last_assistant_idx: Some(1),
            pending_turn_tokens: (0, 0),
            assistant_metrics: Default::default(),
        });
        st
    }

    #[test]
    fn save_and_load_roundtrip_strips_streaming_and_isolates_cache_key() {
        let dir = std::env::temp_dir().join(format!("pao-client-cache-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("client_cache.json");

        let st = sample_state(42);
        save(&path, "relay:https://r.example:room1", &st).unwrap();

        // Different host/room key MUST NOT hydrate stale sessions.
        assert!(load(&path, "relay:https://r.example:room2").is_none());

        let loaded = load(&path, "relay:https://r.example:room1").expect("matching key loads");
        assert_eq!(loaded.last_seq, 42);
        assert_eq!(loaded.sessions.len(), 1);
        assert!(loaded.sessions[0].streaming.is_empty(), "transient streaming text must not persist");
        assert_eq!(loaded.office_access, OfficeAccessLevel::Manage);

        clear(&path);
        assert!(load(&path, "relay:https://r.example:room1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_or_zero_seq_cache_fails_closed() {
        let dir = std::env::temp_dir().join(format!("pao-client-cache-bad-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("client_cache.json");

        std::fs::write(&path, b"{not valid json").unwrap();
        assert!(load(&path, "k").is_none());

        let zero = sample_state(0);
        let snap = snapshot_from_state("k", &zero);
        pao_vault::write_json_atomic(&path, &snap).unwrap();
        assert!(load(&path, "k").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
