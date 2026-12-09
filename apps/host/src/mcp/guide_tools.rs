//! Host-mediated local SQLite guide & team guideline MCP tools (`PAO_GUIDES_DB`).
//!
//! Lets Mac desktop, Tailscale-connected iPhone sessions, and AI Office employees read and update
//! shared team guidelines (`team:<팀명>`) and reusable guides (`guide:<이름>`) in one local SQLite DB.

use super::Server;
use serde_json::{Value, json};

impl Server {
    fn can_write_guides(&self) -> Result<String, String> {
        let author = self.require_author_id()?.to_string();
        if author == "owner" {
            return Ok(author);
        }
        let device_id = self.resolve_device_id();
        let allowed = device_id
            .as_deref()
            .is_some_and(|id| crate::devices::office_access(&self.cfg.data_dir, id).can_manage());
        if !allowed {
            return Err("unauthorized: AI Office manage permission required to modify guides".into());
        }
        Ok(author)
    }

    pub(super) fn call_guide_list(&self, args: &Value) -> Result<String, String> {
        let scope = args.get("scope").and_then(Value::as_str);
        let store = pao_store::GuideStore::open_for_data_dir(&self.cfg.data_dir).map_err(|e| e.to_string())?;
        let items = store.list(scope).map_err(|e| e.to_string())?;
        let summary: Vec<Value> = items
            .into_iter()
            .map(|g| {
                json!({
                    "key": g.key,
                    "scope": g.scope,
                    "title": g.title,
                    "version": g.version,
                    "updated_by": g.updated_by,
                    "updated_at_ms": g.updated_at_ms,
                    "bytes": g.body.len(),
                })
            })
            .collect();
        serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())
    }

    pub(super) fn call_guide_read(&self, args: &Value) -> Result<String, String> {
        let key = args
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: key")?;
        let store = pao_store::GuideStore::open_for_data_dir(&self.cfg.data_dir).map_err(|e| e.to_string())?;
        let Some(rec) = store.get(key).map_err(|e| e.to_string())? else {
            return Err(format!("guide not found: `{key}`"));
        };
        serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())
    }

    pub(super) fn call_guide_save(&self, args: &Value) -> Result<String, String> {
        let actor = self.can_write_guides()?;
        let key = args
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: key")?;
        let body = args
            .get("body")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: body")?;
        let scope = args.get("scope").and_then(Value::as_str).unwrap_or_else(|| {
            if key.starts_with("team:") { "team" } else if key.starts_with("workspace:") { "workspace" } else { "guide" }
        });
        let title = args.get("title").and_then(Value::as_str).unwrap_or(key);
        let store = pao_store::GuideStore::open_for_data_dir(&self.cfg.data_dir).map_err(|e| e.to_string())?;
        let saved = store.save(key, scope, title, body, &actor).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&saved).map_err(|e| e.to_string())
    }

    pub(super) fn call_guide_delete(&self, args: &Value) -> Result<String, String> {
        let _actor = self.can_write_guides()?;
        let key = args
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: key")?;
        let store = pao_store::GuideStore::open_for_data_dir(&self.cfg.data_dir).map_err(|e| e.to_string())?;
        let deleted = store.delete(key).map_err(|e| e.to_string())?;
        Ok(json!({ "key": key, "deleted": deleted }).to_string())
    }
}
