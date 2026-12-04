//! 5-layer SQLite FTS5 personalization memory store, versioned `AuthorRubric` onboarding,
//! `PromptFavorite` & `UserPreferences` persistence, and atomic consent revocation
//! (`POL-DATA-01`..`POL-DATA-04`, `POL-UI-03`).

use pao_core::{extract_origin, is_valid_model_name};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, types::Type};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub use pao_core::coordinator::MemoryLayer;

/// Hard prompt budget ceiling for retrieved personalization/project memories (`POL-DATA-04`).
pub const DEFAULT_MEMORY_TOKEN_CAP: usize = 2_000;

/// Hard prompt budget ceiling for active skill instructions (`POL-DATA-04`).
pub const DEFAULT_SKILL_TOKEN_CAP: usize = 3_000;

/// All 5 canonical memory layers (`pao_core::coordinator::MemoryLayer`).
pub const ALL_MEMORY_LAYERS: [MemoryLayer; 5] = [
    MemoryLayer::AuthorProfile,
    MemoryLayer::SiteMemory,
    MemoryLayer::ProjectMemory,
    MemoryLayer::ExecutionTrace,
    MemoryLayer::EvaluationRecord,
];

/// Layers safe to expose to `blog-writer` (excludes `EvaluationRecord` to prevent reward hacking).
pub const WRITER_ALLOWED_MEMORY_LAYERS: [MemoryLayer; 2] = [MemoryLayer::AuthorProfile, MemoryLayer::ProjectMemory];

const SCHEMA_VERSION: i64 = 2;

const SECRET_PATTERNS_LOWER: &[(&str, &str)] = &[
    ("sk-ant-", "sk-ant-"),
    ("sk-proj-", "sk-proj-"),
    ("ghp_", "ghp_"),
    ("github_pat_", "github_pat_"),
    ("bearer ", "Bearer "),
    ("password=", "password="),
    ("-----begin private key-----", "-----BEGIN PRIVATE KEY-----"),
    ("-----begin rsa private key-----", "-----BEGIN RSA PRIVATE KEY-----"),
    ("-----begin openssh private key-----", "-----BEGIN OPENSSH PRIVATE KEY-----"),
];

pub type Result<T> = std::result::Result<T, MemoryError>;

/// Domain and persistence errors for `pao-memory`.
#[derive(Debug)]
pub enum MemoryError {
    Db(rusqlite::Error),
    Json(serde_json::Error),
    InvalidInput(String),
    AuthorScopeViolation(String),
    OwnerPrivilegeRequired(String),
    RevokedByTombstone(String),
    SecretInPromptForbidden(String),
    NotFound(String),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => write!(f, "sqlite error: {e}"),
            Self::Json(e) => write!(f, "json serialization error: {e}"),
            Self::InvalidInput(msg) => write!(f, "invalid memory input: {msg}"),
            Self::AuthorScopeViolation(msg) => write!(f, "author scope violation: {msg}"),
            Self::OwnerPrivilegeRequired(msg) => write!(f, "owner privilege required: {msg}"),
            Self::RevokedByTombstone(msg) => write!(f, "blocked by consent tombstone: {msg}"),
            Self::SecretInPromptForbidden(msg) => write!(f, "secret in prompt favorite forbidden: {msg}"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
        }
    }
}

impl std::error::Error for MemoryError {}

impl From<rusqlite::Error> for MemoryError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Db(value)
    }
}

impl From<serde_json::Error> for MemoryError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

mod memory_layer_serde {
    use super::{Deserialize, Deserializer, MemoryLayer, Serializer, layer_as_str, parse_layer};

    pub fn serialize<S: Serializer>(layer: &MemoryLayer, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(layer_as_str(*layer))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<MemoryLayer, D::Error> {
        let raw = String::deserialize(deserializer)?;
        parse_layer(&raw).ok_or_else(|| serde::de::Error::custom(format!("unknown MemoryLayer `{raw}`")))
    }
}

pub fn layer_as_str(layer: MemoryLayer) -> &'static str {
    match layer {
        MemoryLayer::AuthorProfile => "author_profile",
        MemoryLayer::SiteMemory => "site_memory",
        MemoryLayer::ProjectMemory => "project_memory",
        MemoryLayer::ExecutionTrace => "execution_trace",
        MemoryLayer::EvaluationRecord => "evaluation_record",
    }
}

pub fn parse_layer(raw: &str) -> Option<MemoryLayer> {
    match raw {
        "author_profile" => Some(MemoryLayer::AuthorProfile),
        "site_memory" => Some(MemoryLayer::SiteMemory),
        "project_memory" => Some(MemoryLayer::ProjectMemory),
        "execution_trace" => Some(MemoryLayer::ExecutionTrace),
        "evaluation_record" => Some(MemoryLayer::EvaluationRecord),
        _ => None,
    }
}

/// Conservative Korean/English token estimate (`chars().count().div_ceil(3)`).
pub fn estimate_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    if chars == 0 { 0 } else { chars.div_ceil(3) }
}

/// Conservative token estimate for a `(title, body)` memory entry (minimum `1` for non-empty rows).
pub fn estimate_entry_tokens(title: &str, body: &str) -> usize {
    (estimate_tokens(title) + estimate_tokens(body)).max(1)
}

/// Canonical SHA-256 digest over trimmed `(title, body)`.
pub fn compute_content_sha256(title: &str, body: &str) -> String {
    let canonical = json!({ "body": body.trim(), "title": title.trim() });
    hex::encode(Sha256::digest(canonical.to_string()))
}

/// Escapes arbitrary user input into a safe SQLite FTS5 `MATCH` expression, or `None` when
/// no alphanumeric/Hangul/CJK search tokens exist (triggering recency fallback).
pub fn sanitize_fts5_query(raw: &str) -> Option<String> {
    let mut seen = BTreeSet::new();
    let mut terms = Vec::new();
    for token in raw.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        let lower = token.to_lowercase();
        if seen.insert(lower) {
            terms.push(format!("\"{token}\""));
            if terms.len() >= 32 {
                break;
            }
        }
    }
    if terms.is_empty() { None } else { Some(terms.join(" OR ")) }
}

/// Persisted row in `memory_entries` paired 1:1 with `memory_fts`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct MemoryEntry {
    pub entry_id: String,
    #[serde(with = "memory_layer_serde")]
    pub layer: MemoryLayer,
    pub author_id: Option<String>,
    pub source_doc_id: Option<String>,
    pub origin: Option<String>,
    pub title: String,
    pub body: String,
    pub content_sha256: String,
    pub token_estimate: usize,
    pub expires_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Input specification for inserting or deduplicating a `MemoryEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMemoryEntry {
    pub entry_id: Option<String>,
    pub layer: MemoryLayer,
    pub author_id: Option<String>,
    pub source_doc_id: Option<String>,
    pub origin: Option<String>,
    pub title: String,
    pub body: String,
    pub expires_at_ms: Option<i64>,
    pub now_ms: Option<i64>,
}

/// Token-bounded context retrieval output (`POL-DATA-04`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct BoundedContext {
    pub entries: Vec<MemoryEntry>,
    pub total_tokens: usize,
    pub token_cap: usize,
    pub truncated_count: usize,
}

/// Onboarding path used to build or revise an `AuthorRubric` (`POL-DATA-02`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RubricOnboardingPath {
    ExistingDocs,
    QuickAb3Picker,
    StartWithBaseline,
}

impl RubricOnboardingPath {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ExistingDocs => "existing_docs",
            Self::QuickAb3Picker => "quick_ab3_picker",
            Self::StartWithBaseline => "start_with_baseline",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "existing_docs" => Some(Self::ExistingDocs),
            "quick_ab3_picker" => Some(Self::QuickAb3Picker),
            "start_with_baseline" => Some(Self::StartWithBaseline),
            _ => None,
        }
    }
}

/// Enforcement weight of an individual `RubricRule` (`POL-DATA-02`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RubricRuleLevel {
    Required,
    Preferred,
    Exception,
}

/// Single author-approved style/structure rule inside an `AuthorRubricRecord`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RubricRule {
    pub rule_id: String,
    pub level: RubricRuleLevel,
    pub statement: String,
    pub good_example: Option<String>,
    pub counter_example: Option<String>,
    pub source_doc_id: Option<String>,
}

/// Versioned per-author rubric scoped to `(author_id, purpose, channel)` (`POL-DATA-02`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AuthorRubricRecord {
    pub rubric_id: String,
    pub author_id: String,
    pub purpose: String,
    pub channel: String,
    pub version: u32,
    pub onboarding_path: RubricOnboardingPath,
    pub rules: Vec<RubricRule>,
    pub active: bool,
    pub created_at_ms: i64,
}

/// Input specification for saving the next `AuthorRubricRecord` version (`v1, v2, ...`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NewAuthorRubric {
    pub rubric_id: Option<String>,
    pub author_id: String,
    pub purpose: String,
    pub channel: String,
    pub onboarding_path: RubricOnboardingPath,
    pub rules: Vec<RubricRule>,
    pub created_at_ms: Option<i64>,
}

/// Session execution mode (`S3` mode selector & `PromptFavorite` filter, `POL-UI-03`, `ORCH-05`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionTaskMode {
    #[default]
    Orchestration,
    GeneralChat,
    BrowserTask,
    BlogPost,
}

impl SessionTaskMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Orchestration => "orchestration",
            Self::GeneralChat => "general_chat",
            Self::BrowserTask => "browser_task",
            Self::BlogPost => "blog_post",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "orchestration" => Some(Self::Orchestration),
            "general_chat" => Some(Self::GeneralChat),
            "browser_task" => Some(Self::BrowserTask),
            "blog_post" => Some(Self::BlogPost),
            _ => None,
        }
    }
}

/// Visibility and write-authority scope of a `PromptFavoriteRecord` (`POL-UI-03`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PromptScope {
    Personal,
    OwnerShared,
}

impl PromptScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::OwnerShared => "owner_shared",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "personal" => Some(Self::Personal),
            "owner_shared" => Some(Self::OwnerShared),
            _ => None,
        }
    }
}

/// Persisted prompt/skill quick-chip favorite (`POL-UI-03`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PromptFavoriteRecord {
    pub id: String,
    pub author_id: Option<String>,
    pub scope: PromptScope,
    pub task_mode: SessionTaskMode,
    pub label: String,
    pub body: String,
    pub default_url: Option<String>,
    pub pinned: bool,
    pub sort_order: i32,
}

fn default_true() -> bool {
    true
}

/// Per-author non-sensitive UI preferences (`Personal Settings`, `POL-UI-03`, `ORCH-09`, `ORCH-10`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct UserPreferencesRecord {
    pub author_id: String,
    /// `"system" | "light" | "dark"`
    pub theme: String,
    pub default_mode: SessionTaskMode,
    pub default_model: Option<String>,
    pub cellular_preview_fallback: bool,
    pub notifications_enabled: bool,
    /// When `true` (default), complex multi-step Auto tasks propose a plan card for confirmation (`ORCH-10`).
    #[serde(default = "default_true")]
    pub complex_plan_confirm: bool,
    /// Opt-in cross-platform auto fallback when a platform exhausts all tiers (`ORCH-09`). Default `false`.
    #[serde(default)]
    pub cross_platform_fallback: bool,
    /// Explicit priority list of approved profile IDs allowed for cross-platform fallback (`ORCH-09`).
    #[serde(default)]
    pub cross_platform_priority: Vec<String>,
}

impl UserPreferencesRecord {
    pub fn default_for(author_id: impl Into<String>) -> Self {
        Self {
            author_id: author_id.into(),
            theme: "system".into(),
            default_mode: SessionTaskMode::Orchestration,
            default_model: None,
            cellular_preview_fallback: true,
            notifications_enabled: true,
            complex_plan_confirm: true,
            cross_platform_fallback: false,
            cross_platform_priority: Vec::new(),
        }
    }
}

/// Summary of rows purged and tombstoned by `MemoryStore::revoke_author_consent` (`POL-DATA-03`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RevocationSummary {
    pub author_id: String,
    pub deleted_memory_entries: usize,
    pub deleted_rubric_rules: usize,
    pub deleted_rubric_versions: usize,
    pub deleted_prompt_favorites: usize,
    pub tombstones_recorded: usize,
}

/// SQLite-backed 5-layer FTS5 memory, `AuthorRubric`, `PromptFavorite`, and `UserPreferences` store.
pub struct MemoryStore {
    conn: Connection,
}

impl MemoryStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            return Err(MemoryError::InvalidInput(format!(
                "memory db schema {v} is newer than supported version ({SCHEMA_VERSION})"
            )));
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS memory_entries (
                entry_id TEXT PRIMARY KEY,
                layer TEXT NOT NULL,
                author_id TEXT,
                source_doc_id TEXT,
                origin TEXT,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                content_sha256 TEXT NOT NULL,
                token_estimate INTEGER NOT NULL,
                expires_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_memory_entries_dedup
                ON memory_entries (layer, IFNULL(author_id, ''), content_sha256);
             CREATE INDEX IF NOT EXISTS idx_memory_entries_author_layer
                ON memory_entries (author_id, layer);
             CREATE INDEX IF NOT EXISTS idx_memory_entries_updated
                ON memory_entries (updated_at_ms DESC, entry_id ASC);
             CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts
                USING fts5(entry_id UNINDEXED, title, body);
             CREATE TABLE IF NOT EXISTS consent_tombstones (
                tombstone_id TEXT PRIMARY KEY,
                author_id TEXT NOT NULL,
                source_doc_id TEXT,
                content_sha256 TEXT,
                revoked_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_consent_tombstones_doc
                ON consent_tombstones (author_id, source_doc_id);
             CREATE INDEX IF NOT EXISTS idx_consent_tombstones_hash
                ON consent_tombstones (author_id, content_sha256);
             CREATE TABLE IF NOT EXISTS author_rubrics (
                rubric_id TEXT NOT NULL,
                author_id TEXT NOT NULL,
                purpose TEXT NOT NULL,
                channel TEXT NOT NULL,
                version INTEGER NOT NULL,
                onboarding_path TEXT NOT NULL,
                rules_json TEXT NOT NULL,
                active INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (rubric_id, version)
             );
             CREATE INDEX IF NOT EXISTS idx_author_rubrics_lookup
                ON author_rubrics (author_id, purpose, channel, active, version DESC);
             CREATE TABLE IF NOT EXISTS prompt_favorites (
                id TEXT PRIMARY KEY,
                author_id TEXT,
                scope TEXT NOT NULL,
                task_mode TEXT NOT NULL,
                label TEXT NOT NULL,
                body TEXT NOT NULL,
                default_url TEXT,
                pinned INTEGER NOT NULL,
                sort_order INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_prompt_favorites_scope_author
                ON prompt_favorites (scope, author_id, pinned DESC, sort_order ASC);
             CREATE TABLE IF NOT EXISTS user_preferences (
                author_id TEXT PRIMARY KEY,
                theme TEXT NOT NULL,
                default_mode TEXT NOT NULL,
                default_model TEXT,
                cellular_preview_fallback INTEGER NOT NULL,
                notifications_enabled INTEGER NOT NULL,
                complex_plan_confirm INTEGER NOT NULL DEFAULT 1,
                cross_platform_fallback INTEGER NOT NULL DEFAULT 0,
                cross_platform_priority_json TEXT NOT NULL DEFAULT '[]'
             );",
        )?;
        for ddl in [
            "ALTER TABLE user_preferences ADD COLUMN complex_plan_confirm INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE user_preferences ADD COLUMN cross_platform_fallback INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE user_preferences ADD COLUMN cross_platform_priority_json TEXT NOT NULL DEFAULT '[]'",
        ] {
            match conn.execute(ddl, []) {
                Ok(_) => {}
                Err(rusqlite::Error::SqliteFailure(_, Some(msg)))
                    if msg.to_ascii_lowercase().contains("duplicate column name") => {}
                Err(e) => return Err(e.into()),
            }
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self { conn })
    }

    // ========================================================================
    // 1. 5-Layer SQLite FTS5 Memory (`POL-DATA-01`, `POL-DATA-03`, `POL-DATA-04`)
    // ========================================================================

    /// Inserts a memory entry or refreshes an identical `(layer, author_id, content_sha256)` entry,
    /// keeping `memory_fts` synchronized and enforcing author isolation + tombstone blocking.
    pub fn upsert_entry(&mut self, input: NewMemoryEntry) -> Result<MemoryEntry> {
        let title = input.title.trim().to_string();
        let body = input.body.trim().to_string();
        if title.is_empty() || body.is_empty() {
            return Err(MemoryError::InvalidInput("memory entry title and body must be non-empty".into()));
        }

        let author_id = normalize_optional_author(input.author_id.as_deref())?;
        if input.layer == MemoryLayer::AuthorProfile && author_id.is_none() {
            return Err(MemoryError::AuthorScopeViolation(
                "MemoryLayer::AuthorProfile requires a non-empty author_id".into(),
            ));
        }

        let source_doc_id = clean_optional(input.source_doc_id.as_deref());
        let origin = clean_optional(input.origin.as_deref());
        let content_sha256 = compute_content_sha256(&title, &body);
        let token_estimate = estimate_entry_tokens(&title, &body);
        let at_ms = input.now_ms.unwrap_or_else(now_ms);
        let layer_str = layer_as_str(input.layer);

        let tx = self.conn.transaction()?;
        ensure_not_tombstoned(&tx, author_id.as_deref(), source_doc_id.as_deref(), &content_sha256)?;

        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT entry_id, created_at_ms
                 FROM memory_entries
                 WHERE layer = ?1 AND IFNULL(author_id, '') = IFNULL(?2, '') AND content_sha256 = ?3
                 LIMIT 1",
                params![layer_str, author_id.as_deref(), &content_sha256],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        if let Some((existing_id, created_at_ms)) = existing {
            tx.execute(
                "UPDATE memory_entries
                 SET source_doc_id = COALESCE(?1, source_doc_id),
                     origin = COALESCE(?2, origin),
                     title = ?3,
                     body = ?4,
                     token_estimate = ?5,
                     expires_at_ms = ?6,
                     updated_at_ms = ?7
                 WHERE entry_id = ?8",
                params![
                    source_doc_id.as_deref(),
                    origin.as_deref(),
                    &title,
                    &body,
                    token_estimate as i64,
                    input.expires_at_ms,
                    at_ms,
                    &existing_id,
                ],
            )?;
            sync_fts_entry(&tx, &existing_id, &title, &body)?;
            let updated = tx.query_row(
                "SELECT entry_id, layer, author_id, source_doc_id, origin, title, body,
                        content_sha256, token_estimate, expires_at_ms, created_at_ms, updated_at_ms
                 FROM memory_entries
                 WHERE entry_id = ?1",
                [&existing_id],
                row_to_memory_entry,
            )?;
            debug_assert_eq!(updated.created_at_ms, created_at_ms);
            tx.commit()?;
            return Ok(updated);
        }

        let entry_id = match input.entry_id {
            Some(raw) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    return Err(MemoryError::InvalidInput("entry_id cannot be blank when provided".into()));
                }
                let collision: Option<Option<String>> = tx
                    .query_row("SELECT author_id FROM memory_entries WHERE entry_id = ?1", [&trimmed], |r| r.get(0))
                    .optional()?;
                if let Some(existing_owner) = collision {
                    if existing_owner != author_id {
                        return Err(MemoryError::AuthorScopeViolation(format!(
                            "entry_id `{trimmed}` belongs to a different author scope"
                        )));
                    }
                    return Err(MemoryError::InvalidInput(format!("duplicate entry_id `{trimmed}`")));
                }
                trimmed
            }
            None => Uuid::now_v7().to_string(),
        };

        let entry = MemoryEntry {
            entry_id,
            layer: input.layer,
            author_id,
            source_doc_id,
            origin,
            title,
            body,
            content_sha256,
            token_estimate,
            expires_at_ms: input.expires_at_ms,
            created_at_ms: at_ms,
            updated_at_ms: at_ms,
        };

        tx.execute(
            "INSERT INTO memory_entries (
                entry_id, layer, author_id, source_doc_id, origin, title, body,
                content_sha256, token_estimate, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                &entry.entry_id,
                layer_str,
                entry.author_id.as_deref(),
                entry.source_doc_id.as_deref(),
                entry.origin.as_deref(),
                &entry.title,
                &entry.body,
                &entry.content_sha256,
                entry.token_estimate as i64,
                entry.expires_at_ms,
                entry.created_at_ms,
                entry.updated_at_ms,
            ],
        )?;
        sync_fts_entry(&tx, &entry.entry_id, &entry.title, &entry.body)?;
        tx.commit()?;
        Ok(entry)
    }

    /// Scoped search enforcing `author_id` partition isolation (`POL-DATA-01`), expiration filtering,
    /// and safe SQLite FTS5 matching with recency fallback when `query` has no searchable tokens.
    pub fn search_scoped(
        &self,
        author_id: Option<&str>,
        allowed_layers: &[MemoryLayer],
        query: &str,
        limit: usize,
        now_ms: i64,
    ) -> Result<Vec<MemoryEntry>> {
        let normalized_author = normalize_optional_author(author_id)?;
        if allowed_layers.contains(&MemoryLayer::AuthorProfile) && normalized_author.is_none() {
            return Err(MemoryError::AuthorScopeViolation(
                "querying MemoryLayer::AuthorProfile requires a non-empty author_id".into(),
            ));
        }
        if allowed_layers.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let layers_csv = build_layers_csv(allowed_layers);
        let limit_i64 = limit.min(i64::MAX as usize) as i64;

        if let Some(fts_query) = sanitize_fts5_query(query) {
            let mut stmt = self.conn.prepare(
                "SELECT m.entry_id, m.layer, m.author_id, m.source_doc_id, m.origin,
                        m.title, m.body, m.content_sha256, m.token_estimate,
                        m.expires_at_ms, m.created_at_ms, m.updated_at_ms
                 FROM memory_fts
                 JOIN memory_entries m ON m.entry_id = memory_fts.entry_id
                 WHERE memory_fts MATCH ?1
                   AND INSTR(?2, ',' || m.layer || ',') > 0
                   AND (
                       (m.layer = 'author_profile' AND ?3 IS NOT NULL AND m.author_id = ?3)
                       OR (m.layer != 'author_profile' AND (m.author_id IS NULL OR (?3 IS NOT NULL AND m.author_id = ?3)))
                   )
                   AND (m.expires_at_ms IS NULL OR m.expires_at_ms > ?4)
                 ORDER BY bm25(memory_fts) ASC, m.updated_at_ms DESC, m.entry_id ASC
                 LIMIT ?5",
            )?;
            let rows = stmt
                .query_map(
                    params![fts_query, layers_csv, normalized_author.as_deref(), now_ms, limit_i64],
                    row_to_memory_entry,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            return Ok(rows);
        }

        let mut stmt = self.conn.prepare(
            "SELECT m.entry_id, m.layer, m.author_id, m.source_doc_id, m.origin,
                    m.title, m.body, m.content_sha256, m.token_estimate,
                    m.expires_at_ms, m.created_at_ms, m.updated_at_ms
             FROM memory_entries m
             WHERE INSTR(?1, ',' || m.layer || ',') > 0
               AND (
                   (m.layer = 'author_profile' AND ?2 IS NOT NULL AND m.author_id = ?2)
                   OR (m.layer != 'author_profile' AND (m.author_id IS NULL OR (?2 IS NOT NULL AND m.author_id = ?2)))
               )
               AND (m.expires_at_ms IS NULL OR m.expires_at_ms > ?3)
             ORDER BY m.updated_at_ms DESC, m.entry_id ASC
             LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(params![layers_csv, normalized_author.as_deref(), now_ms, limit_i64], row_to_memory_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Bounded FTS5 context retrieval strictly capping total estimated tokens at `memory_token_cap` (`POL-DATA-04`).
    pub fn retrieve_context(
        &self,
        author_id: &str,
        query: &str,
        memory_token_cap: usize,
        now_ms: i64,
    ) -> Result<BoundedContext> {
        let author = require_author_id(author_id, "retrieve_context")?;
        self.retrieve_context_scoped(Some(&author), &ALL_MEMORY_LAYERS, query, memory_token_cap, now_ms)
    }

    /// Layer-filtered variant of `retrieve_context` (e.g. `WRITER_ALLOWED_MEMORY_LAYERS` for `blog-writer`).
    pub fn retrieve_context_scoped(
        &self,
        author_id: Option<&str>,
        allowed_layers: &[MemoryLayer],
        query: &str,
        memory_token_cap: usize,
        now_ms: i64,
    ) -> Result<BoundedContext> {
        let normalized_author = normalize_optional_author(author_id)?;
        if allowed_layers.contains(&MemoryLayer::AuthorProfile) && normalized_author.is_none() {
            return Err(MemoryError::AuthorScopeViolation(
                "BoundedContext over AuthorProfile requires a non-empty author_id".into(),
            ));
        }
        if memory_token_cap == 0 || allowed_layers.is_empty() {
            return Ok(BoundedContext {
                entries: Vec::new(),
                total_tokens: 0,
                token_cap: memory_token_cap,
                truncated_count: 0,
            });
        }

        let fetch_limit = memory_token_cap.saturating_add(128).min(4_096);
        let candidates =
            self.search_scoped(normalized_author.as_deref(), allowed_layers, query, fetch_limit, now_ms)?;

        let mut entries = Vec::new();
        let mut total_tokens = 0usize;
        let mut truncated_count = 0usize;

        for mut entry in candidates {
            let est = estimate_entry_tokens(&entry.title, &entry.body).max(entry.token_estimate);
            entry.token_estimate = est;
            if total_tokens.saturating_add(est) <= memory_token_cap {
                total_tokens += est;
                entries.push(entry);
            } else {
                truncated_count += 1;
            }
        }

        Ok(BoundedContext { entries, total_tokens, token_cap: memory_token_cap, truncated_count })
    }

    // ========================================================================
    // 2. `AuthorRubric` 2+1 Onboarding & Version Control (`POL-DATA-02`)
    // ========================================================================

    /// Saves a new immutable rubric version (`v1, v2, ...`) and activates it for `(author_id, purpose, channel)`.
    pub fn save_rubric_version(&mut self, input: NewAuthorRubric) -> Result<AuthorRubricRecord> {
        let author_id = require_author_id(&input.author_id, "save_rubric_version")?;
        let purpose = input.purpose.trim().to_string();
        let channel = input.channel.trim().to_string();
        if purpose.is_empty() || channel.is_empty() {
            return Err(MemoryError::InvalidInput("rubric purpose and channel must be non-empty".into()));
        }
        if input.rules.is_empty() {
            return Err(MemoryError::InvalidInput("AuthorRubric must contain at least one rule".into()));
        }

        let mut normalized_rules = Vec::with_capacity(input.rules.len());
        let mut seen_rule_ids = BTreeSet::new();
        for rule in input.rules {
            let rule_id = rule.rule_id.trim().to_string();
            let statement = rule.statement.trim().to_string();
            if rule_id.is_empty() || statement.is_empty() {
                return Err(MemoryError::InvalidInput("rubric rule_id and statement must be non-empty".into()));
            }
            if !seen_rule_ids.insert(rule_id.clone()) {
                return Err(MemoryError::InvalidInput(format!("duplicate rule_id `{rule_id}` in rubric")));
            }
            normalized_rules.push(RubricRule {
                rule_id,
                level: rule.level,
                statement,
                good_example: clean_optional(rule.good_example.as_deref()),
                counter_example: clean_optional(rule.counter_example.as_deref()),
                source_doc_id: clean_optional(rule.source_doc_id.as_deref()),
            });
        }

        let tx = self.conn.transaction()?;
        for rule in &normalized_rules {
            let rule_hash = compute_content_sha256(&rule.rule_id, &rule.statement);
            ensure_not_tombstoned(&tx, Some(&author_id), rule.source_doc_id.as_deref(), &rule_hash)?;
        }

        let rubric_id = match input.rubric_id {
            Some(raw) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    return Err(MemoryError::InvalidInput("rubric_id cannot be blank when provided".into()));
                }
                let existing_meta: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT author_id, purpose, channel FROM author_rubrics WHERE rubric_id = ?1 LIMIT 1",
                        [&trimmed],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if let Some((owner, existing_purpose, existing_channel)) = existing_meta {
                    if owner != author_id {
                        return Err(MemoryError::AuthorScopeViolation(format!(
                            "rubric `{trimmed}` belongs to another author"
                        )));
                    }
                    if existing_purpose != purpose || existing_channel != channel {
                        return Err(MemoryError::InvalidInput(format!(
                            "rubric `{trimmed}` is already bound to ({existing_purpose}, {existing_channel})"
                        )));
                    }
                }
                trimmed
            }
            None => {
                let existing_id: Option<String> = tx
                    .query_row(
                        "SELECT rubric_id FROM author_rubrics
                         WHERE author_id = ?1 AND purpose = ?2 AND channel = ?3
                         ORDER BY version DESC LIMIT 1",
                        params![&author_id, &purpose, &channel],
                        |r| r.get(0),
                    )
                    .optional()?;
                existing_id.unwrap_or_else(|| Uuid::now_v7().to_string())
            }
        };

        let max_version: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM author_rubrics WHERE rubric_id = ?1 AND author_id = ?2",
            params![&rubric_id, &author_id],
            |r| r.get(0),
        )?;
        let version = (max_version as u32).saturating_add(1);
        let created_at_ms = input.created_at_ms.unwrap_or_else(now_ms);
        let rules_json = serde_json::to_string(&normalized_rules)?;

        tx.execute(
            "UPDATE author_rubrics SET active = 0 WHERE author_id = ?1 AND purpose = ?2 AND channel = ?3 AND active != 0",
            params![&author_id, &purpose, &channel],
        )?;
        tx.execute(
            "INSERT INTO author_rubrics (
                rubric_id, author_id, purpose, channel, version, onboarding_path, rules_json, active, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
            params![
                &rubric_id,
                &author_id,
                &purpose,
                &channel,
                i64::from(version),
                input.onboarding_path.as_str(),
                &rules_json,
                created_at_ms,
            ],
        )?;
        tx.commit()?;

        Ok(AuthorRubricRecord {
            rubric_id,
            author_id,
            purpose,
            channel,
            version,
            onboarding_path: input.onboarding_path,
            rules: normalized_rules,
            active: true,
            created_at_ms,
        })
    }

    /// Returns the currently active `AuthorRubricRecord` for `(author_id, purpose, channel)`.
    pub fn active_rubric(&self, author_id: &str, purpose: &str, channel: &str) -> Result<Option<AuthorRubricRecord>> {
        let author_id = require_author_id(author_id, "active_rubric")?;
        let row = self
            .conn
            .query_row(
                "SELECT rubric_id, author_id, purpose, channel, version,
                        onboarding_path, rules_json, active, created_at_ms
                 FROM author_rubrics
                 WHERE author_id = ?1 AND purpose = ?2 AND channel = ?3 AND active != 0
                 ORDER BY version DESC
                 LIMIT 1",
                params![author_id, purpose.trim(), channel.trim()],
                row_to_rubric_record,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists all versions of `rubric_id` owned by `author_id` (`AuthorScopeViolation` on cross-author access).
    pub fn list_rubric_versions(&self, author_id: &str, rubric_id: &str) -> Result<Vec<AuthorRubricRecord>> {
        let author_id = require_author_id(author_id, "list_rubric_versions")?;
        let rubric_id = rubric_id.trim();
        let owner: Option<String> = self
            .conn
            .query_row("SELECT author_id FROM author_rubrics WHERE rubric_id = ?1 LIMIT 1", [rubric_id], |r| r.get(0))
            .optional()?;
        if let Some(existing_owner) = owner
            && existing_owner != author_id
        {
            return Err(MemoryError::AuthorScopeViolation(format!(
                "author `{author_id}` cannot access rubric `{rubric_id}`"
            )));
        }

        let mut stmt = self.conn.prepare(
            "SELECT rubric_id, author_id, purpose, channel, version,
                    onboarding_path, rules_json, active, created_at_ms
             FROM author_rubrics
             WHERE rubric_id = ?1 AND author_id = ?2
             ORDER BY version ASC",
        )?;
        let records = stmt
            .query_map(params![rubric_id, author_id], row_to_rubric_record)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(records)
    }

    /// Atomically rolls back `(author_id, rubric_id)` so `target_version` becomes the sole active rubric.
    pub fn rollback_rubric_version(
        &mut self,
        author_id: &str,
        rubric_id: &str,
        target_version: u32,
    ) -> Result<AuthorRubricRecord> {
        let author_id = require_author_id(author_id, "rollback_rubric_version")?;
        let rubric_id = rubric_id.trim();
        if rubric_id.is_empty() || target_version == 0 {
            return Err(MemoryError::InvalidInput("rubric_id must be non-empty and target_version >= 1".into()));
        }

        let tx = self.conn.transaction()?;
        let meta: Option<(String, String, String)> = tx
            .query_row(
                "SELECT author_id, purpose, channel FROM author_rubrics WHERE rubric_id = ?1 LIMIT 1",
                [rubric_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let Some((owner, purpose, channel)) = meta else {
            return Err(MemoryError::NotFound(format!("rubric `{rubric_id}` not found")));
        };
        if owner != author_id {
            return Err(MemoryError::AuthorScopeViolation(format!(
                "author `{author_id}` cannot roll back rubric `{rubric_id}` owned by another author"
            )));
        }

        let mut target = tx
            .query_row(
                "SELECT rubric_id, author_id, purpose, channel, version,
                        onboarding_path, rules_json, active, created_at_ms
                 FROM author_rubrics
                 WHERE rubric_id = ?1 AND author_id = ?2 AND version = ?3",
                params![rubric_id, &author_id, i64::from(target_version)],
                row_to_rubric_record,
            )
            .optional()?
            .ok_or_else(|| {
                MemoryError::NotFound(format!("rubric `{rubric_id}` version v{target_version} not found"))
            })?;

        tx.execute(
            "UPDATE author_rubrics SET active = 0 WHERE author_id = ?1 AND purpose = ?2 AND channel = ?3",
            params![&author_id, &purpose, &channel],
        )?;
        tx.execute(
            "UPDATE author_rubrics SET active = 1 WHERE rubric_id = ?1 AND author_id = ?2 AND version = ?3",
            params![rubric_id, &author_id, i64::from(target_version)],
        )?;
        tx.commit()?;

        target.active = true;
        Ok(target)
    }

    // ========================================================================
    // 3. `PromptFavorite` & `UserPreferences` (`POL-UI-03`)
    // ========================================================================

    /// Saves or updates a `PromptFavoriteRecord`, blocking embedded secrets (`SecretInPromptForbidden`),
    /// enforcing `author_id` isolation on `Personal` favorites, and requiring `is_owner` for `OwnerShared`.
    pub fn save_prompt_favorite(
        &mut self,
        actor_author_id: Option<&str>,
        is_owner: bool,
        record: &PromptFavoriteRecord,
    ) -> Result<PromptFavoriteRecord> {
        let id = record.id.trim().to_string();
        let label = record.label.trim().to_string();
        let body = record.body.trim().to_string();
        if id.is_empty() || label.is_empty() || body.is_empty() {
            return Err(MemoryError::InvalidInput("prompt favorite id, label, and body must be non-empty".into()));
        }

        ensure_no_embedded_secret(&label)?;
        ensure_no_embedded_secret(&body)?;
        let default_url = clean_optional(record.default_url.as_deref());
        if let Some(url) = &default_url {
            ensure_no_embedded_secret(url)?;
            if extract_origin(url, false).is_none() {
                return Err(MemoryError::InvalidInput(format!(
                    "prompt favorite default_url must be a valid http(s) URL without userinfo: {url}"
                )));
            }
        }

        let normalized_actor = normalize_optional_author(actor_author_id)?;
        let stored_author = match record.scope {
            PromptScope::Personal => {
                let actor = normalized_actor.ok_or_else(|| {
                    MemoryError::AuthorScopeViolation("Personal prompt favorite requires actor_author_id".into())
                })?;
                let record_owner = normalize_optional_author(record.author_id.as_deref())?.ok_or_else(|| {
                    MemoryError::AuthorScopeViolation("Personal prompt favorite requires record.author_id".into())
                })?;
                if record_owner != actor {
                    return Err(MemoryError::AuthorScopeViolation(format!(
                        "author `{actor}` cannot write Personal prompt favorite for `{record_owner}`"
                    )));
                }
                Some(actor)
            }
            PromptScope::OwnerShared => {
                if !is_owner {
                    return Err(MemoryError::OwnerPrivilegeRequired(
                        "only Owner (is_owner == true) can create or modify OwnerShared prompt favorites".into(),
                    ));
                }
                None
            }
        };

        let tx = self.conn.transaction()?;
        let existing: Option<(String, Option<String>)> = tx
            .query_row("SELECT scope, author_id FROM prompt_favorites WHERE id = ?1", [&id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;

        if let Some((existing_scope_raw, existing_owner)) = existing {
            let existing_scope = PromptScope::parse(&existing_scope_raw).unwrap_or(PromptScope::Personal);
            match existing_scope {
                PromptScope::Personal => {
                    if record.scope != PromptScope::Personal || existing_owner != stored_author {
                        return Err(MemoryError::AuthorScopeViolation(format!(
                            "cannot overwrite Personal prompt favorite `{id}` owned by another author"
                        )));
                    }
                }
                PromptScope::OwnerShared => {
                    if !is_owner || record.scope != PromptScope::OwnerShared {
                        return Err(MemoryError::OwnerPrivilegeRequired(format!(
                            "cannot overwrite OwnerShared prompt favorite `{id}` without Owner privilege"
                        )));
                    }
                }
            }
        }

        let saved = PromptFavoriteRecord {
            id,
            author_id: stored_author,
            scope: record.scope,
            task_mode: record.task_mode,
            label,
            body,
            default_url,
            pinned: record.pinned,
            sort_order: record.sort_order,
        };

        tx.execute(
            "INSERT INTO prompt_favorites (
                id, author_id, scope, task_mode, label, body, default_url, pinned, sort_order
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                author_id = excluded.author_id,
                scope = excluded.scope,
                task_mode = excluded.task_mode,
                label = excluded.label,
                body = excluded.body,
                default_url = excluded.default_url,
                pinned = excluded.pinned,
                sort_order = excluded.sort_order",
            params![
                &saved.id,
                saved.author_id.as_deref(),
                saved.scope.as_str(),
                saved.task_mode.as_str(),
                &saved.label,
                &saved.body,
                saved.default_url.as_deref(),
                i64::from(saved.pinned),
                saved.sort_order,
            ],
        )?;
        tx.commit()?;
        Ok(saved)
    }

    /// Lists an author's `Personal` prompt favorites together with read-only `OwnerShared` templates,
    /// never exposing another author's `Personal` favorites.
    pub fn list_prompt_favorites(
        &self,
        author_id: &str,
        task_mode: Option<SessionTaskMode>,
    ) -> Result<Vec<PromptFavoriteRecord>> {
        let author_id = require_author_id(author_id, "list_prompt_favorites")?;
        let mode_filter = task_mode.map(|m| m.as_str().to_string());
        let mut stmt = self.conn.prepare(
            "SELECT id, author_id, scope, task_mode, label, body, default_url, pinned, sort_order
             FROM prompt_favorites
             WHERE ((scope = 'personal' AND author_id = ?1) OR scope = 'owner_shared')
               AND (?2 IS NULL OR task_mode = ?2)
             ORDER BY pinned DESC, sort_order ASC, id ASC",
        )?;
        let items = stmt
            .query_map(params![author_id, mode_filter.as_deref()], row_to_prompt_favorite)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Deletes a `PromptFavoriteRecord` after verifying `Personal` ownership or `OwnerShared` privilege.
    pub fn delete_prompt_favorite(&mut self, actor_author_id: Option<&str>, is_owner: bool, id: &str) -> Result<()> {
        let id = id.trim();
        if id.is_empty() {
            return Err(MemoryError::InvalidInput("prompt favorite id must be non-empty".into()));
        }
        let normalized_actor = normalize_optional_author(actor_author_id)?;

        let tx = self.conn.transaction()?;
        let existing: Option<(String, Option<String>)> = tx
            .query_row("SELECT scope, author_id FROM prompt_favorites WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;

        let Some((scope_raw, owner)) = existing else {
            return Err(MemoryError::NotFound(format!("prompt favorite `{id}` not found")));
        };
        let scope = PromptScope::parse(&scope_raw).unwrap_or(PromptScope::Personal);
        match scope {
            PromptScope::Personal => {
                let Some(actor) = normalized_actor else {
                    return Err(MemoryError::AuthorScopeViolation(
                        "deleting a Personal prompt favorite requires actor_author_id".into(),
                    ));
                };
                if owner.as_deref() != Some(actor.as_str()) {
                    return Err(MemoryError::AuthorScopeViolation(format!(
                        "author `{actor}` cannot delete another author's Personal prompt favorite `{id}`"
                    )));
                }
            }
            PromptScope::OwnerShared => {
                if !is_owner {
                    return Err(MemoryError::OwnerPrivilegeRequired(format!(
                        "only Owner can delete OwnerShared prompt favorite `{id}`"
                    )));
                }
            }
        }

        tx.execute("DELETE FROM prompt_favorites WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Saves validated per-author `UserPreferencesRecord` (`theme` in `system | light | dark`).
    pub fn save_user_preferences(&mut self, prefs: &UserPreferencesRecord) -> Result<UserPreferencesRecord> {
        let author_id = require_author_id(&prefs.author_id, "save_user_preferences")?;
        let theme = prefs.theme.trim().to_ascii_lowercase();
        if !matches!(theme.as_str(), "system" | "light" | "dark") {
            return Err(MemoryError::InvalidInput(format!(
                "invalid theme `{}` (expected system, light, or dark)",
                prefs.theme
            )));
        }

        let default_model = clean_optional(prefs.default_model.as_deref());
        if let Some(model) = &default_model {
            ensure_no_embedded_secret(model)?;
            if !is_valid_model_name(model) {
                return Err(MemoryError::InvalidInput(format!("invalid default_model `{model}`")));
            }
        }

        let mut cross_platform_priority = Vec::new();
        let mut seen_priority = BTreeSet::new();
        for raw in &prefs.cross_platform_priority {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            ensure_no_embedded_secret(trimmed)?;
            if seen_priority.insert(trimmed.to_string()) {
                cross_platform_priority.push(trimmed.to_string());
            }
        }

        let saved = UserPreferencesRecord {
            author_id,
            theme,
            default_mode: prefs.default_mode,
            default_model,
            cellular_preview_fallback: prefs.cellular_preview_fallback,
            notifications_enabled: prefs.notifications_enabled,
            complex_plan_confirm: prefs.complex_plan_confirm,
            cross_platform_fallback: prefs.cross_platform_fallback,
            cross_platform_priority,
        };
        let priority_json = serde_json::to_string(&saved.cross_platform_priority)?;

        self.conn.execute(
            "INSERT INTO user_preferences (
                author_id, theme, default_mode, default_model, cellular_preview_fallback, notifications_enabled,
                complex_plan_confirm, cross_platform_fallback, cross_platform_priority_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(author_id) DO UPDATE SET
                theme = excluded.theme,
                default_mode = excluded.default_mode,
                default_model = excluded.default_model,
                cellular_preview_fallback = excluded.cellular_preview_fallback,
                notifications_enabled = excluded.notifications_enabled,
                complex_plan_confirm = excluded.complex_plan_confirm,
                cross_platform_fallback = excluded.cross_platform_fallback,
                cross_platform_priority_json = excluded.cross_platform_priority_json",
            params![
                &saved.author_id,
                &saved.theme,
                saved.default_mode.as_str(),
                saved.default_model.as_deref(),
                i64::from(saved.cellular_preview_fallback),
                i64::from(saved.notifications_enabled),
                i64::from(saved.complex_plan_confirm),
                i64::from(saved.cross_platform_fallback),
                &priority_json,
            ],
        )?;
        Ok(saved)
    }

    /// Fetches stored `UserPreferencesRecord` for `author_id`, or `None` if not yet customized.
    pub fn get_user_preferences(&self, author_id: &str) -> Result<Option<UserPreferencesRecord>> {
        let author_id = require_author_id(author_id, "get_user_preferences")?;
        let prefs = self
            .conn
            .query_row(
                "SELECT author_id, theme, default_mode, default_model, cellular_preview_fallback,
                        notifications_enabled, complex_plan_confirm, cross_platform_fallback,
                        cross_platform_priority_json
                 FROM user_preferences
                 WHERE author_id = ?1",
                [author_id],
                row_to_user_preferences,
            )
            .optional()?;
        Ok(prefs)
    }

    /// Fetches stored `UserPreferencesRecord` for `author_id`, falling back to safe defaults.
    pub fn user_preferences_or_default(&self, author_id: &str) -> Result<UserPreferencesRecord> {
        let author_id = require_author_id(author_id, "user_preferences_or_default")?;
        Ok(self.get_user_preferences(&author_id)?.unwrap_or_else(|| UserPreferencesRecord::default_for(author_id)))
    }

    // ========================================================================
    // 4. Atomic Consent Revocation & Cascading Purge (`POL-DATA-03`)
    // ========================================================================

    /// Atomically purges an author's consented source documents and all derived memory/FTS/rubric/favorite
    /// artifacts inside a single SQLite transaction, recording permanent tombstones in `consent_tombstones`.
    pub fn revoke_author_consent(
        &mut self,
        author_id: &str,
        source_doc_ids: &[String],
        delete_all: bool,
        now_ms: i64,
    ) -> Result<RevocationSummary> {
        let author_id = require_author_id(author_id, "revoke_author_consent")?;
        let mut target_docs = BTreeSet::new();
        for raw in source_doc_ids {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                target_docs.insert(trimmed.to_string());
            }
        }
        if !delete_all && target_docs.is_empty() {
            return Err(MemoryError::InvalidInput(
                "revoke_author_consent requires non-empty source_doc_ids when delete_all is false".into(),
            ));
        }

        let tx = self.conn.transaction()?;
        let mut deleted_memory_entries = 0usize;
        let mut deleted_rubric_rules = 0usize;
        let mut deleted_rubric_versions = 0usize;
        let mut deleted_prompt_favorites = 0usize;
        let mut tombstones_to_insert: BTreeSet<(Option<String>, Option<String>)> = BTreeSet::new();

        for doc_id in &target_docs {
            tombstones_to_insert.insert((Some(doc_id.clone()), None));
        }

        let author_entries: Vec<(String, Option<String>, String)> = {
            let mut stmt = tx.prepare(
                "SELECT entry_id, source_doc_id, content_sha256
                 FROM memory_entries
                 WHERE author_id = ?1",
            )?;
            stmt.query_map([&author_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };

        for (entry_id, doc_opt, content_sha256) in author_entries {
            let should_delete = delete_all || doc_opt.as_ref().is_some_and(|d| target_docs.contains(d));
            if should_delete {
                tx.execute("DELETE FROM memory_fts WHERE entry_id = ?1", [&entry_id])?;
                tx.execute("DELETE FROM memory_entries WHERE entry_id = ?1", [&entry_id])?;
                deleted_memory_entries += 1;
                tombstones_to_insert.insert((doc_opt, Some(content_sha256)));
            }
        }

        let rubrics: Vec<AuthorRubricRecord> = {
            let mut stmt = tx.prepare(
                "SELECT rubric_id, author_id, purpose, channel, version,
                        onboarding_path, rules_json, active, created_at_ms
                 FROM author_rubrics
                 WHERE author_id = ?1
                 ORDER BY version ASC",
            )?;
            stmt.query_map([&author_id], row_to_rubric_record)?.collect::<rusqlite::Result<Vec<_>>>()?
        };

        if delete_all {
            for rubric in &rubrics {
                deleted_rubric_versions += 1;
                deleted_rubric_rules += rubric.rules.len();
                for rule in &rubric.rules {
                    let rule_hash = compute_content_sha256(&rule.rule_id, &rule.statement);
                    tombstones_to_insert.insert((rule.source_doc_id.clone(), Some(rule_hash)));
                }
            }
            tx.execute("DELETE FROM author_rubrics WHERE author_id = ?1", [&author_id])?;
            deleted_prompt_favorites =
                tx.execute("DELETE FROM prompt_favorites WHERE scope = 'personal' AND author_id = ?1", [&author_id])?;
            tx.execute("DELETE FROM user_preferences WHERE author_id = ?1", [&author_id])?;
        } else {
            for rubric in rubrics {
                let was_active = rubric.active;
                let mut kept = Vec::with_capacity(rubric.rules.len());
                let mut removed_here = 0usize;
                for rule in rubric.rules {
                    if rule.source_doc_id.as_ref().is_some_and(|d| target_docs.contains(d)) {
                        let rule_hash = compute_content_sha256(&rule.rule_id, &rule.statement);
                        tombstones_to_insert.insert((rule.source_doc_id, Some(rule_hash)));
                        removed_here += 1;
                    } else {
                        kept.push(rule);
                    }
                }
                if removed_here > 0 {
                    deleted_rubric_rules += removed_here;
                    if kept.is_empty() {
                        tx.execute(
                            "DELETE FROM author_rubrics WHERE rubric_id = ?1 AND author_id = ?2 AND version = ?3",
                            params![&rubric.rubric_id, &author_id, i64::from(rubric.version)],
                        )?;
                        if was_active {
                            tx.execute(
                                "UPDATE author_rubrics
                                 SET active = 1
                                 WHERE rubric_id = ?1
                                   AND author_id = ?2
                                   AND version = (
                                       SELECT MAX(version) FROM author_rubrics WHERE rubric_id = ?1 AND author_id = ?2
                                   )",
                                params![&rubric.rubric_id, &author_id],
                            )?;
                        }
                        deleted_rubric_versions += 1;
                    } else {
                        let updated_json = serde_json::to_string(&kept)?;
                        tx.execute(
                            "UPDATE author_rubrics SET rules_json = ?1
                             WHERE rubric_id = ?2 AND author_id = ?3 AND version = ?4",
                            params![updated_json, &rubric.rubric_id, &author_id, i64::from(rubric.version)],
                        )?;
                    }
                }
            }
        }

        let mut tombstones_recorded = 0usize;
        for (doc_opt, hash_opt) in tombstones_to_insert {
            let exists: Option<String> = tx
                .query_row(
                    "SELECT tombstone_id FROM consent_tombstones
                     WHERE author_id = ?1
                       AND IFNULL(source_doc_id, '') = IFNULL(?2, '')
                       AND IFNULL(content_sha256, '') = IFNULL(?3, '')
                     LIMIT 1",
                    params![&author_id, doc_opt.as_deref(), hash_opt.as_deref()],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                tx.execute(
                    "INSERT INTO consent_tombstones (
                        tombstone_id, author_id, source_doc_id, content_sha256, revoked_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![Uuid::now_v7().to_string(), &author_id, doc_opt.as_deref(), hash_opt.as_deref(), now_ms,],
                )?;
                tombstones_recorded += 1;
            }
        }

        tx.commit()?;
        Ok(RevocationSummary {
            author_id,
            deleted_memory_entries,
            deleted_rubric_rules,
            deleted_rubric_versions,
            deleted_prompt_favorites,
            tombstones_recorded,
        })
    }
}

fn sync_fts_entry(tx: &Transaction<'_>, entry_id: &str, title: &str, body: &str) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM memory_fts WHERE entry_id = ?1", [entry_id])?;
    tx.execute("INSERT INTO memory_fts (entry_id, title, body) VALUES (?1, ?2, ?3)", params![entry_id, title, body])?;
    Ok(())
}

fn ensure_not_tombstoned(
    tx: &Transaction<'_>,
    author_id: Option<&str>,
    source_doc_id: Option<&str>,
    content_sha256: &str,
) -> Result<()> {
    let blocked: Option<String> = match author_id {
        Some(aid) => tx
            .query_row(
                "SELECT tombstone_id FROM consent_tombstones
                 WHERE author_id = ?1
                   AND ((?2 IS NOT NULL AND source_doc_id = ?2) OR content_sha256 = ?3)
                 LIMIT 1",
                params![aid, source_doc_id, content_sha256],
                |r| r.get(0),
            )
            .optional()?,
        None => tx
            .query_row(
                "SELECT tombstone_id FROM consent_tombstones
                 WHERE (?1 IS NOT NULL AND source_doc_id = ?1) OR content_sha256 = ?2
                 LIMIT 1",
                params![source_doc_id, content_sha256],
                |r| r.get(0),
            )
            .optional()?,
    };
    if let Some(tombstone_id) = blocked {
        return Err(MemoryError::RevokedByTombstone(format!(
            "reinsertion refused by consent tombstone `{tombstone_id}`"
        )));
    }
    Ok(())
}

fn ensure_no_embedded_secret(text: &str) -> Result<()> {
    let lower = text.to_ascii_lowercase();
    for (needle_lower, display_pattern) in SECRET_PATTERNS_LOWER {
        if lower.contains(needle_lower) {
            return Err(MemoryError::SecretInPromptForbidden(format!(
                "embedded secret pattern `{display_pattern}` is forbidden in prompt favorites"
            )));
        }
    }
    Ok(())
}

fn require_author_id(raw: &str, op: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MemoryError::AuthorScopeViolation(format!("`{op}` requires a non-empty author_id")));
    }
    Ok(trimmed.to_string())
}

fn normalize_optional_author(raw: Option<&str>) -> Result<Option<String>> {
    match raw {
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(MemoryError::AuthorScopeViolation("author_id cannot be blank".into()));
            }
            Ok(Some(trimmed.to_string()))
        }
        None => Ok(None),
    }
}

fn clean_optional(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn build_layers_csv(layers: &[MemoryLayer]) -> String {
    let mut out = String::from(",");
    for layer in layers {
        out.push_str(layer_as_str(*layer));
        out.push(',');
    }
    out
}

fn row_to_memory_entry(r: &Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let raw_layer: String = r.get(1)?;
    let layer = parse_layer(&raw_layer).ok_or_else(|| invalid_col(1, format!("unknown MemoryLayer `{raw_layer}`")))?;
    let token_est_raw: i64 = r.get(8)?;
    Ok(MemoryEntry {
        entry_id: r.get(0)?,
        layer,
        author_id: r.get(2)?,
        source_doc_id: r.get(3)?,
        origin: r.get(4)?,
        title: r.get(5)?,
        body: r.get(6)?,
        content_sha256: r.get(7)?,
        token_estimate: token_est_raw.max(0) as usize,
        expires_at_ms: r.get(9)?,
        created_at_ms: r.get(10)?,
        updated_at_ms: r.get(11)?,
    })
}

fn row_to_rubric_record(r: &Row<'_>) -> rusqlite::Result<AuthorRubricRecord> {
    let path_raw: String = r.get(5)?;
    let onboarding_path = RubricOnboardingPath::parse(&path_raw)
        .ok_or_else(|| invalid_col(5, format!("unknown RubricOnboardingPath `{path_raw}`")))?;
    let rules_json: String = r.get(6)?;
    let rules: Vec<RubricRule> = serde_json::from_str(&rules_json)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(6, Type::Text, Box::new(e)))?;
    let version_i64: i64 = r.get(4)?;
    Ok(AuthorRubricRecord {
        rubric_id: r.get(0)?,
        author_id: r.get(1)?,
        purpose: r.get(2)?,
        channel: r.get(3)?,
        version: version_i64.max(1) as u32,
        onboarding_path,
        rules,
        active: r.get::<_, i64>(7)? != 0,
        created_at_ms: r.get(8)?,
    })
}

fn row_to_prompt_favorite(r: &Row<'_>) -> rusqlite::Result<PromptFavoriteRecord> {
    let scope_raw: String = r.get(2)?;
    let scope =
        PromptScope::parse(&scope_raw).ok_or_else(|| invalid_col(2, format!("unknown PromptScope `{scope_raw}`")))?;
    let mode_raw: String = r.get(3)?;
    let task_mode = SessionTaskMode::parse(&mode_raw)
        .ok_or_else(|| invalid_col(3, format!("unknown SessionTaskMode `{mode_raw}`")))?;
    Ok(PromptFavoriteRecord {
        id: r.get(0)?,
        author_id: r.get(1)?,
        scope,
        task_mode,
        label: r.get(4)?,
        body: r.get(5)?,
        default_url: r.get(6)?,
        pinned: r.get::<_, i64>(7)? != 0,
        sort_order: r.get(8)?,
    })
}

fn row_to_user_preferences(r: &Row<'_>) -> rusqlite::Result<UserPreferencesRecord> {
    let mode_raw: String = r.get(2)?;
    let default_mode = SessionTaskMode::parse(&mode_raw)
        .ok_or_else(|| invalid_col(2, format!("unknown SessionTaskMode `{mode_raw}`")))?;
    let priority_json: String = r.get(8)?;
    let cross_platform_priority: Vec<String> = serde_json::from_str(&priority_json)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(8, Type::Text, Box::new(e)))?;
    Ok(UserPreferencesRecord {
        author_id: r.get(0)?,
        theme: r.get(1)?,
        default_mode,
        default_model: r.get(3)?,
        cellular_preview_fallback: r.get::<_, i64>(4)? != 0,
        notifications_enabled: r.get::<_, i64>(5)? != 0,
        complex_plan_confirm: r.get::<_, i64>(6)? != 0,
        cross_platform_fallback: r.get::<_, i64>(7)? != 0,
        cross_platform_priority,
    })
}

fn invalid_col(col: usize, msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        col,
        Type::Text,
        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, msg)),
    )
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rule(id: &str, level: RubricRuleLevel, statement: &str, doc_id: Option<&str>) -> RubricRule {
        RubricRule {
            rule_id: id.into(),
            level,
            statement: statement.into(),
            good_example: Some("예시 문장".into()),
            counter_example: Some("반례 문장".into()),
            source_doc_id: doc_id.map(str::to_string),
        }
    }

    #[test]
    fn author_isolation_prevents_cross_author_leakage_across_memory_rubric_and_favorites() {
        let mut store = MemoryStore::in_memory().unwrap();
        let now = 1_700_000_000_000i64;

        // `AuthorProfile` without a non-blank `author_id` must be rejected on both write and read.
        let missing_author = store.upsert_entry(NewMemoryEntry {
            entry_id: None,
            layer: MemoryLayer::AuthorProfile,
            author_id: None,
            source_doc_id: None,
            origin: None,
            title: "무소속".into(),
            body: "저자 없는 프로필".into(),
            expires_at_ms: None,
            now_ms: Some(now),
        });
        assert!(matches!(missing_author, Err(MemoryError::AuthorScopeViolation(_))));
        assert!(matches!(
            store.search_scoped(None, &[MemoryLayer::AuthorProfile], "프로필", 10, now),
            Err(MemoryError::AuthorScopeViolation(_))
        ));
        assert!(matches!(
            store.search_scoped(Some("   "), &[MemoryLayer::AuthorProfile], "프로필", 10, now),
            Err(MemoryError::AuthorScopeViolation(_))
        ));

        // Author A & Author B private `AuthorProfile` entries + 1 shared `SiteMemory` + 1 expired entry + dedup check.
        let entry_a1 = store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: Some("doc-a1".into()),
                origin: None,
                title: "도입부 이동시간 규칙".into(),
                body: "여행 후기는 항상 출발역과 이동 시간부터 담백하게 시작한다.".into(),
                expires_at_ms: None,
                now_ms: Some(now),
            })
            .unwrap();
        let entry_a1_dup = store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: Some("doc-a1".into()),
                origin: None,
                title: "도입부 이동시간 규칙".into(),
                body: "여행 후기는 항상 출발역과 이동 시간부터 담백하게 시작한다.".into(),
                expires_at_ms: None,
                now_ms: Some(now + 50),
            })
            .unwrap();
        assert_eq!(entry_a1.entry_id, entry_a1_dup.entry_id);

        store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: None,
                origin: None,
                title: "만료된 메모".into(),
                body: "여행 후기 임시 메모".into(),
                expires_at_ms: Some(now - 1),
                now_ms: Some(now - 100),
            })
            .unwrap();

        store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-b".into()),
                source_doc_id: Some("doc-b1".into()),
                origin: None,
                title: "비공개 감성 도입부".into(),
                body: "여행 후기는 계절의 공기와 풍경 묘사로 시작한다.".into(),
                expires_at_ms: None,
                now_ms: Some(now),
            })
            .unwrap();

        store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::SiteMemory,
                author_id: None,
                source_doc_id: None,
                origin: Some("https://editor.blog.naver.com".into()),
                title: "네이버 에디터 주의사항".into(),
                body: "여행 후기 편집 시 Ctrl+A 전체 선택을 절대 사용하지 않는다.".into(),
                expires_at_ms: None,
                now_ms: Some(now),
            })
            .unwrap();

        let hits_a = store
            .search_scoped(
                Some("author-a"),
                &[MemoryLayer::AuthorProfile, MemoryLayer::SiteMemory],
                "여행 후기",
                20,
                now,
            )
            .unwrap();
        assert_eq!(hits_a.len(), 2);
        assert!(hits_a.iter().all(|e| e.author_id.as_deref() == Some("author-a") || e.author_id.is_none()));
        assert!(hits_a.iter().all(|e| e.title != "만료된 메모"));

        let hits_b = store
            .search_scoped(
                Some("author-b"),
                &[MemoryLayer::AuthorProfile, MemoryLayer::SiteMemory],
                "여행 후기",
                20,
                now,
            )
            .unwrap();
        assert_eq!(hits_b.len(), 2);
        assert!(hits_b.iter().all(|e| e.author_id.as_deref() == Some("author-b") || e.author_id.is_none()));

        // `AuthorRubric` versioning (`v1 -> v2`), rollback, and cross-author isolation.
        let r_a_v1 = store
            .save_rubric_version(NewAuthorRubric {
                rubric_id: Some("rubric-a-naver".into()),
                author_id: "author-a".into(),
                purpose: "review".into(),
                channel: "naver-blog".into(),
                onboarding_path: RubricOnboardingPath::ExistingDocs,
                rules: vec![sample_rule("r1", RubricRuleLevel::Required, "느낌표 남발 금지", Some("doc-a1"))],
                created_at_ms: Some(now),
            })
            .unwrap();
        assert_eq!(r_a_v1.version, 1);

        let r_a_v2 = store
            .save_rubric_version(NewAuthorRubric {
                rubric_id: Some("rubric-a-naver".into()),
                author_id: "author-a".into(),
                purpose: "review".into(),
                channel: "naver-blog".into(),
                onboarding_path: RubricOnboardingPath::QuickAb3Picker,
                rules: vec![sample_rule("r2", RubricRuleLevel::Preferred, "가격과 대기시간 명시", None)],
                created_at_ms: Some(now + 10),
            })
            .unwrap();
        assert_eq!(r_a_v2.version, 2);
        assert_eq!(store.active_rubric("author-a", "review", "naver-blog").unwrap().unwrap().version, 2);
        assert!(store.active_rubric("author-b", "review", "naver-blog").unwrap().is_none());

        // Author B cannot inspect, overwrite, or roll back Author A's `rubric_id`.
        assert!(matches!(
            store.list_rubric_versions("author-b", "rubric-a-naver"),
            Err(MemoryError::AuthorScopeViolation(_))
        ));
        assert!(matches!(
            store.rollback_rubric_version("author-b", "rubric-a-naver", 1),
            Err(MemoryError::AuthorScopeViolation(_))
        ));

        let rolled = store.rollback_rubric_version("author-a", "rubric-a-naver", 1).unwrap();
        assert_eq!(rolled.version, 1);
        assert!(rolled.active);
        assert_eq!(store.active_rubric("author-a", "review", "naver-blog").unwrap().unwrap().version, 1);

        // `PromptFavorite` & `UserPreferences` isolation across Author A, Author B, and OwnerShared.
        store
            .save_prompt_favorite(
                Some("author-a"),
                false,
                &PromptFavoriteRecord {
                    id: "fav-a1".into(),
                    author_id: Some("author-a".into()),
                    scope: PromptScope::Personal,
                    task_mode: SessionTaskMode::BlogPost,
                    label: "맛집 초안".into(),
                    body: "첨부 영수증 기준으로 사실만 정리해줘.".into(),
                    default_url: None,
                    pinned: true,
                    sort_order: 1,
                },
            )
            .unwrap();
        store
            .save_prompt_favorite(
                Some("author-b"),
                false,
                &PromptFavoriteRecord {
                    id: "fav-b1".into(),
                    author_id: Some("author-b".into()),
                    scope: PromptScope::Personal,
                    task_mode: SessionTaskMode::BrowserTask,
                    label: "가격 조회".into(),
                    body: "예약 가능 날짜만 표로 확인해줘.".into(),
                    default_url: Some("https://blog.naver.com".into()),
                    pinned: false,
                    sort_order: 2,
                },
            )
            .unwrap();
        store
            .save_prompt_favorite(
                None,
                true,
                &PromptFavoriteRecord {
                    id: "fav-shared-1".into(),
                    author_id: None,
                    scope: PromptScope::OwnerShared,
                    task_mode: SessionTaskMode::BlogPost,
                    label: "공용 팩트체크".into(),
                    body: "원출처에 없는 수치는 미확인으로 분리해줘.".into(),
                    default_url: None,
                    pinned: true,
                    sort_order: 0,
                },
            )
            .unwrap();

        let favs_a = store.list_prompt_favorites("author-a", None).unwrap();
        assert_eq!(favs_a.len(), 2);
        assert!(favs_a.iter().any(|f| f.id == "fav-a1"));
        assert!(favs_a.iter().any(|f| f.id == "fav-shared-1"));
        assert!(favs_a.iter().all(|f| f.id != "fav-b1"));

        assert!(matches!(
            store.delete_prompt_favorite(Some("author-b"), false, "fav-a1"),
            Err(MemoryError::AuthorScopeViolation(_))
        ));

        store
            .save_user_preferences(&UserPreferencesRecord {
                author_id: "author-a".into(),
                theme: "dark".into(),
                default_mode: SessionTaskMode::BlogPost,
                default_model: Some("claude-sonnet-4-5".into()),
                cellular_preview_fallback: true,
                notifications_enabled: false,
                complex_plan_confirm: true,
                cross_platform_fallback: false,
                cross_platform_priority: Vec::new(),
            })
            .unwrap();
        assert_eq!(store.get_user_preferences("author-a").unwrap().unwrap().theme, "dark");
        assert_eq!(store.user_preferences_or_default("author-b").unwrap().theme, "system");
    }

    #[test]
    fn consent_revocation_deletes_derived_data_and_tombstone_blocks_reinsertion() {
        let dir = std::env::temp_dir().join(format!("pao-memory-revoke-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("memory.db");
        let mut store = MemoryStore::open(&db_path).unwrap();
        let now = 1_700_000_100_000i64;

        let revoked_entry = store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: Some("doc-revoke-1".into()),
                origin: None,
                title: "철회대상 고유단어 오메가트랙".into(),
                body: "오메가트랙 인터뷰에서 추출한 문체 메모".into(),
                expires_at_ms: None,
                now_ms: Some(now),
            })
            .unwrap();
        let kept_entry = store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: Some("doc-keep-2".into()),
                origin: None,
                title: "유지대상 알파트랙".into(),
                body: "알파트랙 원고에서 추출한 문단 길이 선호".into(),
                expires_at_ms: None,
                now_ms: Some(now),
            })
            .unwrap();

        // Author B data must remain completely untouched when Author A revokes consent.
        store
            .upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-b".into()),
                source_doc_id: Some("doc-b-safe".into()),
                origin: None,
                title: "오메가트랙 타저자 메모".into(),
                body: "타 저자의 독립된 메모".into(),
                expires_at_ms: None,
                now_ms: Some(now),
            })
            .unwrap();

        store
            .save_rubric_version(NewAuthorRubric {
                rubric_id: Some("rubric-a".into()),
                author_id: "author-a".into(),
                purpose: "essay".into(),
                channel: "tistory-blog".into(),
                onboarding_path: RubricOnboardingPath::ExistingDocs,
                rules: vec![
                    sample_rule(
                        "r-revoke",
                        RubricRuleLevel::Required,
                        "오메가트랙 종결어미 규칙",
                        Some("doc-revoke-1"),
                    ),
                    sample_rule("r-keep", RubricRuleLevel::Preferred, "알파트랙 소제목 규칙", Some("doc-keep-2")),
                ],
                created_at_ms: Some(now),
            })
            .unwrap();

        store
            .save_prompt_favorite(
                Some("author-a"),
                false,
                &PromptFavoriteRecord {
                    id: "fav-personal-a".into(),
                    author_id: Some("author-a".into()),
                    scope: PromptScope::Personal,
                    task_mode: SessionTaskMode::BlogPost,
                    label: "개인 템플릿".into(),
                    body: "초안 다듬기 요청".into(),
                    default_url: None,
                    pinned: true,
                    sort_order: 1,
                },
            )
            .unwrap();
        store
            .save_prompt_favorite(
                None,
                true,
                &PromptFavoriteRecord {
                    id: "fav-owner-shared".into(),
                    author_id: None,
                    scope: PromptScope::OwnerShared,
                    task_mode: SessionTaskMode::GeneralChat,
                    label: "공용 요약".into(),
                    body: "핵심 3줄 요약".into(),
                    default_url: None,
                    pinned: false,
                    sort_order: 2,
                },
            )
            .unwrap();

        // 1) Partial revocation by `source_doc_ids = ["doc-revoke-1"]`.
        let partial = store.revoke_author_consent("author-a", &["doc-revoke-1".into()], false, now + 10).unwrap();
        assert_eq!(partial.deleted_memory_entries, 1);
        assert_eq!(partial.deleted_rubric_rules, 1);
        assert_eq!(partial.deleted_rubric_versions, 0);
        assert_eq!(partial.deleted_prompt_favorites, 0);
        assert!(partial.tombstones_recorded >= 1);

        // Deleted from both `memory_entries` and `memory_fts`!
        let fts_after_partial =
            store.search_scoped(Some("author-a"), &[MemoryLayer::AuthorProfile], "오메가트랙", 10, now + 20).unwrap();
        assert!(fts_after_partial.is_empty());
        let kept_hits =
            store.search_scoped(Some("author-a"), &[MemoryLayer::AuthorProfile], "알파트랙", 10, now + 20).unwrap();
        assert_eq!(kept_hits.len(), 1);

        // Derived rule from `doc-revoke-1` was purged while `doc-keep-2` rule survived.
        let active = store.active_rubric("author-a", "essay", "tistory-blog").unwrap().unwrap();
        assert_eq!(active.rules.len(), 1);
        assert_eq!(active.rules[0].rule_id, "r-keep");

        // Re-inserting with the revoked `source_doc_id` OR the revoked `content_sha256` (reflection batch) fails!
        assert!(matches!(
            store.upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: Some("doc-revoke-1".into()),
                origin: None,
                title: "새 제목".into(),
                body: "다른 내용이지만 철회된 원문 ID 참조".into(),
                expires_at_ms: None,
                now_ms: Some(now + 30),
            }),
            Err(MemoryError::RevokedByTombstone(_))
        ));
        assert!(matches!(
            store.upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: None,
                origin: None,
                title: revoked_entry.title.clone(),
                body: revoked_entry.body.clone(),
                expires_at_ms: None,
                now_ms: Some(now + 30),
            }),
            Err(MemoryError::RevokedByTombstone(_))
        ));

        // 2) Full revocation (`delete_all == true`) purges remaining profile entries, rubrics, and personal favorites.
        let full = store.revoke_author_consent("author-a", &[], true, now + 50).unwrap();
        assert_eq!(full.deleted_memory_entries, 1);
        assert_eq!(full.deleted_rubric_versions, 1);
        assert_eq!(full.deleted_prompt_favorites, 1);

        assert!(store.active_rubric("author-a", "essay", "tistory-blog").unwrap().is_none());
        let favs_after_full = store.list_prompt_favorites("author-a", None).unwrap();
        assert_eq!(favs_after_full.len(), 1);
        assert_eq!(favs_after_full[0].id, "fav-owner-shared");

        // Tombstone also blocks re-inserting `kept_entry` content after `delete_all`.
        assert!(matches!(
            store.upsert_entry(NewMemoryEntry {
                entry_id: None,
                layer: MemoryLayer::AuthorProfile,
                author_id: Some("author-a".into()),
                source_doc_id: None,
                origin: None,
                title: kept_entry.title,
                body: kept_entry.body,
                expires_at_ms: None,
                now_ms: Some(now + 60),
            }),
            Err(MemoryError::RevokedByTombstone(_))
        ));

        // Author B's `AuthorProfile` remains intact even after reopening disk DB.
        drop(store);
        let reopened = MemoryStore::open(&db_path).unwrap();
        let b_hits = reopened
            .search_scoped(Some("author-b"), &[MemoryLayer::AuthorProfile], "오메가트랙", 10, now + 60)
            .unwrap();
        assert_eq!(b_hits.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bounded_retrieval_enforces_2000_token_cap_on_large_corpus() {
        let mut store = MemoryStore::in_memory().unwrap();
        let now = 1_700_000_200_000i64;

        // Populate a synthetic 1,200-entry corpus across `AuthorProfile`, `SiteMemory`, and `ProjectMemory`.
        for i in 0..1_200usize {
            let (layer, author_id) = match i % 4 {
                0 => (MemoryLayer::AuthorProfile, Some("author-a".into())),
                1 => (MemoryLayer::SiteMemory, None),
                2 => (MemoryLayer::ProjectMemory, None),
                _ => (MemoryLayer::AuthorProfile, Some("author-b".into())),
            };
            store
                .upsert_entry(NewMemoryEntry {
                    entry_id: None,
                    layer,
                    author_id,
                    source_doc_id: Some(format!("synthetic-doc-{i}")),
                    origin: Some("https://editor.blog.naver.com".into()),
                    title: format!("네이버 에디터 규칙 노트 #{i}"),
                    body: format!(
                        "항목 {i}: 네이버 블로그 스마트에디터 작성 시 Ctrl+A 금지 및 문단 캡션 검증 수칙을 준수합니다. \
                         근거 인용 번호 [{i}]와 원출처 대조 절차를 반드시 포함해 정확성을 확보합니다."
                    ),
                    expires_at_ms: None,
                    now_ms: Some(now + i as i64),
                })
                .unwrap();
        }

        // Include adversarial FTS5 syntax characters (`"`, `*`, `:`, `(`, `)`, `AND`, `NOT`, `+`, `-`, `?`).
        let tricky_query = "네이버 에디터 Ctrl+A 금지: (캡션) \"미닫힘 * AND NOT? ---";
        let ctx = store.retrieve_context("author-a", tricky_query, DEFAULT_MEMORY_TOKEN_CAP, now + 5_000).unwrap();

        assert!(!ctx.entries.is_empty());
        assert!(ctx.total_tokens <= DEFAULT_MEMORY_TOKEN_CAP);
        assert_eq!(ctx.token_cap, DEFAULT_MEMORY_TOKEN_CAP);
        assert!(ctx.truncated_count > 0);

        let recomputed_sum: usize = ctx.entries.iter().map(|e| estimate_entry_tokens(&e.title, &e.body)).sum();
        assert_eq!(recomputed_sum, ctx.total_tokens);
        assert!(recomputed_sum <= 2_000);
        assert!(ctx.entries.iter().all(|e| e.author_id.as_deref() != Some("author-b")));

        // Empty / punctuation-only query safely falls back to recency ordering while enforcing the 2,000-token cap.
        let recency_ctx =
            store.retrieve_context("author-a", "   ??? ***   ", DEFAULT_MEMORY_TOKEN_CAP, now + 5_000).unwrap();
        assert!(!recency_ctx.entries.is_empty());
        assert!(recency_ctx.total_tokens <= DEFAULT_MEMORY_TOKEN_CAP);
        assert!(recency_ctx.truncated_count > 0);
        assert!(recency_ctx.entries[0].updated_at_ms >= recency_ctx.entries.last().unwrap().updated_at_ms);
    }

    #[test]
    fn prompt_favorite_rejects_embedded_secrets_and_enforces_owner_shared_guard() {
        let mut store = MemoryStore::in_memory().unwrap();

        let secret_payloads = [
            ("일반 라벨", "키 입력 sk-ant-api03-secretvalue"),
            ("일반 라벨", "OpenAI 키 sk-proj-987654321"),
            ("ghp_1234567890abcdef", "본문은 평범함"),
            ("일반 라벨", "헤더 Authorization: Bearer eyJhbGciOiJIUzI1NiJ9"),
            ("일반 라벨", "계정 정보 password=my_super_secret"),
            ("일반 라벨", "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBg=="),
        ];

        for (idx, (label, body)) in secret_payloads.iter().enumerate() {
            let res = store.save_prompt_favorite(
                Some("author-a"),
                false,
                &PromptFavoriteRecord {
                    id: format!("bad-secret-{idx}"),
                    author_id: Some("author-a".into()),
                    scope: PromptScope::Personal,
                    task_mode: SessionTaskMode::GeneralChat,
                    label: (*label).into(),
                    body: (*body).into(),
                    default_url: None,
                    pinned: false,
                    sort_order: idx as i32,
                },
            );
            assert!(
                matches!(res, Err(MemoryError::SecretInPromptForbidden(_))),
                "expected SecretInPromptForbidden for case #{idx}, got {res:?}"
            );
        }
        assert!(store.list_prompt_favorites("author-a", None).unwrap().is_empty());

        // Non-owner cannot create `OwnerShared` favorite.
        let non_owner_create = store.save_prompt_favorite(
            Some("author-a"),
            false,
            &PromptFavoriteRecord {
                id: "shared-1".into(),
                author_id: None,
                scope: PromptScope::OwnerShared,
                task_mode: SessionTaskMode::BrowserTask,
                label: "공용 웹 점검".into(),
                body: "현재 페이지 공지사항을 요약해줘.".into(),
                default_url: Some("https://blog.naver.com".into()),
                pinned: true,
                sort_order: 0,
            },
        );
        assert!(matches!(non_owner_create, Err(MemoryError::OwnerPrivilegeRequired(_))));

        // Owner (`is_owner == true`) creates `OwnerShared`; all authors read it, non-owners cannot edit/delete it.
        store
            .save_prompt_favorite(
                None,
                true,
                &PromptFavoriteRecord {
                    id: "shared-1".into(),
                    author_id: Some("ignored-for-owner-shared".into()),
                    scope: PromptScope::OwnerShared,
                    task_mode: SessionTaskMode::BrowserTask,
                    label: "공용 웹 점검".into(),
                    body: "현재 페이지 공지사항을 요약해줘.".into(),
                    default_url: Some("https://blog.naver.com".into()),
                    pinned: true,
                    sort_order: 0,
                },
            )
            .unwrap();

        let visible_to_a = store.list_prompt_favorites("author-a", Some(SessionTaskMode::BrowserTask)).unwrap();
        assert_eq!(visible_to_a.len(), 1);
        assert_eq!(visible_to_a[0].id, "shared-1");
        assert_eq!(visible_to_a[0].author_id, None);

        assert!(matches!(
            store.delete_prompt_favorite(Some("author-a"), false, "shared-1"),
            Err(MemoryError::OwnerPrivilegeRequired(_))
        ));

        store.delete_prompt_favorite(None, true, "shared-1").unwrap();
        assert!(store.list_prompt_favorites("author-a", None).unwrap().is_empty());
    }

    #[test]
    fn session_task_mode_defaults_to_orchestration_and_preserves_legacy_wire_strings() {
        assert_eq!(SessionTaskMode::default(), SessionTaskMode::Orchestration);
        assert_eq!(SessionTaskMode::Orchestration.as_str(), "orchestration");
        assert_eq!(SessionTaskMode::parse("orchestration"), Some(SessionTaskMode::Orchestration));
        assert_eq!(SessionTaskMode::parse("general_chat"), Some(SessionTaskMode::GeneralChat));
        assert_eq!(SessionTaskMode::parse("browser_task"), Some(SessionTaskMode::BrowserTask));
        assert_eq!(SessionTaskMode::parse("blog_post"), Some(SessionTaskMode::BlogPost));
        assert_eq!(SessionTaskMode::parse("unknown"), None);

        let prefs = UserPreferencesRecord::default_for("author-default");
        assert_eq!(prefs.default_mode, SessionTaskMode::Orchestration);

        let store = MemoryStore::in_memory().unwrap();
        assert_eq!(
            store.user_preferences_or_default("author-default").unwrap().default_mode,
            SessionTaskMode::Orchestration
        );
    }

    #[test]
    fn user_preferences_routing_fields_are_serde_and_sqlite_v1_compatible() {
        // Legacy JSON missing the 3 routing columns deserializes with safe ORCH-09 / ORCH-10 defaults.
        let legacy_json = r#"{
            "author_id": "owner",
            "theme": "dark",
            "default_mode": "orchestration",
            "default_model": "auto",
            "cellular_preview_fallback": true,
            "notifications_enabled": true
        }"#;
        let parsed: UserPreferencesRecord = serde_json::from_str(legacy_json).unwrap();
        assert!(parsed.complex_plan_confirm);
        assert!(!parsed.cross_platform_fallback);
        assert!(parsed.cross_platform_priority.is_empty());

        // Legacy v1 SQLite database file upgrades cleanly without data loss.
        let dir = std::env::temp_dir().join(format!("pao-memory-migrate-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("memory.db");
        {
            let raw = Connection::open(&db_path).unwrap();
            raw.execute_batch(
                "CREATE TABLE user_preferences (
                    author_id TEXT PRIMARY KEY,
                    theme TEXT NOT NULL,
                    default_mode TEXT NOT NULL,
                    default_model TEXT,
                    cellular_preview_fallback INTEGER NOT NULL,
                    notifications_enabled INTEGER NOT NULL
                 );
                 INSERT INTO user_preferences VALUES ('owner', 'light', 'blog_post', 'sonnet', 0, 1);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }

        let mut store = MemoryStore::open(&db_path).unwrap();
        let migrated = store.get_user_preferences("owner").unwrap().expect("legacy row preserved");
        assert_eq!(migrated.theme, "light");
        assert_eq!(migrated.default_mode, SessionTaskMode::BlogPost);
        assert_eq!(migrated.default_model.as_deref(), Some("sonnet"));
        assert!(!migrated.cellular_preview_fallback);
        assert!(migrated.notifications_enabled);
        assert!(migrated.complex_plan_confirm);
        assert!(!migrated.cross_platform_fallback);
        assert!(migrated.cross_platform_priority.is_empty());

        let updated = UserPreferencesRecord {
            complex_plan_confirm: false,
            cross_platform_fallback: true,
            cross_platform_priority: vec!["claude-cli".into(), " codex-cli ".into(), "claude-cli".into(), "".into()],
            ..migrated
        };
        let saved = store.save_user_preferences(&updated).unwrap();
        assert!(!saved.complex_plan_confirm);
        assert!(saved.cross_platform_fallback);
        assert_eq!(saved.cross_platform_priority, vec!["claude-cli".to_string(), "codex-cli".to_string()]);
        drop(store);

        let reopened = MemoryStore::open(&db_path).unwrap();
        let reloaded = reopened.get_user_preferences("owner").unwrap().unwrap();
        assert_eq!(reloaded, saved);
        let _ = std::fs::remove_dir_all(dir);
    }
}
