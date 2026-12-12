//! Standalone local SQLite store for shared team guidelines and workspace guides (`PAO_GUIDES_DB`).
//!
//! Keeps Mac desktop, Tailscale-connected iPhone clients, and AI Office employees synchronized on
//! a single durable source of truth without modifying `events.db`, `memory.db`, or legacy `.md` files.

use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_GUIDE_KEY_CHARS: usize = 128;
const MAX_GUIDE_TITLE_CHARS: usize = 160;
const MAX_GUIDE_BODY_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideRecord {
    pub key: String,
    pub scope: String,
    pub title: String,
    pub body: String,
    pub updated_by: String,
    pub updated_at_ms: i64,
    pub version: i64,
}

pub struct GuideStore {
    conn: Connection,
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

fn invalid_input(msg: impl Into<String>) -> Error {
    Error::ToSqlConversionFailure(Box::new(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg.into())))
}

/// Resolves the SQLite database path from `PAO_GUIDES_DB` (falling back to `<data_dir>/guides.db`).
pub fn resolve_guides_db_path(data_dir: &Path) -> PathBuf {
    if let Some(raw) = std::env::var_os("PAO_GUIDES_DB") {
        let s = raw.to_string_lossy();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    data_dir.join("guides.db")
}

/// Validates a guide key (e.g. `team:마케팅`, `guide:naver-blog-photo-layout`).
/// Rejects path traversal (`..`), path separators (`/`, `\`), control characters, and oversized keys.
pub fn validate_guide_key(key: &str) -> Result<String> {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_GUIDE_KEY_CHARS
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_control)
    {
        return Err(invalid_input(format!("invalid guide key `{key}`")));
    }
    Ok(trimmed.to_string())
}

fn normalize_scope(scope: &str) -> &'static str {
    match scope.trim().to_ascii_lowercase().as_str() {
        "team" => "team",
        "workspace" => "workspace",
        _ => "guide",
    }
}

impl GuideStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_for_data_dir(data_dir: &Path) -> Result<Self> {
        Self::open(&resolve_guides_db_path(data_dir))
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS guides (
                key TEXT PRIMARY KEY,
                scope TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                updated_by TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                version INTEGER NOT NULL DEFAULT 1
             );
             CREATE INDEX IF NOT EXISTS idx_guides_scope_updated
                ON guides (scope, updated_at_ms DESC);",
        )?;
        Ok(Self { conn })
    }

    pub fn list(&self, scope: Option<&str>) -> Result<Vec<GuideRecord>> {
        let map_row = |r: &rusqlite::Row<'_>| -> Result<GuideRecord> {
            Ok(GuideRecord {
                key: r.get(0)?,
                scope: r.get(1)?,
                title: r.get(2)?,
                body: r.get(3)?,
                updated_by: r.get(4)?,
                updated_at_ms: r.get(5)?,
                version: r.get(6)?,
            })
        };
        if let Some(sc) = scope.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = self.conn.prepare(
                "SELECT key, scope, title, body, updated_by, updated_at_ms, version
                 FROM guides
                 WHERE scope = ?1
                 ORDER BY updated_at_ms DESC, key ASC",
            )?;
            stmt.query_map([normalize_scope(sc)], map_row)?.collect()
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT key, scope, title, body, updated_by, updated_at_ms, version
                 FROM guides
                 ORDER BY scope ASC, updated_at_ms DESC, key ASC",
            )?;
            stmt.query_map([], map_row)?.collect()
        }
    }

    pub fn get(&self, key: &str) -> Result<Option<GuideRecord>> {
        let key = validate_guide_key(key)?;
        self.conn
            .query_row(
                "SELECT key, scope, title, body, updated_by, updated_at_ms, version
                 FROM guides
                 WHERE key = ?1",
                [&key],
                |r| {
                    Ok(GuideRecord {
                        key: r.get(0)?,
                        scope: r.get(1)?,
                        title: r.get(2)?,
                        body: r.get(3)?,
                        updated_by: r.get(4)?,
                        updated_at_ms: r.get(5)?,
                        version: r.get(6)?,
                    })
                },
            )
            .optional()
    }

    pub fn save(
        &self,
        key: &str,
        scope: &str,
        title: &str,
        body: &str,
        updated_by: &str,
    ) -> Result<GuideRecord> {
        let key = validate_guide_key(key)?;
        let scope = normalize_scope(scope);
        let body = body.trim();
        if body.is_empty() {
            return Err(invalid_input("guide body must not be empty"));
        }
        if body.len() > MAX_GUIDE_BODY_BYTES {
            return Err(invalid_input(format!("guide body exceeds maximum size of {MAX_GUIDE_BODY_BYTES} bytes")));
        }
        let title = {
            let t = title.trim();
            if t.is_empty() { key.clone() } else { t.chars().take(MAX_GUIDE_TITLE_CHARS).collect() }
        };
        let actor = {
            let a = updated_by.trim();
            if a.is_empty() { "owner" } else { a }
        };
        let ts = now_ms();
        let tx = self.conn.unchecked_transaction()?;
        let prev_ver: Option<i64> =
            tx.query_row("SELECT version FROM guides WHERE key = ?1", [&key], |r| r.get(0)).optional()?;
        let next_ver = prev_ver.map_or(1, |v| v.saturating_add(1));
        tx.execute(
            "INSERT INTO guides (key, scope, title, body, updated_by, updated_at_ms, version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(key) DO UPDATE SET
                scope = excluded.scope,
                title = excluded.title,
                body = excluded.body,
                updated_by = excluded.updated_by,
                updated_at_ms = excluded.updated_at_ms,
                version = excluded.version",
            params![&key, scope, &title, body, actor, ts, next_ver],
        )?;
        tx.commit()?;
        Ok(GuideRecord {
            key,
            scope: scope.to_string(),
            title,
            body: body.to_string(),
            updated_by: actor.to_string(),
            updated_at_ms: ts,
            version: next_ver,
        })
    }

    pub fn delete(&self, key: &str) -> Result<bool> {
        let key = validate_guide_key(key)?;
        let n = self.conn.execute("DELETE FROM guides WHERE key = ?1", [&key])?;
        Ok(n > 0)
    }

    /// Reads `team:<team_name>` from SQLite first; if missing and `legacy_body` is provided,
    /// seeds it once into SQLite without touching the legacy file on disk.
    pub fn load_or_seed_team_guideline(&self, team_name: &str, legacy_body: Option<&str>) -> Result<Option<String>> {
        self.load_or_sync_team_guideline(team_name, legacy_body, None)
    }

    /// Reads `team:<team_name>` from SQLite, seeding from `legacy_body` when absent and
    /// refreshing SQLite when the disk `readme.md` has a strictly newer modification timestamp
    /// (`legacy_mtime_ms > updated_at_ms`) and different content.
    pub fn load_or_sync_team_guideline(
        &self,
        team_name: &str,
        legacy_body: Option<&str>,
        legacy_mtime_ms: Option<i64>,
    ) -> Result<Option<String>> {
        let clean_team = team_name.trim();
        if clean_team.is_empty() || clean_team.contains('/') || clean_team.contains('\\') || clean_team.contains("..") {
            return Ok(None);
        }
        let key = format!("team:{clean_team}");
        let trimmed_legacy = legacy_body.map(str::trim).filter(|s| !s.is_empty());
        if let Some(rec) = self.get(&key)? {
            if let Some(disk_body) = trimmed_legacy
                && disk_body != rec.body
                && legacy_mtime_ms.is_some_and(|mt| mt > rec.updated_at_ms)
            {
                let updated = self.save(&key, "team", &rec.title, disk_body, "sync:readme")?;
                return Ok(Some(updated.body));
            }
            return Ok(Some(rec.body));
        }
        let Some(body) = trimmed_legacy else {
            return Ok(None);
        };
        let saved = self.save(&key, "team", &format!("{clean_team} 팀 지침"), body, "seed:legacy")?;
        Ok(Some(saved.body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_store_seeds_legacy_updates_version_and_blocks_traversal() {
        let store = GuideStore::open_in_memory().unwrap();

        // First load seeds from legacy file text without modifying files.
        let seeded = store.load_or_seed_team_guideline("마케팅", Some("기존 마케팅 팀 지침 v1")).unwrap();
        assert_eq!(seeded.as_deref(), Some("기존 마케팅 팀 지침 v1"));
        assert_eq!(store.get("team:마케팅").unwrap().unwrap().version, 1);

        // Subsequent update increments version and overrides legacy fallback.
        let v2 = store.save("team:마케팅", "team", "마케팅 팀 지침", "아이폰에서 수정한 새 지침 v2", "iphone").unwrap();
        assert_eq!(v2.version, 2);
        let reloaded = store.load_or_seed_team_guideline("마케팅", Some("기존 마케팅 팀 지침 v1")).unwrap();
        assert_eq!(reloaded.as_deref(), Some("아이폰에서 수정한 새 지침 v2"));

        // Older disk mtime does not overwrite newer DB edits.
        let kept = store
            .load_or_sync_team_guideline("마케팅", Some("오래된 디스크 파일"), Some(v2.updated_at_ms - 1_000))
            .unwrap();
        assert_eq!(kept.as_deref(), Some("아이폰에서 수정한 새 지침 v2"));

        // Strictly newer disk mtime syncs updated readme.md into SQLite.
        let synced = store
            .load_or_sync_team_guideline("마케팅", Some("새로 수정한 readme.md v3"), Some(v2.updated_at_ms + 1_000))
            .unwrap();
        assert_eq!(synced.as_deref(), Some("새로 수정한 readme.md v3"));
        let rec3 = store.get("team:마케팅").unwrap().unwrap();
        assert_eq!(rec3.version, 3);
        assert_eq!(rec3.updated_by, "sync:readme");

        // List & delete work cleanly.
        assert_eq!(store.list(Some("team")).unwrap().len(), 1);
        assert!(store.delete("team:마케팅").unwrap());
        assert!(!store.delete("team:마케팅").unwrap());

        // Traversal and oversized body fail closed.
        assert!(store.save("../etc/passwd", "guide", "bad", "x", "owner").is_err());
        assert!(store.save("guide/bad", "guide", "bad", "x", "owner").is_err());
        assert!(store.save("guide:huge", "guide", "huge", &"a".repeat(MAX_GUIDE_BODY_BYTES + 1), "owner").is_err());
    }
}
