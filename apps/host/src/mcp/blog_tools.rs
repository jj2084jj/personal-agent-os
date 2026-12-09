//! Author-isolated blog draft CRUD and durable PublishIntent outbox MCP tools.

use super::Server;
use super::auth::account_allowed_for_author;
use pao_protocol::Uuid;
use pao_store::{BlogDraftInput, PublishIntentRecord, PublishIntentState, Store, now_ms};
use pao_vault::Registry;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

impl Server {
    pub(super) fn open_store(&self) -> Result<Store, String> {
        Store::open(&self.cfg.data_dir.join("events.db")).map_err(|e| format!("open store: {e}"))
    }

    pub(super) fn call_blog_draft_save(&self, args: &Value) -> Result<String, String> {
        let author_id = self.require_author_id()?.to_string();
        let id = args
            .get("id")
            .or_else(|| args.get("draft_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let channel = args
            .get("channel")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                args.get("url").and_then(Value::as_str).and_then(|u| {
                    let lower = u.to_ascii_lowercase();
                    if lower.contains("naver") {
                        Some("naver".to_string())
                    } else if lower.contains("tistory") {
                        Some("tistory".to_string())
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| "missing argument: channel".to_string())?;
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "missing argument: title".to_string())?;
        let body = args
            .get("body")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "missing argument: body".to_string())?;
        let tags = args
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>())
            .unwrap_or_default();
        let status = args
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("draft")
            .to_string();

        let store = self.open_store()?;
        let rec = store
            .save_blog_draft(&BlogDraftInput { id, author_id, channel, title, body, tags, status })
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "draft_id": rec.id,
            "status": rec.status,
            "updated_at": rec.updated_at.to_rfc3339(),
        })
        .to_string())
    }

    pub(super) fn call_blog_draft_read(&self, args: &Value) -> Result<String, String> {
        let author_id = self.require_author_id()?;
        let store = self.open_store()?;
        let id = args
            .get("id")
            .or_else(|| args.get("draft_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(draft_id) = id {
            let rec = store
                .read_blog_draft(draft_id, author_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("blog draft not found: {draft_id}"))?;
            Ok(serde_json::to_string_pretty(&rec).expect("serializable"))
        } else {
            let drafts = store.list_blog_drafts(author_id).map_err(|e| e.to_string())?;
            Ok(serde_json::to_string_pretty(&json!({ "drafts": drafts })).expect("serializable"))
        }
    }

    pub(super) fn call_blog_publish(&self, args: &Value) -> Result<String, String> {
        let author_id = self.require_author_id()?.to_string();
        let mut store = self.open_store()?;
        let draft_id = args
            .get("draft_id")
            .or_else(|| args.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let draft = match draft_id {
            Some(id) => Some(
                store
                    .read_blog_draft(id, &author_id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("blog draft not found: {id}"))?,
            ),
            None => None,
        };

        let channel = args
            .get("channel")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| draft.as_ref().map(|d| d.channel.clone()))
            .ok_or_else(|| "missing argument: channel".to_string())?;
        let account_alias = args
            .get("account_alias")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_string();

        // Authorize `(author_id, channel, account_alias)` BEFORE creating any PublishIntent so
        // non-owner devices cannot target-lock or publish to Owner's or another device's account.
        if author_id != "owner" {
            let accounts = Registry::new(&self.cfg.data_dir).list().unwrap_or_default();
            let grants = self.read_device_account_grants();
            let device_id = self.resolve_device_id();
            let has_device_access = self.device_has_account_access(device_id.as_deref());
            let authorized = accounts.iter().any(|a| {
                a.service.eq_ignore_ascii_case(&channel)
                    && a.alias == account_alias
                    && account_allowed_for_author(a, &author_id, device_id.as_deref(), &grants, has_device_access)
            });
            if !authorized {
                return Err(format!(
                    "unauthorized: author `{author_id}` is not permitted to publish to ({channel}, {account_alias})"
                ));
            }
        }
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| draft.as_ref().map(|d| d.title.clone()))
            .unwrap_or_default();
        let body = args
            .get("body")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| draft.as_ref().map(|d| d.body.clone()))
            .unwrap_or_default();
        let visibility = args
            .get("visibility")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("public")
            .to_string();
        let category =
            args.get("category").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let publish_intent_id = format!("pi-{}", Uuid::now_v7());
        let revision_id = args
            .get("revision_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| draft.as_ref().map(|d| d.id.clone()))
            .unwrap_or_else(|| publish_intent_id.clone());

        let mut content_hasher = Sha256::new();
        content_hasher.update(channel.as_bytes());
        content_hasher.update([0]);
        content_hasher.update(title.as_bytes());
        content_hasher.update([0]);
        content_hasher.update(body.as_bytes());
        let content_sha256 = hex::encode(content_hasher.finalize());

        let action_hash = args
            .get("action_hash")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let mut h = Sha256::new();
                h.update(publish_intent_id.as_bytes());
                h.update([0]);
                h.update(content_sha256.as_bytes());
                hex::encode(h.finalize())
            });
        let session_id = Uuid::parse_str(self.cfg.session_id.trim()).unwrap_or_else(|_| Uuid::nil());
        let now = now_ms();
        let intent = PublishIntentRecord {
            publish_intent_id: publish_intent_id.clone(),
            session_id,
            author_id,
            channel: channel.clone(),
            account_alias: account_alias.clone(),
            revision_id,
            content_sha256,
            visibility,
            category,
            recipe_version: "v1".to_string(),
            action_hash: Some(action_hash.clone()),
            expires_at_ms: now + 10 * 60 * 1000,
            state: PublishIntentState::ReadyForApproval,
            remote_post_id: None,
            updated_at_ms: now,
        };
        store.create_publish_intent(&intent).map_err(|e| e.to_string())?;
        store
            .transition_publish_intent(&publish_intent_id, PublishIntentState::Dispatching, Some(&action_hash), None)
            .map_err(|e| e.to_string())?;

        // Fail-closed (`POL-PUB-04`): NEVER allow model tool args (`remote_post_id`) to self-confirm.
        // Remain `Uncertain` until host/adapter verification resolves it via `resolve_uncertain_publish`.
        let final_state = store
            .transition_publish_intent(&publish_intent_id, PublishIntentState::Uncertain, None, None)
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "publish_intent_id": final_state.publish_intent_id,
            "channel": final_state.channel,
            "account_alias": final_state.account_alias,
            "state": final_state.state.as_str(),
            "remote_post_id": final_state.remote_post_id,
        })
        .to_string())
    }
}
