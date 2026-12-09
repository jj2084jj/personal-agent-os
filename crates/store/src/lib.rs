//! Append-only SQLite event log, atomic command-event commits, durable `PublishIntent`
//! outbox, and shared `RootBudgetLedger` (`POL-PUB-03`, `POL-PUB-04`, `POL-BUDGET-01`, `POL-BUDGET-02`).

use pao_protocol::{CommandId, Event, EventBody, Outcome, SessionId, TaskId, Uuid};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Type};
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

mod guides;
mod office;
mod office_eval;

pub use guides::{GuideRecord, GuideStore, resolve_guides_db_path, validate_guide_key};
pub use office::{BlogDraftInput, BlogDraftRecord, OFFICE_FEED_MAX_ITEMS, OfficeScheduleInput, WorkflowTaskUpsert};
pub use office_eval::{EmployeeProposalInput, EmployeeRunInput, ImpossibleEntryInput, compute_employee_eval_summary};
pub use rusqlite::Error;
pub type Result<T> = rusqlite::Result<T>;

const SCHEMA_VERSION: i64 = 3;
const DAY_MS: i64 = 86_400_000;
const USD_EPSILON: f64 = 1e-9;

/// Event specification queued for an atomic command + domain-events transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub session_id: SessionId,
    pub task_id: Option<TaskId>,
    pub body: EventBody,
}

/// Result of committing a command together with its emitted domain events in one transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandCommit {
    pub outcome: Outcome,
    /// Events inserted during this transaction (`empty` on idempotent replay).
    pub appended_events: Vec<Event>,
    /// `true` when `cmd_id` was already recorded and no duplicate events were written.
    pub deduplicated: bool,
}

/// Durable lifecycle state for external channel publishing (`POL-PUB-03`, `POL-PUB-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublishIntentState {
    DraftSaved,
    Reconciling,
    ReadyForApproval,
    Dispatching,
    Confirmed,
    Uncertain,
    Cancelled,
}

impl PublishIntentState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DraftSaved => "draft_saved",
            Self::Reconciling => "reconciling",
            Self::ReadyForApproval => "ready_for_approval",
            Self::Dispatching => "dispatching",
            Self::Confirmed => "confirmed",
            Self::Uncertain => "uncertain",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "draft_saved" => Some(Self::DraftSaved),
            "reconciling" => Some(Self::Reconciling),
            "ready_for_approval" => Some(Self::ReadyForApproval),
            "dispatching" => Some(Self::Dispatching),
            "confirmed" => Some(Self::Confirmed),
            "uncertain" => Some(Self::Uncertain),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Confirmed | Self::Cancelled)
    }

    /// True while this intent holds the exclusive `(channel, account_alias)` write lock (`POL-PUB-03`).
    pub fn holds_target_lock(&self) -> bool {
        matches!(
            self,
            Self::DraftSaved | Self::Reconciling | Self::ReadyForApproval | Self::Dispatching | Self::Uncertain
        )
    }

    /// Permitted state transitions for standard pipeline progression.
    /// Note: `Uncertain -> Confirmed | DraftSaved` MUST go through `Store::resolve_uncertain_publish`.
    pub fn can_transition_to(&self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::DraftSaved, Self::Reconciling | Self::ReadyForApproval | Self::Cancelled)
                | (Self::Reconciling, Self::ReadyForApproval | Self::DraftSaved | Self::Cancelled)
                | (Self::ReadyForApproval, Self::Dispatching | Self::Reconciling | Self::DraftSaved | Self::Cancelled)
                | (Self::Dispatching, Self::Confirmed | Self::Uncertain)
                | (Self::Uncertain, Self::Cancelled)
        )
    }
}

/// Durable outbox record persisted prior to external draft reconciliation / publish (`POL-PUB-03`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishIntentRecord {
    pub publish_intent_id: String,
    pub session_id: Uuid,
    pub author_id: String,
    pub channel: String,
    pub account_alias: String,
    pub revision_id: String,
    pub content_sha256: String,
    pub visibility: String,
    pub category: Option<String>,
    pub recipe_version: String,
    pub action_hash: Option<String>,
    pub expires_at_ms: i64,
    pub state: PublishIntentState,
    pub remote_post_id: Option<String>,
    pub updated_at_ms: i64,
}

/// Domain + persistence errors for `PublishIntent` operations.
#[derive(Debug)]
pub enum PublishIntentError {
    Db(Error),
    InvalidRecord(String),
    DuplicateIntentId(String),
    TargetLocked {
        channel: String,
        account_alias: String,
        blocking_intent_id: String,
        blocking_state: PublishIntentState,
    },
    NotFound(String),
    InvalidTransition {
        publish_intent_id: String,
        from: PublishIntentState,
        to: PublishIntentState,
        reason: String,
    },
}

impl fmt::Display for PublishIntentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => write!(f, "sqlite error: {e}"),
            Self::InvalidRecord(msg) => write!(f, "invalid publish intent record: {msg}"),
            Self::DuplicateIntentId(id) => write!(f, "duplicate publish_intent_id `{id}`"),
            Self::TargetLocked { channel, account_alias, blocking_intent_id, blocking_state } => write!(
                f,
                "target ({channel}, {account_alias}) is locked by active intent `{blocking_intent_id}` in state `{}`",
                blocking_state.as_str()
            ),
            Self::NotFound(id) => write!(f, "publish intent `{id}` not found"),
            Self::InvalidTransition { publish_intent_id, from, to, reason } => write!(
                f,
                "invalid transition for `{publish_intent_id}` ({} -> {}): {reason}",
                from.as_str(),
                to.as_str()
            ),
        }
    }
}

impl std::error::Error for PublishIntentError {}

impl From<Error> for PublishIntentError {
    fn from(value: Error) -> Self {
        Self::Db(value)
    }
}

/// Lifecycle state of an entry in `budget_ledger` (`POL-BUDGET-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BudgetLedgerStatus {
    Reserved,
    Settled,
    Released,
}

impl BudgetLedgerStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::Settled => "settled",
            Self::Released => "released",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "reserved" => Some(Self::Reserved),
            "settled" => Some(Self::Settled),
            "released" => Some(Self::Released),
            _ => None,
        }
    }
}

/// Persisted row in the `budget_ledger` table shared across a `root_task_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetLedgerEntry {
    pub entry_id: String,
    pub root_task_id: String,
    pub request_id: String,
    pub author_id: Option<String>,
    pub provider: String,
    pub model: String,
    pub reserved_usd: f64,
    pub actual_usd: Option<f64>,
    pub is_unknown_cli: bool,
    pub status: BudgetLedgerStatus,
    pub created_at_ms: i64,
}

/// Atomic pre-call budget reservation input (`POL-BUDGET-01`, `POL-BUDGET-02`, `POL-BUDGET-05`).
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetReservation {
    pub root_task_id: String,
    pub request_id: String,
    pub author_id: Option<String>,
    pub provider: String,
    pub model: String,
    pub reserved_usd: f64,
    pub limit_usd: f64,
    pub author_daily_limit_usd: Option<f64>,
    pub is_unknown_cli: bool,
    pub require_measured_for_hard_cap: bool,
}

/// Aggregated budget summary for a `root_task_id`, separating measured USD from opaque CLI usage.
#[derive(Debug, Clone, PartialEq)]
pub struct RootBudgetSummary {
    pub root_task_id: String,
    /// Sum of `actual_usd` across `Settled` entries with measured cost (`!is_unknown_cli`).
    pub measured_settled_usd: f64,
    /// Sum of `reserved_usd` across currently active `Reserved` entries.
    pub reserved_usd: f64,
    /// Total active measured USD (`measured_settled_usd` + measured `Reserved` entries).
    pub measured_total_usd: f64,
    /// Sum of `reserved_usd` returned via `release_budget`.
    pub released_usd: f64,
    /// True if any active (`Reserved` or `Settled`) entry has `is_unknown_cli == true`.
    pub has_unknown_cli_cost: bool,
    /// Number of active (`Reserved` or `Settled`) entries marked `is_unknown_cli == true`.
    pub unknown_cli_count: u64,
}

/// Domain + persistence errors for `RootBudgetLedger` operations.
#[derive(Debug)]
pub enum BudgetLedgerError {
    Db(Error),
    InvalidRequest(String),
    DuplicateRequestId(String),
    NotFound(String),
    UnknownCliForbiddenForHardCap { request_id: String, provider: String },
    LimitExceeded { root_task_id: String, active_usd: f64, requested_usd: f64, limit_usd: f64 },
    AuthorDailyLimitExceeded { author_id: String, active_usd: f64, requested_usd: f64, limit_usd: f64 },
    InvalidTransition { request_id: String, current: BudgetLedgerStatus, attempted: BudgetLedgerStatus },
}

impl fmt::Display for BudgetLedgerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => write!(f, "sqlite error: {e}"),
            Self::InvalidRequest(msg) => write!(f, "invalid budget request: {msg}"),
            Self::DuplicateRequestId(id) => write!(f, "duplicate budget request_id `{id}`"),
            Self::NotFound(id) => write!(f, "budget request_id `{id}` not found"),
            Self::UnknownCliForbiddenForHardCap { request_id, provider } => write!(
                f,
                "request `{request_id}` via `{provider}` has unknown CLI cost and cannot run under hard-cap policy"
            ),
            Self::LimitExceeded { root_task_id, active_usd, requested_usd, limit_usd } => write!(
                f,
                "root_task_id `{root_task_id}` budget exceeded: active ${active_usd:.4} + requested ${requested_usd:.4} > limit ${limit_usd:.4}"
            ),
            Self::AuthorDailyLimitExceeded { author_id, active_usd, requested_usd, limit_usd } => write!(
                f,
                "author `{author_id}` daily budget exceeded: active ${active_usd:.4} + requested ${requested_usd:.4} > limit ${limit_usd:.4}"
            ),
            Self::InvalidTransition { request_id, current, attempted } => write!(
                f,
                "invalid budget status transition for `{request_id}`: {} -> {}",
                current.as_str(),
                attempted.as_str()
            ),
        }
    }
}

impl std::error::Error for BudgetLedgerError {}

impl From<Error> for BudgetLedgerError {
    fn from(value: Error) -> Self {
        Self::Db(value)
    }
}

/// Scoped handle exposing `RootBudgetLedger` operations over a `Store`.
pub struct RootBudgetLedger<'a> {
    store: &'a mut Store,
}

impl RootBudgetLedger<'_> {
    pub fn reserve_budget(
        &mut self,
        req: &BudgetReservation,
    ) -> std::result::Result<BudgetLedgerEntry, BudgetLedgerError> {
        self.store.reserve_budget(req)
    }

    pub fn settle_budget(
        &mut self,
        request_id: &str,
        actual_usd: Option<f64>,
        is_unknown_cli: bool,
    ) -> std::result::Result<BudgetLedgerEntry, BudgetLedgerError> {
        self.store.settle_budget(request_id, actual_usd, is_unknown_cli)
    }

    pub fn release_budget(&mut self, request_id: &str) -> std::result::Result<BudgetLedgerEntry, BudgetLedgerError> {
        self.store.release_budget(request_id)
    }

    pub fn summary_for_root(&self, root_task_id: &str) -> Result<RootBudgetSummary> {
        self.store.summary_for_root(root_task_id)
    }
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            return Err(Error::InvalidParameterName(format!(
                "db schema {v} is newer than this host ({SCHEMA_VERSION})"
            )));
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL UNIQUE,
                at INTEGER NOT NULL,
                session_id TEXT NOT NULL,
                task_id TEXT,
                body TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS commands (
                cmd_id TEXT PRIMARY KEY,
                outcome TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS publish_intents (
                publish_intent_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                author_id TEXT NOT NULL,
                channel TEXT NOT NULL,
                account_alias TEXT NOT NULL,
                revision_id TEXT NOT NULL,
                content_sha256 TEXT NOT NULL,
                visibility TEXT NOT NULL,
                category TEXT,
                recipe_version TEXT NOT NULL,
                action_hash TEXT,
                expires_at_ms INTEGER NOT NULL,
                state TEXT NOT NULL,
                remote_post_id TEXT,
                updated_at_ms INTEGER NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_publish_intents_active_target
                ON publish_intents (channel, account_alias)
                WHERE state IN ('draft_saved', 'reconciling', 'ready_for_approval', 'dispatching', 'uncertain');
             CREATE TABLE IF NOT EXISTS budget_ledger (
                entry_id TEXT PRIMARY KEY,
                root_task_id TEXT NOT NULL,
                request_id TEXT NOT NULL UNIQUE,
                author_id TEXT,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                reserved_usd REAL NOT NULL,
                actual_usd REAL,
                is_unknown_cli INTEGER NOT NULL,
                status TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_budget_ledger_root_task
                ON budget_ledger (root_task_id, status);
             CREATE INDEX IF NOT EXISTS idx_budget_ledger_author_created
                ON budget_ledger (author_id, created_at_ms);
             CREATE TABLE IF NOT EXISTS office_rooms (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                avatar_key TEXT NOT NULL,
                skill_ids_json TEXT NOT NULL,
                is_default INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS office_tasks (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                title TEXT NOT NULL,
                status TEXT NOT NULL,
                workflow_id TEXT,
                session_id TEXT,
                artifact_ids_json TEXT NOT NULL,
                summary TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_office_tasks_room_status
                ON office_tasks (room_id, status);
             CREATE UNIQUE INDEX IF NOT EXISTS idx_office_tasks_workflow
                ON office_tasks (workflow_id)
                WHERE workflow_id IS NOT NULL;
             CREATE TABLE IF NOT EXISTS office_subtasks (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                title TEXT NOT NULL,
                assignee TEXT NOT NULL,
                done INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_office_subtasks_task_order
                ON office_subtasks (task_id, sort_order, created_at);
             CREATE TABLE IF NOT EXISTS office_feed (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                room_name TEXT NOT NULL,
                actor TEXT NOT NULL,
                message TEXT NOT NULL,
                level TEXT NOT NULL,
                at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_office_feed_at
                ON office_feed (at DESC, id DESC);
             CREATE TABLE IF NOT EXISTS office_schedules (
                id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                name TEXT NOT NULL,
                prompt TEXT NOT NULL,
                representative_skill TEXT,
                cron_expr TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                last_run_at TEXT,
                next_run_at TEXT,
                last_status TEXT,
                last_task_id TEXT,
                avatar_key TEXT NOT NULL DEFAULT '',
                subtasks_json TEXT NOT NULL DEFAULT '[]',
                favorite INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_office_schedules_due
                ON office_schedules (enabled, next_run_at);
             CREATE TABLE IF NOT EXISTS blog_drafts (
                id TEXT PRIMARY KEY,
                author_id TEXT NOT NULL,
                channel TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_blog_drafts_author_updated
                ON blog_drafts (author_id, updated_at DESC);
             CREATE INDEX IF NOT EXISTS idx_events_session_seq
                ON events (session_id, seq);",
        )?;
        office::ensure_office_schedules_columns(&conn)?;
        office_eval::ensure_office_eval_tables(&conn)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self { conn })
    }

    pub fn append(&self, session_id: SessionId, task_id: Option<TaskId>, body: EventBody) -> Result<Event> {
        let id = Uuid::now_v7();
        let at = now_ms();
        let json = serde_json::to_string(&body).expect("EventBody always serializes");
        self.conn.execute(
            "INSERT INTO events (id, at, session_id, task_id, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id.to_string(), at, session_id.to_string(), task_id.map(|t| t.to_string()), json],
        )?;
        Ok(Event { seq: self.conn.last_insert_rowid() as u64, id, at, session_id, task_id, body })
    }

    /// Atomically records command idempotency and appends all emitted events in a single SQLite
    /// transaction. Re-submitting an existing `cmd_id` returns the stored `Outcome` without
    /// duplicating domain events.
    pub fn save_command_with_events(
        &mut self,
        cmd_id: CommandId,
        outcome: &Outcome,
        events: &[NewEvent],
    ) -> Result<CommandCommit> {
        let tx = self.conn.transaction()?;
        let existing: Option<String> = tx
            .query_row("SELECT outcome FROM commands WHERE cmd_id = ?1", [cmd_id.to_string()], |r| r.get(0))
            .optional()?;
        if let Some(raw) = existing {
            let prev: Outcome =
                serde_json::from_str(&raw).map_err(|e| Error::FromSqlConversionFailure(0, Type::Text, Box::new(e)))?;
            tx.commit()?;
            return Ok(CommandCommit { outcome: prev, appended_events: Vec::new(), deduplicated: true });
        }

        tx.execute(
            "INSERT INTO commands (cmd_id, outcome) VALUES (?1, ?2)",
            params![cmd_id.to_string(), serde_json::to_string(outcome).expect("Outcome always serializes")],
        )?;

        let mut appended_events = Vec::with_capacity(events.len());
        for ev in events {
            let id = Uuid::now_v7();
            let at = now_ms();
            let json = serde_json::to_string(&ev.body).expect("EventBody always serializes");
            tx.execute(
                "INSERT INTO events (id, at, session_id, task_id, body) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id.to_string(), at, ev.session_id.to_string(), ev.task_id.map(|t| t.to_string()), json],
            )?;
            appended_events.push(Event {
                seq: tx.last_insert_rowid() as u64,
                id,
                at,
                session_id: ev.session_id,
                task_id: ev.task_id,
                body: ev.body.clone(),
            });
        }

        tx.commit()?;
        Ok(CommandCommit { outcome: outcome.clone(), appended_events, deduplicated: false })
    }

    /// Convenience wrapper around `save_command_with_events` when all events belong to one `(session_id, task_id)` turn.
    pub fn append_turn_atomic(
        &mut self,
        cmd_id: CommandId,
        session_id: SessionId,
        task_id: Option<TaskId>,
        outcome: &Outcome,
        bodies: Vec<EventBody>,
    ) -> Result<CommandCommit> {
        let events: Vec<NewEvent> = bodies.into_iter().map(|body| NewEvent { session_id, task_id, body }).collect();
        self.save_command_with_events(cmd_id, outcome, &events)
    }

    // ponytail: loads everything after `seq` into memory. Fine for a personal host;
    // add paging + snapshots when the log reaches ~1e6 events.
    pub fn events_after(&self, seq: u64) -> Result<Vec<Event>> {
        let mut stmt = self
            .conn
            .prepare("SELECT seq, id, at, session_id, task_id, body FROM events WHERE seq > ?1 ORDER BY seq")?;
        stmt.query_map([seq as i64], |r| {
            Ok(Event {
                seq: r.get::<_, i64>(0)? as u64,
                id: parse_uuid(r.get(1)?, 1)?,
                at: r.get(2)?,
                session_id: parse_uuid(r.get(3)?, 3)?,
                task_id: r.get::<_, Option<String>>(4)?.map(|s| parse_uuid(s, 4)).transpose()?,
                body: serde_json::from_str(&r.get::<_, String>(5)?)
                    .map_err(|e| Error::FromSqlConversionFailure(5, Type::Text, Box::new(e)))?,
            })
        })?
        .collect()
    }

    /// Loads events for a single `session_id` strictly after `seq` using `idx_events_session_seq`,
    /// avoiding O(all events) full-table scans on handoff, compaction, and employee evaluation.
    pub fn session_events_after(&self, session_id: SessionId, seq: u64) -> Result<Vec<Event>> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, id, at, session_id, task_id, body
             FROM events
             WHERE session_id = ?1 AND seq > ?2
             ORDER BY seq",
        )?;
        stmt.query_map(params![session_id.to_string(), seq as i64], |r| {
            Ok(Event {
                seq: r.get::<_, i64>(0)? as u64,
                id: parse_uuid(r.get(1)?, 1)?,
                at: r.get(2)?,
                session_id: parse_uuid(r.get(3)?, 3)?,
                task_id: r.get::<_, Option<String>>(4)?.map(|s| parse_uuid(s, 4)).transpose()?,
                body: serde_json::from_str(&r.get::<_, String>(5)?)
                    .map_err(|e| Error::FromSqlConversionFailure(5, Type::Text, Box::new(e)))?,
            })
        })?
        .collect()
    }

    pub fn latest_seq(&self) -> Result<u64> {
        self.conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get::<_, i64>(0)).map(|s| s as u64)
    }

    pub fn command_outcome(&self, cmd_id: CommandId) -> Result<Option<Outcome>> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT outcome FROM commands WHERE cmd_id = ?1", [cmd_id.to_string()], |r| r.get(0))
            .optional()?;
        raw.map(|s| serde_json::from_str(&s).map_err(|e| Error::FromSqlConversionFailure(0, Type::Text, Box::new(e))))
            .transpose()
    }

    pub fn save_command(&self, cmd_id: CommandId, outcome: &Outcome) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO commands (cmd_id, outcome) VALUES (?1, ?2)",
            params![cmd_id.to_string(), serde_json::to_string(outcome).expect("Outcome always serializes")],
        )?;
        Ok(())
    }

    // ========================================================================
    // Durable `PublishIntent` Outbox (`POL-PUB-03`, `POL-PUB-04`)
    // ========================================================================

    /// Pre-persists a `PublishIntentRecord` while acquiring the exclusive `(channel, account_alias)`
    /// target lock (`POL-PUB-03`). Rejects immediately if another unresolved intent holds the target.
    pub fn create_publish_intent(
        &mut self,
        intent: &PublishIntentRecord,
    ) -> std::result::Result<PublishIntentRecord, PublishIntentError> {
        validate_publish_intent_fields(intent)?;
        if !matches!(
            intent.state,
            PublishIntentState::DraftSaved | PublishIntentState::Reconciling | PublishIntentState::ReadyForApproval
        ) {
            return Err(PublishIntentError::InvalidRecord(format!(
                "new publish intent must start in pre-dispatch state, got `{}`",
                intent.state.as_str()
            )));
        }
        if intent.state == PublishIntentState::ReadyForApproval
            && intent.action_hash.as_deref().is_none_or(|h| h.trim().is_empty())
        {
            return Err(PublishIntentError::InvalidRecord(
                "ReadyForApproval intent requires a non-empty action_hash".into(),
            ));
        }

        let tx = self.conn.transaction()?;
        let dup: Option<String> = tx
            .query_row(
                "SELECT publish_intent_id FROM publish_intents WHERE publish_intent_id = ?1",
                [&intent.publish_intent_id],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            return Err(PublishIntentError::DuplicateIntentId(intent.publish_intent_id.clone()));
        }

        let blocking: Option<(String, String)> = tx
            .query_row(
                "SELECT publish_intent_id, state
                 FROM publish_intents
                 WHERE channel = ?1
                   AND account_alias = ?2
                   AND state IN ('draft_saved', 'reconciling', 'ready_for_approval', 'dispatching', 'uncertain')
                 LIMIT 1",
                params![&intent.channel, &intent.account_alias],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((blocking_id, raw_state)) = blocking {
            let blocking_state = PublishIntentState::parse(&raw_state).unwrap_or(PublishIntentState::Uncertain);
            return Err(PublishIntentError::TargetLocked {
                channel: intent.channel.clone(),
                account_alias: intent.account_alias.clone(),
                blocking_intent_id: blocking_id,
                blocking_state,
            });
        }

        let updated_at_ms = if intent.updated_at_ms > 0 { intent.updated_at_ms } else { now_ms() };
        let stored = PublishIntentRecord { updated_at_ms, ..intent.clone() };
        tx.execute(
            "INSERT INTO publish_intents (
                publish_intent_id, session_id, author_id, channel, account_alias,
                revision_id, content_sha256, visibility, category, recipe_version,
                action_hash, expires_at_ms, state, remote_post_id, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                &stored.publish_intent_id,
                stored.session_id.to_string(),
                &stored.author_id,
                &stored.channel,
                &stored.account_alias,
                &stored.revision_id,
                &stored.content_sha256,
                &stored.visibility,
                &stored.category,
                &stored.recipe_version,
                &stored.action_hash,
                stored.expires_at_ms,
                stored.state.as_str(),
                &stored.remote_post_id,
                stored.updated_at_ms,
            ],
        )?;
        tx.commit()?;
        Ok(stored)
    }

    pub fn get_publish_intent(&self, publish_intent_id: &str) -> Result<Option<PublishIntentRecord>> {
        self.conn
            .query_row(
                "SELECT publish_intent_id, session_id, author_id, channel, account_alias,
                        revision_id, content_sha256, visibility, category, recipe_version,
                        action_hash, expires_at_ms, state, remote_post_id, updated_at_ms
                 FROM publish_intents
                 WHERE publish_intent_id = ?1",
                [publish_intent_id],
                row_to_publish_intent,
            )
            .optional()
    }

    pub fn active_publish_intent_for_target(
        &self,
        channel: &str,
        account_alias: &str,
    ) -> Result<Option<PublishIntentRecord>> {
        self.conn
            .query_row(
                "SELECT publish_intent_id, session_id, author_id, channel, account_alias,
                        revision_id, content_sha256, visibility, category, recipe_version,
                        action_hash, expires_at_ms, state, remote_post_id, updated_at_ms
                 FROM publish_intents
                 WHERE channel = ?1
                   AND account_alias = ?2
                   AND state IN ('draft_saved', 'reconciling', 'ready_for_approval', 'dispatching', 'uncertain')
                 LIMIT 1",
                params![channel, account_alias],
                row_to_publish_intent,
            )
            .optional()
    }

    /// Advances a persisted `PublishIntentRecord` along the guarded state machine.
    pub fn transition_publish_intent(
        &mut self,
        publish_intent_id: &str,
        next_state: PublishIntentState,
        action_hash: Option<&str>,
        remote_post_id: Option<&str>,
    ) -> std::result::Result<PublishIntentRecord, PublishIntentError> {
        let tx = self.conn.transaction()?;
        let mut current = tx
            .query_row(
                "SELECT publish_intent_id, session_id, author_id, channel, account_alias,
                        revision_id, content_sha256, visibility, category, recipe_version,
                        action_hash, expires_at_ms, state, remote_post_id, updated_at_ms
                 FROM publish_intents
                 WHERE publish_intent_id = ?1",
                [publish_intent_id],
                row_to_publish_intent,
            )
            .optional()?
            .ok_or_else(|| PublishIntentError::NotFound(publish_intent_id.into()))?;

        if !current.state.can_transition_to(next_state) {
            return Err(PublishIntentError::InvalidTransition {
                publish_intent_id: publish_intent_id.into(),
                from: current.state,
                to: next_state,
                reason: "transition violates PublishIntent state machine".into(),
            });
        }

        let merged_hash = action_hash.map(str::to_string).or_else(|| current.action_hash.clone());
        if matches!(next_state, PublishIntentState::ReadyForApproval | PublishIntentState::Dispatching)
            && merged_hash.as_deref().is_none_or(|h| h.trim().is_empty())
        {
            return Err(PublishIntentError::InvalidTransition {
                publish_intent_id: publish_intent_id.into(),
                from: current.state,
                to: next_state,
                reason: "ReadyForApproval / Dispatching requires a bound one-time action_hash".into(),
            });
        }

        let merged_post_id = remote_post_id.map(str::to_string).or_else(|| current.remote_post_id.clone());
        if next_state == PublishIntentState::Confirmed
            && merged_post_id.as_deref().is_none_or(|id| id.trim().is_empty())
        {
            return Err(PublishIntentError::InvalidTransition {
                publish_intent_id: publish_intent_id.into(),
                from: current.state,
                to: next_state,
                reason: "Confirmed requires a verified non-empty remote_post_id".into(),
            });
        }

        current.action_hash = merged_hash;
        current.remote_post_id = merged_post_id;
        current.state = next_state;
        current.updated_at_ms = now_ms();

        tx.execute(
            "UPDATE publish_intents
             SET action_hash = ?1, remote_post_id = ?2, state = ?3, updated_at_ms = ?4
             WHERE publish_intent_id = ?5",
            params![
                &current.action_hash,
                &current.remote_post_id,
                current.state.as_str(),
                current.updated_at_ms,
                &current.publish_intent_id,
            ],
        )?;
        tx.commit()?;
        Ok(current)
    }

    /// Crash recovery on Host boot (`POL-PUB-04`): atomically transitions every `Dispatching`
    /// intent to `Uncertain` (never `Confirmed`, never auto-retried) and returns the recovered rows.
    pub fn recover_dispatching_to_uncertain(&mut self) -> Result<Vec<PublishIntentRecord>> {
        let tx = self.conn.transaction()?;
        let mut recovered: Vec<PublishIntentRecord> = {
            let mut stmt = tx.prepare(
                "SELECT publish_intent_id, session_id, author_id, channel, account_alias,
                        revision_id, content_sha256, visibility, category, recipe_version,
                        action_hash, expires_at_ms, state, remote_post_id, updated_at_ms
                 FROM publish_intents
                 WHERE state = 'dispatching'
                 ORDER BY updated_at_ms, publish_intent_id",
            )?;
            stmt.query_map([], row_to_publish_intent)?.collect::<Result<Vec<_>>>()?
        };

        if !recovered.is_empty() {
            let at = now_ms();
            tx.execute(
                "UPDATE publish_intents SET state = 'uncertain', updated_at_ms = ?1 WHERE state = 'dispatching'",
                [at],
            )?;
            for item in &mut recovered {
                item.state = PublishIntentState::Uncertain;
                item.updated_at_ms = at;
            }
        }

        tx.commit()?;
        Ok(recovered)
    }

    /// Manual Owner/Author resolution of an `Uncertain` publish (`POL-PUB-04`):
    /// - `Some(remote_post_id)` -> marks `Confirmed` (releasing the target lock).
    /// - `None` -> returns to `DraftSaved` and clears `action_hash` so fresh reconciliation + approval is required.
    pub fn resolve_uncertain_publish(
        &mut self,
        publish_intent_id: &str,
        confirmed_remote_post_id: Option<String>,
    ) -> std::result::Result<PublishIntentRecord, PublishIntentError> {
        if let Some(id) = &confirmed_remote_post_id
            && id.trim().is_empty()
        {
            return Err(PublishIntentError::InvalidRecord(
                "confirmed_remote_post_id cannot be blank when confirming an uncertain publish".into(),
            ));
        }

        let tx = self.conn.transaction()?;
        let mut current = tx
            .query_row(
                "SELECT publish_intent_id, session_id, author_id, channel, account_alias,
                        revision_id, content_sha256, visibility, category, recipe_version,
                        action_hash, expires_at_ms, state, remote_post_id, updated_at_ms
                 FROM publish_intents
                 WHERE publish_intent_id = ?1",
                [publish_intent_id],
                row_to_publish_intent,
            )
            .optional()?
            .ok_or_else(|| PublishIntentError::NotFound(publish_intent_id.into()))?;

        if current.state != PublishIntentState::Uncertain {
            let attempted = if confirmed_remote_post_id.is_some() {
                PublishIntentState::Confirmed
            } else {
                PublishIntentState::DraftSaved
            };
            return Err(PublishIntentError::InvalidTransition {
                publish_intent_id: publish_intent_id.into(),
                from: current.state,
                to: attempted,
                reason: "only an Uncertain publish intent can be resolved via resolve_uncertain_publish".into(),
            });
        }

        current.updated_at_ms = now_ms();
        match confirmed_remote_post_id {
            Some(post_id) => {
                current.state = PublishIntentState::Confirmed;
                current.remote_post_id = Some(post_id);
            }
            None => {
                current.state = PublishIntentState::DraftSaved;
                current.remote_post_id = None;
                current.action_hash = None;
            }
        }

        tx.execute(
            "UPDATE publish_intents
             SET action_hash = ?1, remote_post_id = ?2, state = ?3, updated_at_ms = ?4
             WHERE publish_intent_id = ?5",
            params![
                &current.action_hash,
                &current.remote_post_id,
                current.state.as_str(),
                current.updated_at_ms,
                &current.publish_intent_id,
            ],
        )?;
        tx.commit()?;
        Ok(current)
    }

    // ========================================================================
    // Durable `RootBudgetLedger` (`POL-BUDGET-01`, `POL-BUDGET-02`)
    // ========================================================================

    pub fn budget_ledger(&mut self) -> RootBudgetLedger<'_> {
        RootBudgetLedger { store: self }
    }

    /// Atomically checks active spend (`Reserved` -> `reserved_usd`, `Settled` -> `actual_usd`,
    /// falling back to `reserved_usd` when `actual_usd` is unmeasured) against `limit_usd`
    /// (and optional `author_daily_limit_usd`), rejecting opaque CLI calls when
    /// `require_measured_for_hard_cap == true` (`POL-BUDGET-02`).
    pub fn reserve_budget(
        &mut self,
        req: &BudgetReservation,
    ) -> std::result::Result<BudgetLedgerEntry, BudgetLedgerError> {
        if req.root_task_id.trim().is_empty()
            || req.request_id.trim().is_empty()
            || req.provider.trim().is_empty()
            || req.model.trim().is_empty()
        {
            return Err(BudgetLedgerError::InvalidRequest(
                "root_task_id, request_id, provider, and model must be non-empty".into(),
            ));
        }
        if !req.reserved_usd.is_finite() || req.reserved_usd < 0.0 {
            return Err(BudgetLedgerError::InvalidRequest("reserved_usd must be finite and non-negative".into()));
        }
        if !req.limit_usd.is_finite() || req.limit_usd <= 0.0 {
            return Err(BudgetLedgerError::InvalidRequest("limit_usd must be finite and positive".into()));
        }
        if let Some(daily_limit) = req.author_daily_limit_usd {
            if !daily_limit.is_finite() || daily_limit <= 0.0 {
                return Err(BudgetLedgerError::InvalidRequest(
                    "author_daily_limit_usd must be finite and positive".into(),
                ));
            }
            if req.author_id.as_deref().is_none_or(|a| a.trim().is_empty()) {
                return Err(BudgetLedgerError::InvalidRequest(
                    "author_id is required when author_daily_limit_usd is set".into(),
                ));
            }
        }
        if req.require_measured_for_hard_cap && req.is_unknown_cli {
            return Err(BudgetLedgerError::UnknownCliForbiddenForHardCap {
                request_id: req.request_id.clone(),
                provider: req.provider.clone(),
            });
        }

        let tx = self.conn.transaction()?;
        let dup: Option<String> = tx
            .query_row("SELECT entry_id FROM budget_ledger WHERE request_id = ?1", [&req.request_id], |r| r.get(0))
            .optional()?;
        if dup.is_some() {
            return Err(BudgetLedgerError::DuplicateRequestId(req.request_id.clone()));
        }

        if req.require_measured_for_hard_cap {
            let root_has_unknown: i64 = tx.query_row(
                "SELECT COUNT(*) FROM budget_ledger
                 WHERE root_task_id = ?1 AND status IN ('reserved', 'settled') AND is_unknown_cli != 0",
                [&req.root_task_id],
                |r| r.get(0),
            )?;
            if root_has_unknown > 0 {
                return Err(BudgetLedgerError::UnknownCliForbiddenForHardCap {
                    request_id: req.request_id.clone(),
                    provider: req.provider.clone(),
                });
            }
        }

        let root_active_usd: f64 = tx.query_row(
            "SELECT COALESCE(SUM(
                CASE status
                    WHEN 'reserved' THEN reserved_usd
                    WHEN 'settled' THEN COALESCE(actual_usd, reserved_usd)
                    ELSE 0.0
                END
             ), 0.0)
             FROM budget_ledger
             WHERE root_task_id = ?1 AND status IN ('reserved', 'settled')",
            [&req.root_task_id],
            |r| r.get(0),
        )?;
        if root_active_usd + req.reserved_usd - req.limit_usd > USD_EPSILON {
            return Err(BudgetLedgerError::LimitExceeded {
                root_task_id: req.root_task_id.clone(),
                active_usd: root_active_usd,
                requested_usd: req.reserved_usd,
                limit_usd: req.limit_usd,
            });
        }

        let created_at_ms = now_ms();
        if let Some(daily_limit) = req.author_daily_limit_usd
            && let Some(author_id) = req.author_id.as_deref()
        {
            let window_start_ms = created_at_ms.saturating_sub(DAY_MS);
            let author_active_usd: f64 = tx.query_row(
                "SELECT COALESCE(SUM(
                    CASE status
                        WHEN 'reserved' THEN reserved_usd
                        WHEN 'settled' THEN COALESCE(actual_usd, reserved_usd)
                        ELSE 0.0
                    END
                 ), 0.0)
                 FROM budget_ledger
                 WHERE author_id = ?1
                   AND created_at_ms >= ?2
                   AND status IN ('reserved', 'settled')",
                params![author_id, window_start_ms],
                |r| r.get(0),
            )?;
            if author_active_usd + req.reserved_usd - daily_limit > USD_EPSILON {
                return Err(BudgetLedgerError::AuthorDailyLimitExceeded {
                    author_id: author_id.to_string(),
                    active_usd: author_active_usd,
                    requested_usd: req.reserved_usd,
                    limit_usd: daily_limit,
                });
            }
        }

        let entry = BudgetLedgerEntry {
            entry_id: Uuid::now_v7().to_string(),
            root_task_id: req.root_task_id.clone(),
            request_id: req.request_id.clone(),
            author_id: req.author_id.clone(),
            provider: req.provider.clone(),
            model: req.model.clone(),
            reserved_usd: req.reserved_usd,
            actual_usd: None,
            is_unknown_cli: req.is_unknown_cli,
            status: BudgetLedgerStatus::Reserved,
            created_at_ms,
        };
        tx.execute(
            "INSERT INTO budget_ledger (
                entry_id, root_task_id, request_id, author_id, provider, model,
                reserved_usd, actual_usd, is_unknown_cli, status, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                &entry.entry_id,
                &entry.root_task_id,
                &entry.request_id,
                &entry.author_id,
                &entry.provider,
                &entry.model,
                entry.reserved_usd,
                entry.actual_usd,
                i64::from(entry.is_unknown_cli),
                entry.status.as_str(),
                entry.created_at_ms,
            ],
        )?;
        tx.commit()?;
        Ok(entry)
    }

    /// Settles an active reservation with measured `actual_usd` (or `None` when `is_unknown_cli == true`).
    pub fn settle_budget(
        &mut self,
        request_id: &str,
        actual_usd: Option<f64>,
        is_unknown_cli: bool,
    ) -> std::result::Result<BudgetLedgerEntry, BudgetLedgerError> {
        if let Some(cost) = actual_usd
            && (!cost.is_finite() || cost < 0.0)
        {
            return Err(BudgetLedgerError::InvalidRequest("actual_usd must be finite and non-negative".into()));
        }
        if actual_usd.is_none() && !is_unknown_cli {
            return Err(BudgetLedgerError::InvalidRequest(
                "measured settlement requires actual_usd = Some(..); set is_unknown_cli = true when cost is unknown"
                    .into(),
            ));
        }

        let tx = self.conn.transaction()?;
        let mut entry = tx
            .query_row(
                "SELECT entry_id, root_task_id, request_id, author_id, provider, model,
                        reserved_usd, actual_usd, is_unknown_cli, status, created_at_ms
                 FROM budget_ledger
                 WHERE request_id = ?1",
                [request_id],
                row_to_budget_entry,
            )
            .optional()?
            .ok_or_else(|| BudgetLedgerError::NotFound(request_id.into()))?;

        if entry.status != BudgetLedgerStatus::Reserved {
            return Err(BudgetLedgerError::InvalidTransition {
                request_id: request_id.into(),
                current: entry.status,
                attempted: BudgetLedgerStatus::Settled,
            });
        }

        entry.actual_usd = actual_usd;
        entry.is_unknown_cli = entry.is_unknown_cli || is_unknown_cli;
        entry.status = BudgetLedgerStatus::Settled;

        tx.execute(
            "UPDATE budget_ledger
             SET actual_usd = ?1, is_unknown_cli = ?2, status = 'settled'
             WHERE request_id = ?3",
            params![entry.actual_usd, i64::from(entry.is_unknown_cli), request_id],
        )?;
        tx.commit()?;
        Ok(entry)
    }

    /// Releases an unused reservation (e.g. cancelled or aborted before external invocation).
    pub fn release_budget(&mut self, request_id: &str) -> std::result::Result<BudgetLedgerEntry, BudgetLedgerError> {
        let tx = self.conn.transaction()?;
        let mut entry = tx
            .query_row(
                "SELECT entry_id, root_task_id, request_id, author_id, provider, model,
                        reserved_usd, actual_usd, is_unknown_cli, status, created_at_ms
                 FROM budget_ledger
                 WHERE request_id = ?1",
                [request_id],
                row_to_budget_entry,
            )
            .optional()?
            .ok_or_else(|| BudgetLedgerError::NotFound(request_id.into()))?;

        if entry.status != BudgetLedgerStatus::Reserved {
            return Err(BudgetLedgerError::InvalidTransition {
                request_id: request_id.into(),
                current: entry.status,
                attempted: BudgetLedgerStatus::Released,
            });
        }

        entry.actual_usd = None;
        entry.status = BudgetLedgerStatus::Released;

        tx.execute(
            "UPDATE budget_ledger SET actual_usd = NULL, status = 'released' WHERE request_id = ?1",
            [request_id],
        )?;
        tx.commit()?;
        Ok(entry)
    }

    pub fn get_budget_entry(&self, request_id: &str) -> Result<Option<BudgetLedgerEntry>> {
        self.conn
            .query_row(
                "SELECT entry_id, root_task_id, request_id, author_id, provider, model,
                        reserved_usd, actual_usd, is_unknown_cli, status, created_at_ms
                 FROM budget_ledger
                 WHERE request_id = ?1",
                [request_id],
                row_to_budget_entry,
            )
            .optional()
    }

    /// Returns measured USD totals separated cleanly from `has_unknown_cli_cost` (`POL-BUDGET-02`).
    pub fn summary_for_root(&self, root_task_id: &str) -> Result<RootBudgetSummary> {
        self.conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN status = 'settled' AND is_unknown_cli = 0 THEN COALESCE(actual_usd, 0.0) ELSE 0.0 END), 0.0),
                COALESCE(SUM(CASE WHEN status = 'reserved' THEN reserved_usd ELSE 0.0 END), 0.0),
                COALESCE(SUM(CASE
                    WHEN status = 'settled' AND is_unknown_cli = 0 THEN COALESCE(actual_usd, 0.0)
                    WHEN status = 'reserved' AND is_unknown_cli = 0 THEN reserved_usd
                    ELSE 0.0
                END), 0.0),
                COALESCE(SUM(CASE WHEN status = 'released' THEN reserved_usd ELSE 0.0 END), 0.0),
                COALESCE(SUM(CASE WHEN status IN ('reserved', 'settled') AND is_unknown_cli != 0 THEN 1 ELSE 0 END), 0)
             FROM budget_ledger
             WHERE root_task_id = ?1",
            [root_task_id],
            |r| {
                let unknown_cli_count = r.get::<_, i64>(4)? as u64;
                Ok(RootBudgetSummary {
                    root_task_id: root_task_id.to_string(),
                    measured_settled_usd: r.get(0)?,
                    reserved_usd: r.get(1)?,
                    measured_total_usd: r.get(2)?,
                    released_usd: r.get(3)?,
                    has_unknown_cli_cost: unknown_cli_count > 0,
                    unknown_cli_count,
                })
            },
        )
    }
}

fn validate_publish_intent_fields(intent: &PublishIntentRecord) -> std::result::Result<(), PublishIntentError> {
    for (name, val) in [
        ("publish_intent_id", intent.publish_intent_id.as_str()),
        ("author_id", intent.author_id.as_str()),
        ("channel", intent.channel.as_str()),
        ("account_alias", intent.account_alias.as_str()),
        ("revision_id", intent.revision_id.as_str()),
        ("content_sha256", intent.content_sha256.as_str()),
        ("visibility", intent.visibility.as_str()),
        ("recipe_version", intent.recipe_version.as_str()),
    ] {
        if val.trim().is_empty() {
            return Err(PublishIntentError::InvalidRecord(format!("`{name}` must not be empty")));
        }
    }
    if intent.expires_at_ms <= 0 {
        return Err(PublishIntentError::InvalidRecord("`expires_at_ms` must be positive".into()));
    }
    Ok(())
}

fn row_to_publish_intent(r: &Row<'_>) -> Result<PublishIntentRecord> {
    let raw_state: String = r.get(12)?;
    let state = PublishIntentState::parse(&raw_state).ok_or_else(|| {
        Error::FromSqlConversionFailure(
            12,
            Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown PublishIntentState `{raw_state}`"),
            )),
        )
    })?;
    Ok(PublishIntentRecord {
        publish_intent_id: r.get(0)?,
        session_id: parse_uuid(r.get(1)?, 1)?,
        author_id: r.get(2)?,
        channel: r.get(3)?,
        account_alias: r.get(4)?,
        revision_id: r.get(5)?,
        content_sha256: r.get(6)?,
        visibility: r.get(7)?,
        category: r.get(8)?,
        recipe_version: r.get(9)?,
        action_hash: r.get(10)?,
        expires_at_ms: r.get(11)?,
        state,
        remote_post_id: r.get(13)?,
        updated_at_ms: r.get(14)?,
    })
}

fn row_to_budget_entry(r: &Row<'_>) -> Result<BudgetLedgerEntry> {
    let raw_status: String = r.get(9)?;
    let status = BudgetLedgerStatus::parse(&raw_status).ok_or_else(|| {
        Error::FromSqlConversionFailure(
            9,
            Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown BudgetLedgerStatus `{raw_status}`"),
            )),
        )
    })?;
    Ok(BudgetLedgerEntry {
        entry_id: r.get(0)?,
        root_task_id: r.get(1)?,
        request_id: r.get(2)?,
        author_id: r.get(3)?,
        provider: r.get(4)?,
        model: r.get(5)?,
        reserved_usd: r.get(6)?,
        actual_usd: r.get(7)?,
        is_unknown_cli: r.get::<_, i64>(8)? != 0,
        status,
        created_at_ms: r.get(10)?,
    })
}

fn parse_uuid(s: String, col: usize) -> Result<Uuid> {
    Uuid::parse_str(&s).map_err(|e| Error::FromSqlConversionFailure(col, Type::Text, Box::new(e)))
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pao_protocol::{AgentKind, TaskState};

    #[test]
    fn append_replay_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("pao-store-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.db");
        let (s, t) = (Uuid::now_v7(), Uuid::now_v7());
        {
            let store = Store::open(&path).unwrap();
            let e1 = store
                .append(
                    s,
                    None,
                    EventBody::SessionCreated {
                        agent: AgentKind::Mock,
                        model: None,
                        workspace: "/tmp".into(),
                        parent_session_id: None,
                        hidden_from_sidebar: false,
                        office_room_id: None,
                    },
                )
                .unwrap();
            let e2 = store.append(s, Some(t), EventBody::TaskStateChanged { state: TaskState::Running }).unwrap();
            assert!(e2.seq > e1.seq);
            store.save_command(t, &Outcome::Ok { session_id: Some(s), task_id: None }).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let all = store.events_after(0).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].task_id, Some(t));
        assert_eq!(store.events_after(all[0].seq).unwrap().len(), 1);
        assert_eq!(store.latest_seq().unwrap(), all[1].seq);
        assert_eq!(store.command_outcome(t).unwrap(), Some(Outcome::Ok { session_id: Some(s), task_id: None }));
        assert_eq!(store.command_outcome(s).unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn atomic_command_with_events_is_idempotent_and_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("pao-store-atomic-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.db");
        let (cmd_id, session_id, task_id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let expected_outcome = Outcome::Ok { session_id: Some(session_id), task_id: Some(task_id) };

        {
            let mut store = Store::open(&path).unwrap();
            let first = store
                .append_turn_atomic(
                    cmd_id,
                    session_id,
                    Some(task_id),
                    &expected_outcome,
                    vec![
                        EventBody::TaskCreated { text: "write post".into() },
                        EventBody::TaskStateChanged { state: TaskState::Running },
                    ],
                )
                .unwrap();
            assert!(!first.deduplicated);
            assert_eq!(first.outcome, expected_outcome);
            assert_eq!(first.appended_events.len(), 2);

            // Re-submitting the same `cmd_id` must NOT append duplicate events and must return the original outcome.
            let replay = store
                .append_turn_atomic(
                    cmd_id,
                    session_id,
                    Some(task_id),
                    &Outcome::Ok { session_id: None, task_id: None },
                    vec![EventBody::TaskStateChanged { state: TaskState::Completed }],
                )
                .unwrap();
            assert!(replay.deduplicated);
            assert_eq!(replay.outcome, expected_outcome);
            assert!(replay.appended_events.is_empty());
            assert_eq!(store.events_after(0).unwrap().len(), 2);
        }

        let mut reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.events_after(0).unwrap().len(), 2);
        assert_eq!(reopened.command_outcome(cmd_id).unwrap(), Some(expected_outcome.clone()));
        let post_reopen_replay = reopened
            .save_command_with_events(
                cmd_id,
                &Outcome::Ok { session_id: None, task_id: None },
                &[NewEvent {
                    session_id,
                    task_id: Some(task_id),
                    body: EventBody::TaskStateChanged { state: TaskState::Cancelled },
                }],
            )
            .unwrap();
        assert!(post_reopen_replay.deduplicated);
        assert_eq!(post_reopen_replay.outcome, expected_outcome);
        assert_eq!(reopened.events_after(0).unwrap().len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn sample_intent(id: &str, channel: &str, alias: &str) -> PublishIntentRecord {
        PublishIntentRecord {
            publish_intent_id: id.into(),
            session_id: Uuid::now_v7(),
            author_id: "friend-a".into(),
            channel: channel.into(),
            account_alias: alias.into(),
            revision_id: "rev-001".into(),
            content_sha256: "abc123sha256".into(),
            visibility: "private".into(),
            category: Some("맛집".into()),
            recipe_version: "2.0.0".into(),
            action_hash: None,
            expires_at_ms: now_ms() + 7_200_000,
            state: PublishIntentState::DraftSaved,
            remote_post_id: None,
            updated_at_ms: now_ms(),
        }
    }

    #[test]
    fn publish_intent_enforces_target_lock_and_recovers_dispatching_to_uncertain() {
        let dir = std::env::temp_dir().join(format!("pao-store-pub-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.db");

        {
            let mut store = Store::open(&path).unwrap();
            let created = store.create_publish_intent(&sample_intent("pi-1", "naver-blog", "friend-naver")).unwrap();
            assert!(created.state.holds_target_lock());

            // Concurrent publish intent for the same `(channel, account_alias)` is rejected immediately (`POL-PUB-03`).
            let conflict = store.create_publish_intent(&sample_intent("pi-2", "naver-blog", "friend-naver"));
            assert!(matches!(
                conflict,
                Err(PublishIntentError::TargetLocked { blocking_intent_id, .. }) if blocking_intent_id == "pi-1"
            ));

            // Different account_alias is independent and allowed.
            store.create_publish_intent(&sample_intent("pi-other", "naver-blog", "other-naver")).unwrap();

            // Advance `pi-1` into `Dispatching` before simulated Host crash.
            store.transition_publish_intent("pi-1", PublishIntentState::Reconciling, None, None).unwrap();
            store
                .transition_publish_intent("pi-1", PublishIntentState::ReadyForApproval, Some("hash-once-1"), None)
                .unwrap();
            store.transition_publish_intent("pi-1", PublishIntentState::Dispatching, None, None).unwrap();
        }

        // Simulate Host restart: `Dispatching` MUST become `Uncertain` (never `Confirmed`).
        let mut store = Store::open(&path).unwrap();
        let recovered = store.recover_dispatching_to_uncertain().unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].publish_intent_id, "pi-1");
        assert_eq!(recovered[0].state, PublishIntentState::Uncertain);
        assert_eq!(store.get_publish_intent("pi-1").unwrap().unwrap().state, PublishIntentState::Uncertain);

        // Target lock remains held while `Uncertain` so no duplicate post can slip in.
        assert!(matches!(
            store.create_publish_intent(&sample_intent("pi-3", "naver-blog", "friend-naver")),
            Err(PublishIntentError::TargetLocked { blocking_state: PublishIntentState::Uncertain, .. })
        ));

        // Automatic transition from `Uncertain` to `Confirmed` or `Dispatching` via `transition_publish_intent` is forbidden.
        assert!(matches!(
            store.transition_publish_intent("pi-1", PublishIntentState::Confirmed, None, Some("post-99")),
            Err(PublishIntentError::InvalidTransition { .. })
        ));

        // Manual resolution case 1: confirmed NOT published remotely (`None`) -> returns to `DraftSaved` with cleared hash.
        let back_to_draft = store.resolve_uncertain_publish("pi-1", None).unwrap();
        assert_eq!(back_to_draft.state, PublishIntentState::DraftSaved);
        assert_eq!(back_to_draft.action_hash, None);

        // Re-approve, dispatch, crash again, then manual resolution case 2: confirmed published (`Some(post_id)`).
        store
            .transition_publish_intent("pi-1", PublishIntentState::ReadyForApproval, Some("hash-once-2"), None)
            .unwrap();
        store.transition_publish_intent("pi-1", PublishIntentState::Dispatching, None, None).unwrap();
        assert_eq!(store.recover_dispatching_to_uncertain().unwrap().len(), 1);

        let confirmed = store.resolve_uncertain_publish("pi-1", Some("223000111222".into())).unwrap();
        assert_eq!(confirmed.state, PublishIntentState::Confirmed);
        assert_eq!(confirmed.remote_post_id.as_deref(), Some("223000111222"));
        assert!(confirmed.state.is_terminal());
        assert!(store.active_publish_intent_for_target("naver-blog", "friend-naver").unwrap().is_none());

        // Now that `pi-1` is terminal (`Confirmed`), a subsequent intent on the same target succeeds.
        store.create_publish_intent(&sample_intent("pi-next", "naver-blog", "friend-naver")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn root_budget_ledger_enforces_caps_releases_on_cancel_and_blocks_unknown_cli_hard_cap() {
        let mut store = Store::open_in_memory().unwrap();
        let mut ledger = store.budget_ledger();

        let r1 = ledger
            .reserve_budget(&BudgetReservation {
                root_task_id: "root-1".into(),
                request_id: "req-1".into(),
                author_id: Some("friend-a".into()),
                provider: "anthropic-direct".into(),
                model: "claude-sonnet-4-5".into(),
                reserved_usd: 0.60,
                limit_usd: 1.00,
                author_daily_limit_usd: Some(1.50),
                is_unknown_cli: false,
                require_measured_for_hard_cap: true,
            })
            .unwrap();
        assert_eq!(r1.status, BudgetLedgerStatus::Reserved);

        // Exceeding `root_task_id` limit ($0.60 + $0.50 > $1.00) is immediately rejected.
        let over_root = ledger.reserve_budget(&BudgetReservation {
            root_task_id: "root-1".into(),
            request_id: "req-over".into(),
            author_id: Some("friend-a".into()),
            provider: "anthropic-direct".into(),
            model: "claude-sonnet-4-5".into(),
            reserved_usd: 0.50,
            limit_usd: 1.00,
            author_daily_limit_usd: Some(1.50),
            is_unknown_cli: false,
            require_measured_for_hard_cap: true,
        });
        assert!(matches!(over_root, Err(BudgetLedgerError::LimitExceeded { .. })));

        // Opaque `unknown (CLI)` request is forbidden when `require_measured_for_hard_cap == true` (`POL-BUDGET-02`).
        let unknown_hard_cap = ledger.reserve_budget(&BudgetReservation {
            root_task_id: "root-1".into(),
            request_id: "req-cli-blocked".into(),
            author_id: Some("friend-a".into()),
            provider: "agy-cli".into(),
            model: "sonnet".into(),
            reserved_usd: 0.10,
            limit_usd: 1.00,
            author_daily_limit_usd: Some(1.50),
            is_unknown_cli: true,
            require_measured_for_hard_cap: true,
        });
        assert!(matches!(unknown_hard_cap, Err(BudgetLedgerError::UnknownCliForbiddenForHardCap { .. })));

        // Reserve a second sub-agent call within headroom ($0.60 + $0.40 <= $1.00), then cancel & release it.
        ledger
            .reserve_budget(&BudgetReservation {
                root_task_id: "root-1".into(),
                request_id: "req-2".into(),
                author_id: Some("friend-a".into()),
                provider: "anthropic-direct".into(),
                model: "claude-haiku-4-5".into(),
                reserved_usd: 0.40,
                limit_usd: 1.00,
                author_daily_limit_usd: Some(1.50),
                is_unknown_cli: false,
                require_measured_for_hard_cap: true,
            })
            .unwrap();
        let released = ledger.release_budget("req-2").unwrap();
        assert_eq!(released.status, BudgetLedgerStatus::Released);

        // Settle `req-1` at $0.25 actual -> frees $0.35 + $0.40 released, leaving $0.75 headroom.
        let settled = ledger.settle_budget("req-1", Some(0.25), false).unwrap();
        assert_eq!(settled.status, BudgetLedgerStatus::Settled);
        assert_eq!(settled.actual_usd, Some(0.25));

        // Now a $0.70 reservation succeeds under `root-1`, whereas exceeding `author_daily_limit_usd` on another root fails.
        ledger
            .reserve_budget(&BudgetReservation {
                root_task_id: "root-1".into(),
                request_id: "req-3".into(),
                author_id: Some("friend-a".into()),
                provider: "anthropic-direct".into(),
                model: "claude-sonnet-4-5".into(),
                reserved_usd: 0.70,
                limit_usd: 1.00,
                author_daily_limit_usd: Some(1.50),
                is_unknown_cli: false,
                require_measured_for_hard_cap: true,
            })
            .unwrap();

        let over_author_daily = ledger.reserve_budget(&BudgetReservation {
            root_task_id: "root-2".into(),
            request_id: "req-author-cap".into(),
            author_id: Some("friend-a".into()),
            provider: "anthropic-direct".into(),
            model: "claude-sonnet-4-5".into(),
            reserved_usd: 0.60,
            limit_usd: 2.00,
            author_daily_limit_usd: Some(1.50),
            is_unknown_cli: false,
            require_measured_for_hard_cap: true,
        });
        assert!(matches!(over_author_daily, Err(BudgetLedgerError::AuthorDailyLimitExceeded { .. })));

        let summary1 = ledger.summary_for_root("root-1").unwrap();
        assert!((summary1.measured_settled_usd - 0.25).abs() < 1e-9);
        assert!((summary1.reserved_usd - 0.70).abs() < 1e-9);
        assert!((summary1.measured_total_usd - 0.95).abs() < 1e-9);
        assert!((summary1.released_usd - 0.40).abs() < 1e-9);
        assert!(!summary1.has_unknown_cli_cost);
        assert_eq!(summary1.unknown_cli_count, 0);

        // Non-hard-cap interactive session with `is_unknown_cli == true` tracks `has_unknown_cli_cost` separately.
        ledger
            .reserve_budget(&BudgetReservation {
                root_task_id: "root-cli".into(),
                request_id: "req-cli-ok".into(),
                author_id: None,
                provider: "claude-cli".into(),
                model: "sonnet".into(),
                reserved_usd: 0.20,
                limit_usd: 1.00,
                author_daily_limit_usd: None,
                is_unknown_cli: true,
                require_measured_for_hard_cap: false,
            })
            .unwrap();
        ledger.settle_budget("req-cli-ok", None, true).unwrap();

        let cli_summary = store.summary_for_root("root-cli").unwrap();
        assert!((cli_summary.measured_settled_usd).abs() < 1e-9);
        assert!((cli_summary.measured_total_usd).abs() < 1e-9);
        assert!(cli_summary.has_unknown_cli_cost);
        assert_eq!(cli_summary.unknown_cli_count, 1);
    }
}
