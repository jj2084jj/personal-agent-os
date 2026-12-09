//! MCP session author/device scoping and `PAO_MCP_BLOCK_ALWAYS_ASK` enforcement.

use std::collections::HashMap;
use std::path::Path;

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum StoredScope {
    Owner,
    Device { device_id: String, author_id: String },
}

/// Returns `true` when `PAO_MCP_BLOCK_ALWAYS_ASK` is enabled (e.g. for runtimes without
/// pre-execution permission hooks such as Codex CLI).
pub fn block_always_ask_from_env() -> bool {
    std::env::var("PAO_MCP_BLOCK_ALWAYS_ASK")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// Resolves the caller's `author_id` from `PAO_AUTHOR_ID` or `<data_dir>/session_owners.json`.
/// Fails closed (`None`) when neither identifies the session — NEVER defaults to `"owner"`.
pub fn resolve_author_id(data_dir: &Path, session_id: &str) -> Option<String> {
    let env_author = std::env::var("PAO_AUTHOR_ID").ok();
    resolve_author_id_from(data_dir, session_id, env_author.as_deref())
}

pub(super) fn resolve_author_id_from(data_dir: &Path, session_id: &str, env_author: Option<&str>) -> Option<String> {
    if let Some(trimmed) = env_author.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(trimmed.to_string());
    }
    if let Ok(map) =
        pao_vault::read_json_or_default::<HashMap<String, StoredScope>>(&data_dir.join("session_owners.json"))
        && let Some(scope) = map.get(session_id)
    {
        return match scope {
            StoredScope::Owner => Some("owner".to_string()),
            StoredScope::Device { device_id, author_id } => {
                let trimmed = author_id.trim();
                if !trimmed.is_empty() {
                    Some(trimmed.to_string())
                } else {
                    let dev = device_id.trim();
                    (!dev.is_empty()).then(|| dev.to_string())
                }
            }
        };
    }
    None
}

pub(super) fn is_always_ask_mcp_tool(name: &str) -> bool {
    pao_core::is_always_ask(&format!("mcp__pao__{name}"))
}

pub(super) fn account_allowed_for_author(
    account: &pao_vault::Account,
    author_id: &str,
    device_id: Option<&str>,
    grants: &HashMap<String, Vec<String>>,
    device_has_account_access: bool,
) -> bool {
    if author_id == "owner" || device_has_account_access {
        return true;
    }
    let stripped = author_id.strip_prefix("device:").unwrap_or(author_id);
    let by_author = grants.get(author_id).is_some_and(|ids| ids.iter().any(|id| id == &account.id));
    let by_stripped = grants.get(stripped).is_some_and(|ids| ids.iter().any(|id| id == &account.id));
    let by_device = device_id.is_some_and(|d| grants.get(d).is_some_and(|ids| ids.iter().any(|id| id == &account.id)));
    let prefixed = account.id.starts_with(&format!("{author_id}:"))
        || account.id.starts_with(&format!("{author_id}-"))
        || account.id.starts_with(&format!("{stripped}:"))
        || account.id.starts_with(&format!("{stripped}-"));
    by_author || by_stripped || by_device || prefixed
}
