//! Append-only SQLite event log + command idempotency table.
//! State is rebuilt by replaying events (see apps/host engine).

use pao_protocol::{CommandId, Event, EventBody, Outcome, SessionId, TaskId, Uuid};
use rusqlite::{Connection, OptionalExtension, params, types::Type};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub use rusqlite::Error;
pub type Result<T> = rusqlite::Result<T>;

const SCHEMA_VERSION: i64 = 1;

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
             );",
        )?;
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
                    EventBody::SessionCreated { agent: AgentKind::Mock, model: None, workspace: "/tmp".into() },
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
}
