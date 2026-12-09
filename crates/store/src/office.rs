//! SQLite persistence for AI Office rooms, tasks, checklists, activity feed,
//! recurring schedules (`ORCH-14`), and author-isolated blog drafts.

use crate::{Error, Result, Store, parse_uuid};
use chrono::{DateTime, Local, SecondsFormat, Utc};
use pao_protocol::{
    EmployeeSubtaskWire, OfficeFeedItemWire, OfficeRoomStatus, OfficeRoomWire, OfficeScheduleWire, OfficeSnapshotWire,
    OfficeSubtaskWire, OfficeTaskStatus, OfficeTaskWire, SessionId, SkillInfo, Uuid, WorkflowId,
};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Type};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

/// Maximum number of recent AI Office activity feed entries retained in SQLite and snapshots.
pub const OFFICE_FEED_MAX_ITEMS: usize = 200;

const MAX_OFFICE_TITLE_CHARS: usize = 160;
const MAX_OFFICE_DESC_CHARS: usize = 4000;
const MAX_OFFICE_PROMPT_CHARS: usize = 8000;
const MAX_OFFICE_ROOM_SKILLS: usize = 32;
const MAX_EMPLOYEE_SUBTASKS: usize = 24;

const SCHEDULE_COLUMNS: &str = "id, room_id, name, prompt, representative_skill, cron_expr, enabled, \
    last_run_at, next_run_at, last_status, last_task_id, avatar_key, subtasks_json, favorite, \
    experimental, kill_date, target_success_rate_pct";

const DEFAULT_ROOMS: &[(&str, &str, &str, &str)] = &[
    ("dev-room", "개발", "AI회사에 개발 직무를 담당한다.", "dev"),
    ("marketing-room", "마케팅", "AI회사에 마케팅 직무를 담당한다.", "marketing"),
    ("ops-room", "운영팀", "AI회사에 운영 직무를 담당한다.", "ops"),
];

/// Input payload for creating or synchronizing a workflow-backed AI Office task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowTaskUpsert {
    pub workflow_id: WorkflowId,
    pub room_id: String,
    pub title: String,
    pub status: OfficeTaskStatus,
    pub session_id: Option<SessionId>,
    pub summary: String,
    pub artifact_ids: Vec<String>,
}

/// Input payload for creating or updating an AI Office employee / recurring schedule (`ORCH-14`, `UX-11`, `ORCH-18`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OfficeScheduleInput {
    pub schedule_id: Option<String>,
    pub room_id: String,
    pub name: String,
    pub prompt: String,
    pub representative_skill: Option<String>,
    pub cron_expr: String,
    pub enabled: bool,
    pub avatar_key: Option<String>,
    pub subtasks: Vec<EmployeeSubtaskWire>,
    pub favorite: Option<bool>,
}

/// Input payload for saving a blog draft strictly scoped to `author_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogDraftInput {
    pub id: Option<String>,
    pub author_id: String,
    pub channel: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub status: String,
}

/// Persisted personal blog draft record scoped by `author_id` for Owner/Guest isolation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlogDraftRecord {
    pub id: String,
    pub author_id: String,
    pub channel: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn now_utc() -> DateTime<Utc> {
    DateTime::<Utc>::from(SystemTime::now())
}

fn format_utc(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn parse_utc(raw: String, col: usize) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| Error::FromSqlConversionFailure(col, Type::Text, Box::new(e)))
}

fn parse_json_vec(raw: String, col: usize) -> Result<Vec<String>> {
    serde_json::from_str(&raw).map_err(|e| Error::FromSqlConversionFailure(col, Type::Text, Box::new(e)))
}

fn invalid_input(msg: impl Into<String>) -> Error {
    Error::ToSqlConversionFailure(Box::new(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg.into())))
}

fn task_status_as_str(status: OfficeTaskStatus) -> &'static str {
    match status {
        OfficeTaskStatus::InProgress => "in_progress",
        OfficeTaskStatus::AwaitingReview => "awaiting_review",
        OfficeTaskStatus::OnHold => "on_hold",
        OfficeTaskStatus::Done => "done",
    }
}

fn parse_task_status(raw: &str, col: usize) -> Result<OfficeTaskStatus> {
    match raw {
        "in_progress" => Ok(OfficeTaskStatus::InProgress),
        "awaiting_review" => Ok(OfficeTaskStatus::AwaitingReview),
        "on_hold" => Ok(OfficeTaskStatus::OnHold),
        "done" => Ok(OfficeTaskStatus::Done),
        _ => Err(Error::FromSqlConversionFailure(
            col,
            Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("unknown OfficeTaskStatus `{raw}`"))),
        )),
    }
}

fn dedup_trimmed(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let item = raw.trim();
        if !item.is_empty() && seen.insert(item.to_string()) {
            out.push(item.to_string());
        }
    }
    out
}

fn merge_unique_strings(existing: Vec<String>, incoming: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = existing.iter().cloned().collect();
    let mut out = existing;
    for raw in incoming {
        let item = raw.trim();
        if !item.is_empty() && seen.insert(item.to_string()) {
            out.push(item.to_string());
        }
    }
    out
}

fn validate_entity_id(id: &str, label: &str) -> Result<String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(invalid_input(format!("invalid {label} `{id}`")));
    }
    Ok(trimmed.to_string())
}

fn validate_max_chars(value: &str, max: usize, label: &str) -> Result<()> {
    if value.chars().count() > max {
        return Err(invalid_input(format!("{label} exceeds maximum length of {max} characters")));
    }
    Ok(())
}

fn room_exists(conn: &Connection, room_id: &str) -> Result<bool> {
    let found: Option<i64> =
        conn.query_row("SELECT 1 FROM office_rooms WHERE id = ?1", [room_id], |r| r.get(0)).optional()?;
    Ok(found.is_some())
}

fn derive_room_status(pending_review_count: u32, active_task_count: u32) -> OfficeRoomStatus {
    if pending_review_count > 0 {
        OfficeRoomStatus::AwaitingReview
    } else if active_task_count > 0 {
        OfficeRoomStatus::Working
    } else {
        OfficeRoomStatus::Idle
    }
}

fn row_to_subtask(r: &Row<'_>) -> Result<OfficeSubtaskWire> {
    Ok(OfficeSubtaskWire {
        id: r.get(0)?,
        task_id: r.get(1)?,
        title: r.get(2)?,
        assignee: r.get(3)?,
        done: r.get::<_, i64>(4)? != 0,
        created_at: parse_utc(r.get(5)?, 5)?,
        updated_at: parse_utc(r.get(6)?, 6)?,
    })
}

fn row_to_task_without_subtasks(r: &Row<'_>) -> Result<OfficeTaskWire> {
    let workflow_id = r.get::<_, Option<String>>(4)?.map(|s| parse_uuid(s, 4)).transpose()?;
    let session_id = r.get::<_, Option<String>>(5)?.map(|s| parse_uuid(s, 5)).transpose()?;
    Ok(OfficeTaskWire {
        id: r.get(0)?,
        room_id: r.get(1)?,
        title: r.get(2)?,
        status: parse_task_status(&r.get::<_, String>(3)?, 3)?,
        workflow_id,
        session_id,
        artifact_ids: parse_json_vec(r.get(6)?, 6)?,
        summary: r.get(7)?,
        subtasks: Vec::new(),
        created_at: parse_utc(r.get(8)?, 8)?,
        updated_at: parse_utc(r.get(9)?, 9)?,
    })
}

fn row_to_feed_item(r: &Row<'_>) -> Result<OfficeFeedItemWire> {
    Ok(OfficeFeedItemWire {
        id: r.get(0)?,
        room_id: r.get(1)?,
        room_name: r.get(2)?,
        actor: r.get(3)?,
        message: r.get(4)?,
        level: r.get(5)?,
        at: parse_utc(r.get(6)?, 6)?,
    })
}

pub(crate) fn ensure_office_schedules_columns(conn: &Connection) -> Result<()> {
    let existing: HashSet<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(office_schedules)")?;
        stmt.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<HashSet<String>>>()?
    };
    for (col, ddl) in [
        ("avatar_key", "ALTER TABLE office_schedules ADD COLUMN avatar_key TEXT NOT NULL DEFAULT ''"),
        ("subtasks_json", "ALTER TABLE office_schedules ADD COLUMN subtasks_json TEXT NOT NULL DEFAULT '[]'"),
        ("favorite", "ALTER TABLE office_schedules ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0"),
        ("experimental", "ALTER TABLE office_schedules ADD COLUMN experimental INTEGER NOT NULL DEFAULT 0"),
        ("kill_date", "ALTER TABLE office_schedules ADD COLUMN kill_date TEXT"),
        ("target_success_rate_pct", "ALTER TABLE office_schedules ADD COLUMN target_success_rate_pct INTEGER"),
    ] {
        if !existing.contains(col) {
            conn.execute_batch(ddl)?;
        }
    }
    Ok(())
}

fn parse_employee_subtasks(raw: String, col: usize) -> Result<Vec<EmployeeSubtaskWire>> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&raw).map_err(|e| Error::FromSqlConversionFailure(col, Type::Text, Box::new(e)))
}

fn sanitize_employee_subtasks(subtasks: &[EmployeeSubtaskWire]) -> Result<Vec<EmployeeSubtaskWire>> {
    if subtasks.len() > MAX_EMPLOYEE_SUBTASKS {
        return Err(invalid_input(format!("employee subtasks exceed maximum count of {MAX_EMPLOYEE_SUBTASKS}")));
    }
    let mut out = Vec::with_capacity(subtasks.len());
    for (idx, step) in subtasks.iter().enumerate() {
        let title = step.title.trim();
        let prompt = step.prompt.trim();
        if title.is_empty() && prompt.is_empty() {
            continue;
        }
        let eff_title = if title.is_empty() { prompt.chars().take(60).collect::<String>() } else { title.to_string() };
        let eff_prompt = if prompt.is_empty() { eff_title.clone() } else { prompt.to_string() };
        validate_max_chars(&eff_title, MAX_OFFICE_TITLE_CHARS, "employee subtask title")?;
        validate_max_chars(&eff_prompt, MAX_OFFICE_PROMPT_CHARS, "employee subtask prompt")?;
        let id = {
            let trimmed = step.id.trim();
            if trimmed.is_empty() { format!("step-{}", idx + 1) } else { validate_entity_id(trimmed, "subtask_id")? }
        };
        let assignee_employee_id = step
            .assignee_employee_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| validate_entity_id(s, "assignee_employee_id"))
            .transpose()?;
        let depends_on = dedup_trimmed(&step.depends_on);
        let input_contract =
            step.input_contract.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let output_contract =
            step.output_contract.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let verification_check =
            step.verification_check.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        out.push(EmployeeSubtaskWire {
            id,
            title: eff_title,
            prompt: eff_prompt,
            assignee_employee_id,
            depends_on,
            input_contract,
            output_contract,
            verification_check,
        });
    }
    Ok(out)
}

fn row_to_schedule(r: &Row<'_>) -> Result<OfficeScheduleWire> {
    let last_run_at = r.get::<_, Option<String>>(7)?.map(|s| parse_utc(s, 7)).transpose()?;
    let next_run_at = r.get::<_, Option<String>>(8)?.map(|s| parse_utc(s, 8)).transpose()?;
    let avatar_key: String = r.get(11)?;
    let subtasks = parse_employee_subtasks(r.get(12)?, 12)?;
    let total_steps = subtasks.len() as u32;
    let favorite = r.get::<_, i64>(13)? != 0;
    let experimental = r.get::<_, i64>(14)? != 0;
    let kill_date = r.get::<_, Option<String>>(15)?.map(|s| parse_utc(s, 15)).transpose()?;
    let target_success_rate_pct = r.get::<_, Option<i64>>(16)?.map(|v| v.clamp(0, 100) as u8);
    Ok(OfficeScheduleWire {
        id: r.get(0)?,
        room_id: r.get(1)?,
        name: r.get(2)?,
        prompt: r.get(3)?,
        representative_skill: r.get(4)?,
        cron_expr: r.get(5)?,
        enabled: r.get::<_, i64>(6)? != 0,
        last_run_at,
        next_run_at,
        last_status: r.get(9)?,
        last_task_id: r.get(10)?,
        avatar_key,
        subtasks,
        favorite,
        is_running: false,
        completed_steps: 0,
        total_steps,
        active_session_id: None,
        active_step_title: None,
        experimental,
        kill_date,
        target_success_rate_pct,
        eval_summary: None,
    })
}

fn row_to_blog_draft(r: &Row<'_>) -> Result<BlogDraftRecord> {
    Ok(BlogDraftRecord {
        id: r.get(0)?,
        author_id: r.get(1)?,
        channel: r.get(2)?,
        title: r.get(3)?,
        body: r.get(4)?,
        tags: parse_json_vec(r.get(5)?, 5)?,
        status: r.get(6)?,
        created_at: parse_utc(r.get(7)?, 7)?,
        updated_at: parse_utc(r.get(8)?, 8)?,
    })
}

fn load_subtasks_for_task(conn: &Connection, task_id: &str) -> Result<Vec<OfficeSubtaskWire>> {
    let mut stmt = conn.prepare(
        "SELECT id, task_id, title, assignee, done, created_at, updated_at
         FROM office_subtasks
         WHERE task_id = ?1
         ORDER BY sort_order ASC, created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([task_id], row_to_subtask)?.collect::<Result<Vec<_>>>()?;
    Ok(rows)
}

fn load_task_with_subtasks(conn: &Connection, task_id: &str) -> Result<Option<OfficeTaskWire>> {
    let mut task = match conn
        .query_row(
            "SELECT id, room_id, title, status, workflow_id, session_id, artifact_ids_json, summary, created_at, updated_at
             FROM office_tasks
             WHERE id = ?1",
            [task_id],
            row_to_task_without_subtasks,
        )
        .optional()?
    {
        Some(t) => t,
        None => return Ok(None),
    };
    task.subtasks = load_subtasks_for_task(conn, &task.id)?;
    Ok(Some(task))
}

fn load_room_counts(conn: &Connection, room_id: &str) -> Result<(u32, u32)> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN status = 'awaiting_review' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status = 'in_progress' THEN 1 ELSE 0 END), 0)
         FROM office_tasks
         WHERE room_id = ?1",
        [room_id],
        |r| Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32)),
    )
}

fn load_room_wire(conn: &Connection, room_id: &str) -> Result<Option<OfficeRoomWire>> {
    let base: Option<(String, String, String, String, Vec<String>, bool)> = conn
        .query_row(
            "SELECT id, name, description, avatar_key, skill_ids_json, is_default
             FROM office_rooms
             WHERE id = ?1",
            [room_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    parse_json_vec(r.get(4)?, 4)?,
                    r.get::<_, i64>(5)? != 0,
                ))
            },
        )
        .optional()?;
    let Some((id, name, description, avatar_key, skill_ids, is_default)) = base else {
        return Ok(None);
    };
    let (pending_review_count, active_task_count) = load_room_counts(conn, &id)?;
    Ok(Some(OfficeRoomWire {
        id,
        name,
        description,
        avatar_key,
        skill_ids,
        is_default,
        status: derive_room_status(pending_review_count, active_task_count),
        status_bubble: String::new(),
        pending_review_count,
        active_task_count,
    }))
}

impl Store {
    // ========================================================================
    // AI Office Rooms
    // ========================================================================

    /// Idempotently seeds default team rooms (`dev-room`, `marketing-room`, `ops-room`)
    /// grouped by `skill.default_room` when `office_rooms` is empty, and migrates untouched
    /// legacy default rooms (`blog-room`, `browser-room`, `review-room`) to the new team layout.
    /// Never overwrites owner customizations on subsequent startups.
    pub fn ensure_default_office_rooms(&self, installed_skills: &[SkillInfo]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let existing_count: i64 = tx.query_row("SELECT COUNT(*) FROM office_rooms", [], |r| r.get(0))?;
        if existing_count > 0 {
            let legacy_untouched: i64 = tx.query_row(
                "SELECT COUNT(*) FROM office_rooms
                 WHERE is_default = 1 AND (
                     (id = 'blog-room' AND name = '블로그실') OR
                     (id = 'browser-room' AND name = '브라우저실') OR
                     (id = 'review-room' AND name = '검수실')
                 )",
                [],
                |r| r.get(0),
            )?;
            if legacy_untouched == 3 && existing_count == 3 {
                let now = format_utc(now_utc());
                tx.execute("DELETE FROM office_rooms WHERE id IN ('blog-room', 'browser-room', 'review-room')", [])?;
                for (sort_order, &(id, name, description, avatar_key)) in DEFAULT_ROOMS.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO office_rooms (
                            id, name, description, avatar_key, skill_ids_json, is_default, sort_order, created_at, updated_at
                         ) VALUES (?1, ?2, ?3, ?4, '[]', 1, ?5, ?6, ?7)",
                        params![id, name, description, avatar_key, sort_order as i64, &now, &now],
                    )?;
                }
                for (old_id, new_id) in
                    [("browser-room", "dev-room"), ("blog-room", "marketing-room"), ("review-room", "ops-room")]
                {
                    tx.execute(
                        "UPDATE office_tasks SET room_id = ?1, updated_at = ?2 WHERE room_id = ?3",
                        params![new_id, &now, old_id],
                    )?;
                    tx.execute(
                        "UPDATE office_schedules SET room_id = ?1, updated_at = ?2 WHERE room_id = ?3",
                        params![new_id, &now, old_id],
                    )?;
                }
            }
            tx.commit()?;
            return Ok(());
        }

        let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
        let mut extra_rooms: Vec<String> = Vec::new();
        let builtin_ids: HashSet<&str> = DEFAULT_ROOMS.iter().map(|(id, _, _, _)| *id).collect();

        for skill in installed_skills {
            let Some(raw_room) = skill.default_room.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if !builtin_ids.contains(raw_room) && !grouped.contains_key(raw_room) {
                extra_rooms.push(raw_room.to_string());
            }
            let entry = grouped.entry(raw_room.to_string()).or_default();
            let skill_id = skill.id.trim();
            if !skill_id.is_empty() && !entry.iter().any(|existing| existing == skill_id) {
                entry.push(skill_id.to_string());
            }
        }

        let now = format_utc(now_utc());
        let mut sort_order: i64 = 0;

        for &(id, name, description, avatar_key) in DEFAULT_ROOMS {
            let skill_ids = grouped.remove(id).unwrap_or_default();
            let skill_ids_json = serde_json::to_string(&skill_ids).expect("Vec<String> always serializes");
            tx.execute(
                "INSERT INTO office_rooms (
                    id, name, description, avatar_key, skill_ids_json, is_default, sort_order, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8)",
                params![id, name, description, avatar_key, skill_ids_json, sort_order, &now, &now],
            )?;
            sort_order += 1;
        }

        for room_id in extra_rooms {
            let skill_ids = grouped.remove(&room_id).unwrap_or_default();
            let skill_ids_json = serde_json::to_string(&skill_ids).expect("Vec<String> always serializes");
            tx.execute(
                "INSERT INTO office_rooms (
                    id, name, description, avatar_key, skill_ids_json, is_default, sort_order, created_at, updated_at
                 ) VALUES (?1, ?2, '', 'office', ?3, 1, ?4, ?5, ?6)",
                params![&room_id, &room_id, skill_ids_json, sort_order, &now, &now],
            )?;
            sort_order += 1;
        }

        tx.commit()?;
        Ok(())
    }

    /// Creates a new custom AI Office room or updates an existing room (preserving `is_default`,
    /// `sort_order`, and `created_at` when updating).
    pub fn save_office_room(
        &self,
        room_id: Option<&str>,
        name: &str,
        description: &str,
        avatar_key: &str,
        skill_ids: &[String],
    ) -> Result<OfficeRoomWire> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid_input("office room name must not be empty"));
        }
        validate_max_chars(name, MAX_OFFICE_TITLE_CHARS, "office room name")?;
        let description = description.trim();
        validate_max_chars(description, MAX_OFFICE_DESC_CHARS, "office room description")?;
        let avatar_key = {
            let trimmed = avatar_key.trim();
            if trimmed.is_empty() { "office".to_string() } else { validate_entity_id(trimmed, "avatar_key")? }
        };
        let normalized_skills = dedup_trimmed(skill_ids);
        if normalized_skills.len() > MAX_OFFICE_ROOM_SKILLS {
            return Err(invalid_input(format!("office room skill_ids exceeds maximum of {MAX_OFFICE_ROOM_SKILLS}")));
        }
        for skill in &normalized_skills {
            if !pao_core::is_valid_slug(skill, 64) {
                return Err(invalid_input(format!("invalid office room skill_id `{skill}`")));
            }
        }
        let skill_ids_json = serde_json::to_string(&normalized_skills).expect("Vec<String> always serializes");

        let id = match room_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => validate_entity_id(explicit, "room_id")?,
            None => format!("room-{}", Uuid::now_v7()),
        };

        let tx = self.conn.unchecked_transaction()?;
        let now = format_utc(now_utc());
        let exists: Option<i64> =
            tx.query_row("SELECT 1 FROM office_rooms WHERE id = ?1", [&id], |r| r.get(0)).optional()?;

        if exists.is_some() {
            tx.execute(
                "UPDATE office_rooms
                 SET name = ?1, description = ?2, avatar_key = ?3, skill_ids_json = ?4, updated_at = ?5
                 WHERE id = ?6",
                params![name, description, avatar_key, skill_ids_json, &now, &id],
            )?;
        } else {
            let next_sort: i64 =
                tx.query_row("SELECT COALESCE(MAX(sort_order), -1) + 1 FROM office_rooms", [], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO office_rooms (
                    id, name, description, avatar_key, skill_ids_json, is_default, sort_order, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8)",
                params![&id, name, description, avatar_key, skill_ids_json, next_sort, &now, &now],
            )?;
        }

        let room = load_room_wire(&tx, &id)?.expect("just upserted office room must exist");
        tx.commit()?;
        Ok(room)
    }

    pub fn get_office_room(&self, room_id: &str) -> Result<Option<OfficeRoomWire>> {
        load_room_wire(&self.conn, room_id)
    }

    /// Lists all registered AI Office rooms ordered by `sort_order`, `created_at`, and `id`.
    pub fn list_office_rooms(&self) -> Result<Vec<OfficeRoomWire>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, description, avatar_key, skill_ids_json, is_default
             FROM office_rooms
             ORDER BY sort_order ASC, created_at ASC, id ASC",
        )?;
        let raw_rows: Vec<(String, String, String, String, Vec<String>, bool)> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    parse_json_vec(r.get(4)?, 4)?,
                    r.get::<_, i64>(5)? != 0,
                ))
            })?
            .collect::<Result<Vec<_>>>()?;
        let mut rooms = Vec::with_capacity(raw_rows.len());
        for (id, name, description, avatar_key, skill_ids, is_default) in raw_rows {
            let (pending_review_count, active_task_count) = load_room_counts(&self.conn, &id)?;
            rooms.push(OfficeRoomWire {
                id,
                name,
                description,
                avatar_key,
                skill_ids,
                is_default,
                status: derive_room_status(pending_review_count, active_task_count),
                status_bubble: String::new(),
                pending_review_count,
                active_task_count,
            });
        }
        Ok(rooms)
    }

    /// Deletes a custom AI Office room.
    /// - Returns `Ok(false)` when `room_id` does not exist.
    /// - Returns `Err` when attempting to delete a built-in default room.
    /// - Gracefully re-homes existing tasks to a fallback room and disables/re-homes schedules
    ///   (fail-closed so orphaned schedules never run silently in a different room).
    pub fn delete_office_room(&self, room_id: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let existing: Option<i64> =
            tx.query_row("SELECT is_default FROM office_rooms WHERE id = ?1", [room_id], |r| r.get(0)).optional()?;
        let Some(is_default) = existing else {
            tx.commit()?;
            return Ok(false);
        };
        if is_default != 0 {
            return Err(invalid_input(format!("cannot delete default office room `{room_id}`")));
        }

        let fallback_room: Option<String> = tx
            .query_row(
                "SELECT id FROM office_rooms
                 WHERE id != ?1
                 ORDER BY is_default DESC, sort_order ASC, created_at ASC
                 LIMIT 1",
                [room_id],
                |r| r.get(0),
            )
            .optional()?;

        let now = format_utc(now_utc());
        if let Some(fallback_id) = fallback_room.as_deref() {
            tx.execute(
                "UPDATE office_tasks SET room_id = ?1, updated_at = ?2 WHERE room_id = ?3",
                params![fallback_id, &now, room_id],
            )?;
            tx.execute(
                "UPDATE office_schedules
                 SET room_id = ?1, enabled = 0, next_run_at = NULL, updated_at = ?2
                 WHERE room_id = ?3",
                params![fallback_id, &now, room_id],
            )?;
        } else {
            tx.execute(
                "UPDATE office_schedules SET enabled = 0, next_run_at = NULL, updated_at = ?1 WHERE room_id = ?2",
                params![&now, room_id],
            )?;
        }

        let deleted = tx.execute("DELETE FROM office_rooms WHERE id = ?1", [room_id])?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    // ========================================================================
    // AI Office Tasks & Subtasks (Checklists)
    // ========================================================================

    pub fn create_office_task(
        &self,
        room_id: &str,
        title: &str,
        summary: &str,
        workflow_id: Option<WorkflowId>,
        session_id: Option<SessionId>,
    ) -> Result<OfficeTaskWire> {
        let room_id = room_id.trim();
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid_input("office task title must not be empty"));
        }
        validate_max_chars(title, MAX_OFFICE_TITLE_CHARS, "office task title")?;
        let summary = summary.trim();
        validate_max_chars(summary, MAX_OFFICE_DESC_CHARS, "office task summary")?;

        let tx = self.conn.unchecked_transaction()?;
        if !room_exists(&tx, room_id)? {
            return Err(invalid_input(format!("office room not found: `{room_id}`")));
        }

        let id = format!("task-{}", Uuid::now_v7());
        let now_dt = now_utc();
        let now = format_utc(now_dt);
        tx.execute(
            "INSERT INTO office_tasks (
                id, room_id, title, status, workflow_id, session_id, artifact_ids_json, summary, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', ?7, ?8, ?9)",
            params![
                &id,
                room_id,
                title,
                task_status_as_str(OfficeTaskStatus::InProgress),
                workflow_id.map(|w| w.to_string()),
                session_id.map(|s| s.to_string()),
                summary.trim(),
                &now,
                &now,
            ],
        )?;
        tx.commit()?;

        Ok(OfficeTaskWire {
            id,
            room_id: room_id.to_string(),
            title: title.to_string(),
            status: OfficeTaskStatus::InProgress,
            workflow_id,
            session_id,
            artifact_ids: Vec::new(),
            summary: summary.trim().to_string(),
            subtasks: Vec::new(),
            created_at: now_dt,
            updated_at: now_dt,
        })
    }

    /// Creates or updates the AI Office task linked to `input.workflow_id`, merging artifact IDs
    /// and preserving existing checklist subtasks.
    pub fn upsert_workflow_office_task(&self, input: &WorkflowTaskUpsert) -> Result<OfficeTaskWire> {
        let tx = self.conn.unchecked_transaction()?;
        let wf_key = input.workflow_id.to_string();
        let now = format_utc(now_utc());

        let existing = tx
            .query_row(
                "SELECT id, room_id, title, status, workflow_id, session_id, artifact_ids_json, summary, created_at, updated_at
                 FROM office_tasks
                 WHERE workflow_id = ?1",
                [&wf_key],
                row_to_task_without_subtasks,
            )
            .optional()?;

        let task_id = if let Some(prev) = existing {
            let next_room = if !input.room_id.trim().is_empty() && room_exists(&tx, input.room_id.trim())? {
                input.room_id.trim().to_string()
            } else {
                prev.room_id
            };
            let next_title = if input.title.trim().is_empty() { prev.title } else { input.title.trim().to_string() };
            let next_session = input.session_id.or(prev.session_id);
            let next_summary =
                if input.summary.trim().is_empty() { prev.summary } else { input.summary.trim().to_string() };
            let merged_artifacts = merge_unique_strings(prev.artifact_ids, &input.artifact_ids);
            let artifacts_json = serde_json::to_string(&merged_artifacts).expect("Vec<String> always serializes");

            tx.execute(
                "UPDATE office_tasks
                 SET room_id = ?1, title = ?2, status = ?3, session_id = ?4, artifact_ids_json = ?5, summary = ?6, updated_at = ?7
                 WHERE id = ?8",
                params![
                    next_room,
                    next_title,
                    task_status_as_str(input.status),
                    next_session.map(|s| s.to_string()),
                    artifacts_json,
                    next_summary,
                    &now,
                    &prev.id,
                ],
            )?;
            prev.id
        } else {
            let room_id = input.room_id.trim();
            if !room_exists(&tx, room_id)? {
                return Err(invalid_input(format!("office room not found: `{room_id}`")));
            }
            let title = input.title.trim();
            if title.is_empty() {
                return Err(invalid_input("workflow office task title must not be empty"));
            }
            let id = format!("task-{}", Uuid::now_v7());
            let artifacts = dedup_trimmed(&input.artifact_ids);
            let artifacts_json = serde_json::to_string(&artifacts).expect("Vec<String> always serializes");
            tx.execute(
                "INSERT INTO office_tasks (
                    id, room_id, title, status, workflow_id, session_id, artifact_ids_json, summary, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    &id,
                    room_id,
                    title,
                    task_status_as_str(input.status),
                    &wf_key,
                    input.session_id.map(|s| s.to_string()),
                    artifacts_json,
                    input.summary.trim(),
                    &now,
                    &now,
                ],
            )?;
            id
        };

        let task = load_task_with_subtasks(&tx, &task_id)?.expect("just upserted office task must exist");
        tx.commit()?;
        Ok(task)
    }

    pub fn get_office_task(&self, task_id: &str) -> Result<Option<OfficeTaskWire>> {
        load_task_with_subtasks(&self.conn, task_id)
    }

    pub fn update_office_task_status(
        &self,
        task_id: &str,
        status: OfficeTaskStatus,
        summary: Option<&str>,
    ) -> Result<Option<OfficeTaskWire>> {
        let tx = self.conn.unchecked_transaction()?;
        let now = format_utc(now_utc());
        let updated = match summary {
            Some(text) => {
                let text = text.trim();
                validate_max_chars(text, MAX_OFFICE_DESC_CHARS, "office task summary")?;
                tx.execute(
                    "UPDATE office_tasks SET status = ?1, summary = ?2, updated_at = ?3 WHERE id = ?4",
                    params![task_status_as_str(status), text, &now, task_id],
                )?
            }
            None => tx.execute(
                "UPDATE office_tasks SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![task_status_as_str(status), &now, task_id],
            )?,
        };
        if updated == 0 {
            tx.commit()?;
            return Ok(None);
        }
        let task = load_task_with_subtasks(&tx, task_id)?;
        tx.commit()?;
        Ok(task)
    }

    pub fn attach_office_task_artifacts(
        &self,
        task_id: &str,
        artifact_ids: &[String],
    ) -> Result<Option<OfficeTaskWire>> {
        let tx = self.conn.unchecked_transaction()?;
        let existing_json: Option<String> = tx
            .query_row("SELECT artifact_ids_json FROM office_tasks WHERE id = ?1", [task_id], |r| r.get(0))
            .optional()?;
        let Some(raw_json) = existing_json else {
            tx.commit()?;
            return Ok(None);
        };
        let existing = parse_json_vec(raw_json, 0)?;
        let merged = merge_unique_strings(existing, artifact_ids);
        let merged_json = serde_json::to_string(&merged).expect("Vec<String> always serializes");
        let now = format_utc(now_utc());
        tx.execute(
            "UPDATE office_tasks SET artifact_ids_json = ?1, updated_at = ?2 WHERE id = ?3",
            params![merged_json, &now, task_id],
        )?;
        let task = load_task_with_subtasks(&tx, task_id)?;
        tx.commit()?;
        Ok(task)
    }

    pub fn add_office_subtask(&self, task_id: &str, title: &str, assignee: &str) -> Result<OfficeSubtaskWire> {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid_input("office subtask title must not be empty"));
        }
        validate_max_chars(title, MAX_OFFICE_TITLE_CHARS, "office subtask title")?;
        let assignee = assignee.trim();
        validate_max_chars(assignee, MAX_OFFICE_TITLE_CHARS, "office subtask assignee")?;

        let tx = self.conn.unchecked_transaction()?;
        let task_exists: Option<i64> =
            tx.query_row("SELECT 1 FROM office_tasks WHERE id = ?1", [task_id], |r| r.get(0)).optional()?;
        if task_exists.is_none() {
            return Err(invalid_input(format!("office task not found: `{task_id}`")));
        }

        let next_sort: i64 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM office_subtasks WHERE task_id = ?1",
            [task_id],
            |r| r.get(0),
        )?;
        let id = format!("subtask-{}", Uuid::now_v7());
        let now_dt = now_utc();
        let now = format_utc(now_dt);

        tx.execute(
            "INSERT INTO office_subtasks (
                id, task_id, title, assignee, done, sort_order, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7)",
            params![&id, task_id, title, assignee, next_sort, &now, &now],
        )?;
        tx.execute("UPDATE office_tasks SET updated_at = ?1 WHERE id = ?2", params![&now, task_id])?;
        tx.commit()?;

        Ok(OfficeSubtaskWire {
            id,
            task_id: task_id.to_string(),
            title: title.to_string(),
            assignee: assignee.to_string(),
            done: false,
            created_at: now_dt,
            updated_at: now_dt,
        })
    }

    pub fn toggle_office_subtask(
        &self,
        task_id: &str,
        subtask_id: &str,
        done: bool,
    ) -> Result<Option<OfficeSubtaskWire>> {
        let tx = self.conn.unchecked_transaction()?;
        let now = format_utc(now_utc());
        let updated = tx.execute(
            "UPDATE office_subtasks SET done = ?1, updated_at = ?2 WHERE id = ?3 AND task_id = ?4",
            params![i64::from(done), &now, subtask_id, task_id],
        )?;
        if updated == 0 {
            tx.commit()?;
            return Ok(None);
        }
        tx.execute("UPDATE office_tasks SET updated_at = ?1 WHERE id = ?2", params![&now, task_id])?;
        let subtask = tx
            .query_row(
                "SELECT id, task_id, title, assignee, done, created_at, updated_at
                 FROM office_subtasks
                 WHERE id = ?1 AND task_id = ?2",
                params![subtask_id, task_id],
                row_to_subtask,
            )
            .optional()?;
        tx.commit()?;
        Ok(subtask)
    }

    pub fn delete_office_subtask(&self, task_id: &str, subtask_id: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let deleted =
            tx.execute("DELETE FROM office_subtasks WHERE id = ?1 AND task_id = ?2", params![subtask_id, task_id])?;
        if deleted > 0 {
            let now = format_utc(now_utc());
            tx.execute("UPDATE office_tasks SET updated_at = ?1 WHERE id = ?2", params![&now, task_id])?;
        }
        tx.commit()?;
        Ok(deleted > 0)
    }

    // ========================================================================
    // AI Office Live Feed
    // ========================================================================

    pub fn append_office_feed(
        &self,
        room_id: &str,
        room_name: &str,
        actor: &str,
        message: &str,
        level: &str,
    ) -> Result<OfficeFeedItemWire> {
        self.append_office_feed_at(room_id, room_name, actor, message, level, now_utc())
    }

    pub fn append_office_feed_at(
        &self,
        room_id: &str,
        room_name: &str,
        actor: &str,
        message: &str,
        level: &str,
        at: DateTime<Utc>,
    ) -> Result<OfficeFeedItemWire> {
        let message = message.trim();
        if message.is_empty() {
            return Err(invalid_input("office feed message must not be empty"));
        }
        let room_id = room_id.trim();
        let actor = actor.trim();
        let level = {
            let trimmed = level.trim().to_ascii_lowercase();
            if trimmed.is_empty() { "info".to_string() } else { trimmed }
        };

        let tx = self.conn.unchecked_transaction()?;
        let resolved_room_name = if !room_name.trim().is_empty() {
            room_name.trim().to_string()
        } else {
            tx.query_row("SELECT name FROM office_rooms WHERE id = ?1", [room_id], |r| r.get::<_, String>(0))
                .optional()?
                .unwrap_or_else(|| room_id.to_string())
        };

        let id = format!("feed-{}", Uuid::now_v7());
        let at_str = format_utc(at);
        tx.execute(
            "INSERT INTO office_feed (id, room_id, room_name, actor, message, level, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![&id, room_id, &resolved_room_name, actor, message, &level, &at_str],
        )?;
        tx.execute(
            "DELETE FROM office_feed
             WHERE id NOT IN (
                 SELECT id FROM office_feed
                 ORDER BY at DESC, id DESC
                 LIMIT ?1
             )",
            [OFFICE_FEED_MAX_ITEMS as i64],
        )?;
        tx.commit()?;

        Ok(OfficeFeedItemWire {
            id,
            room_id: room_id.to_string(),
            room_name: resolved_room_name,
            actor: actor.to_string(),
            message: message.to_string(),
            level,
            at,
        })
    }

    // ========================================================================
    // AI Office Schedules (`ORCH-14`)
    // ========================================================================

    /// Validates `input.cron_expr` via `pao_core::validate_cron_expr`, computes `next_run_at`
    /// via `pao_core::next_scheduled_run` (when `enabled == true`), and upserts the schedule.
    pub fn save_office_schedule(&self, input: &OfficeScheduleInput, now: DateTime<Utc>) -> Result<OfficeScheduleWire> {
        let room_id = input.room_id.trim();
        let name = input.name.trim();
        let subtasks = sanitize_employee_subtasks(&input.subtasks)?;
        let prompt = {
            let trimmed = input.prompt.trim();
            if trimmed.is_empty() && !subtasks.is_empty() {
                subtasks
                    .iter()
                    .enumerate()
                    .map(|(i, s)| format!("{}) {}", i + 1, s.title))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                trimmed.to_string()
            }
        };
        let cron_expr = input.cron_expr.trim();
        if name.is_empty() {
            return Err(invalid_input("office schedule name must not be empty"));
        }
        validate_max_chars(name, MAX_OFFICE_TITLE_CHARS, "office schedule name")?;
        if prompt.is_empty() {
            return Err(invalid_input("office schedule prompt must not be empty"));
        }
        validate_max_chars(&prompt, MAX_OFFICE_PROMPT_CHARS, "office schedule prompt")?;
        pao_core::validate_cron_expr(cron_expr)
            .map_err(|err| invalid_input(format!("invalid cron expression `{cron_expr}`: {err}")))?;

        let next_run_at = if input.enabled {
            Some(pao_core::next_scheduled_run_in_tz(cron_expr, now, &Local).map_err(invalid_input)?)
        } else {
            None
        };
        let representative_skill =
            input.representative_skill.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if let Some(ref skill) = representative_skill
            && !pao_core::is_valid_slug(skill, 64)
        {
            return Err(invalid_input(format!("invalid representative_skill `{skill}`")));
        }

        let id = match input.schedule_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => validate_entity_id(explicit, "schedule_id")?,
            None => format!("sched-{}", Uuid::now_v7()),
        };
        let subtasks_json = serde_json::to_string(&subtasks).expect("EmployeeSubtaskWire serializes");

        let tx = self.conn.unchecked_transaction()?;
        if !room_exists(&tx, room_id)? {
            return Err(invalid_input(format!("office room not found: `{room_id}`")));
        }

        let now_str = format_utc(now);
        let next_str = next_run_at.map(format_utc);
        let existing: Option<(String, i64)> = tx
            .query_row("SELECT avatar_key, favorite FROM office_schedules WHERE id = ?1", [&id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;

        let avatar_key = match &input.avatar_key {
            Some(raw) => raw.trim().to_string(),
            None => existing.as_ref().map(|(k, _)| k.clone()).unwrap_or_default(),
        };
        validate_max_chars(&avatar_key, 64, "employee avatar_key")?;
        let favorite = match input.favorite {
            Some(f) => i64::from(f),
            None => existing.as_ref().map(|(_, fav)| *fav).unwrap_or(0),
        };

        if existing.is_some() {
            tx.execute(
                "UPDATE office_schedules
                 SET room_id = ?1, name = ?2, prompt = ?3, representative_skill = ?4,
                     cron_expr = ?5, enabled = ?6, next_run_at = ?7, avatar_key = ?8,
                     subtasks_json = ?9, favorite = ?10, updated_at = ?11
                 WHERE id = ?12",
                params![
                    room_id,
                    name,
                    &prompt,
                    &representative_skill,
                    cron_expr,
                    i64::from(input.enabled),
                    &next_str,
                    &avatar_key,
                    &subtasks_json,
                    favorite,
                    &now_str,
                    &id,
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO office_schedules (
                    id, room_id, name, prompt, representative_skill, cron_expr, enabled,
                    last_run_at, next_run_at, last_status, last_task_id, avatar_key, subtasks_json, favorite,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, NULL, NULL, ?9, ?10, ?11, ?12, ?13)",
                params![
                    &id,
                    room_id,
                    name,
                    &prompt,
                    &representative_skill,
                    cron_expr,
                    i64::from(input.enabled),
                    &next_str,
                    &avatar_key,
                    &subtasks_json,
                    favorite,
                    &now_str,
                    &now_str,
                ],
            )?;
        }

        let sql = format!("SELECT {SCHEDULE_COLUMNS} FROM office_schedules WHERE id = ?1");
        let schedule = tx.query_row(&sql, [&id], row_to_schedule)?;
        tx.commit()?;
        Ok(schedule)
    }

    pub fn get_office_schedule(&self, schedule_id: &str) -> Result<Option<OfficeScheduleWire>> {
        let sql = format!("SELECT {SCHEDULE_COLUMNS} FROM office_schedules WHERE id = ?1");
        self.conn.query_row(&sql, [schedule_id], row_to_schedule).optional()
    }

    pub fn delete_office_schedule(&self, schedule_id: &str) -> Result<bool> {
        let deleted = self.conn.execute("DELETE FROM office_schedules WHERE id = ?1", [schedule_id])?;
        Ok(deleted > 0)
    }

    /// Returns enabled schedules whose `next_run_at <= now`, ordered earliest-due first.
    /// Returns an empty vector when no enabled schedules are due (`idle_llm_calls = 0`).
    pub fn due_office_schedules(&self, now: DateTime<Utc>) -> Result<Vec<OfficeScheduleWire>> {
        let sql = format!(
            "SELECT {SCHEDULE_COLUMNS} FROM office_schedules
             WHERE enabled = 1 AND next_run_at IS NOT NULL
             ORDER BY next_run_at ASC, id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], row_to_schedule)?.collect::<Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter(|sched| sched.next_run_at.is_some_and(|next| next <= now)).collect())
    }

    /// Records a schedule run and advances `next_run_at` via `pao_core::next_scheduled_run`
    /// (keeping `next_run_at = None` if the schedule is currently disabled).
    pub fn mark_office_schedule_ran(
        &self,
        schedule_id: &str,
        now: DateTime<Utc>,
        status: &str,
        task_id: Option<&str>,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let row: Option<(String, i64)> = tx
            .query_row("SELECT cron_expr, enabled FROM office_schedules WHERE id = ?1", [schedule_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((cron_expr, enabled)) = row else {
            return Err(invalid_input(format!("office schedule not found: `{schedule_id}`")));
        };

        let next_run_at = if enabled != 0 {
            Some(pao_core::next_scheduled_run_in_tz(&cron_expr, now, &Local).map_err(invalid_input)?)
        } else {
            None
        };
        let now_str = format_utc(now);
        let next_str = next_run_at.map(format_utc);
        let status = status.trim();
        let task_id = task_id.map(str::trim).filter(|s| !s.is_empty());

        tx.execute(
            "UPDATE office_schedules
             SET last_run_at = ?1, next_run_at = ?2, last_status = ?3, last_task_id = ?4, updated_at = ?5
             WHERE id = ?6",
            params![&now_str, &next_str, status, task_id, &now_str, schedule_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Recomputes `next_run_at` in the host's local timezone for enabled schedules whose
    /// stored `next_run_at` is missing or still in the future (migrating legacy UTC schedules
    /// on startup without dropping already-due runs).
    pub fn refresh_future_office_schedules(&self, now: DateTime<Utc>) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(String, String, Option<DateTime<Utc>>)> = {
            let mut stmt = tx.prepare(
                "SELECT id, cron_expr, next_run_at FROM office_schedules WHERE enabled = 1",
            )?;
            stmt.query_map([], |r| {
                let next = r.get::<_, Option<String>>(2)?.map(|s| parse_utc(s, 2)).transpose()?;
                Ok((r.get(0)?, r.get(1)?, next))
            })?
            .collect::<Result<Vec<_>>>()?
        };

        let mut updated = 0usize;
        let now_str = format_utc(now);
        for (id, cron_expr, stored_next) in rows {
            // Preserve already-due schedules so the scheduler fires them immediately.
            if stored_next.is_some_and(|next| next <= now) {
                continue;
            }
            let Ok(expected) = pao_core::next_scheduled_run_in_tz(&cron_expr, now, &Local) else {
                continue;
            };
            if stored_next != Some(expected) {
                let next_str = format_utc(expected);
                tx.execute(
                    "UPDATE office_schedules SET next_run_at = ?1, updated_at = ?2 WHERE id = ?3",
                    params![&next_str, &now_str, &id],
                )?;
                updated += 1;
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    // ========================================================================
    // AI Office Snapshot Projection
    // ========================================================================

    /// Projects the complete `OfficeSnapshotWire` with per-room pending review / active task counts,
    /// live status & bubble overlays, nested checklist subtasks, recent feed (newest-first), and schedules.
    pub fn office_snapshot(
        &self,
        active_room_bubbles: &HashMap<String, (OfficeRoomStatus, String)>,
    ) -> Result<OfficeSnapshotWire> {
        let mut subtasks_by_task: HashMap<String, Vec<OfficeSubtaskWire>> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, task_id, title, assignee, done, created_at, updated_at
                 FROM office_subtasks
                 ORDER BY sort_order ASC, created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map([], row_to_subtask)?;
            for item in rows {
                let sub = item?;
                subtasks_by_task.entry(sub.task_id.clone()).or_default().push(sub);
            }
        }

        let mut tasks = {
            let mut stmt = self.conn.prepare(
                "SELECT id, room_id, title, status, workflow_id, session_id, artifact_ids_json, summary, created_at, updated_at
                 FROM office_tasks
                 ORDER BY updated_at DESC, created_at DESC, id DESC",
            )?;
            stmt.query_map([], row_to_task_without_subtasks)?.collect::<Result<Vec<_>>>()?
        };

        let mut pending_by_room: HashMap<String, u32> = HashMap::new();
        let mut active_by_room: HashMap<String, u32> = HashMap::new();
        let mut total_pending_review: u32 = 0;

        for task in &mut tasks {
            if let Some(subs) = subtasks_by_task.remove(&task.id) {
                task.subtasks = subs;
            }
            match task.status {
                OfficeTaskStatus::AwaitingReview => {
                    *pending_by_room.entry(task.room_id.clone()).or_insert(0) += 1;
                    total_pending_review += 1;
                }
                OfficeTaskStatus::InProgress => {
                    *active_by_room.entry(task.room_id.clone()).or_insert(0) += 1;
                }
                OfficeTaskStatus::OnHold | OfficeTaskStatus::Done => {}
            }
        }

        let rooms = {
            let mut stmt = self.conn.prepare(
                "SELECT id, name, description, avatar_key, skill_ids_json, is_default
                 FROM office_rooms
                 ORDER BY sort_order ASC, created_at ASC, id ASC",
            )?;
            stmt.query_map([], |r| {
                let id: String = r.get(0)?;
                let pending_review_count = pending_by_room.get(&id).copied().unwrap_or(0);
                let active_task_count = active_by_room.get(&id).copied().unwrap_or(0);
                let (status, status_bubble) = match active_room_bubbles.get(&id) {
                    Some((live_status, live_bubble)) => (*live_status, live_bubble.clone()),
                    None => (derive_room_status(pending_review_count, active_task_count), String::new()),
                };
                Ok(OfficeRoomWire {
                    id,
                    name: r.get(1)?,
                    description: r.get(2)?,
                    avatar_key: r.get(3)?,
                    skill_ids: parse_json_vec(r.get(4)?, 4)?,
                    is_default: r.get::<_, i64>(5)? != 0,
                    status,
                    status_bubble,
                    pending_review_count,
                    active_task_count,
                })
            })?
            .collect::<Result<Vec<_>>>()?
        };

        let feed = {
            let mut stmt = self.conn.prepare(
                "SELECT id, room_id, room_name, actor, message, level, at
                 FROM office_feed
                 ORDER BY at DESC, id DESC
                 LIMIT ?1",
            )?;
            stmt.query_map([OFFICE_FEED_MAX_ITEMS as i64], row_to_feed_item)?.collect::<Result<Vec<_>>>()?
        };

        let mut schedules = {
            let sql = format!("SELECT {SCHEDULE_COLUMNS} FROM office_schedules ORDER BY created_at ASC, id ASC");
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map([], row_to_schedule)?.collect::<Result<Vec<_>>>()?
        };
        for sched in &mut schedules {
            if let Ok(summary) = self.employee_eval_summary(&sched.id, sched.kill_date, sched.target_success_rate_pct)
                && (summary.total_runs > 0 || summary.kill_date_overdue)
            {
                sched.eval_summary = Some(summary);
            }
        }

        Ok(OfficeSnapshotWire { rooms, tasks, feed, schedules, total_pending_review })
    }

    // ========================================================================
    // Author-Isolated Blog Drafts (`blog_drafts`)
    // ========================================================================

    /// Creates or updates a blog draft strictly scoped to `input.author_id`.
    /// Rejects cross-author overwrites when an existing draft ID belongs to another author.
    pub fn save_blog_draft(&self, input: &BlogDraftInput) -> Result<BlogDraftRecord> {
        let author_id = input.author_id.trim();
        let channel = input.channel.trim();
        let title = input.title.trim();
        if author_id.is_empty() {
            return Err(invalid_input("blog draft author_id must not be empty"));
        }
        if channel.is_empty() {
            return Err(invalid_input("blog draft channel must not be empty"));
        }
        if title.is_empty() {
            return Err(invalid_input("blog draft title must not be empty"));
        }
        let status = {
            let trimmed = input.status.trim();
            if trimmed.is_empty() { "draft" } else { trimmed }
        };
        let tags = dedup_trimmed(&input.tags);
        let tags_json = serde_json::to_string(&tags).expect("Vec<String> always serializes");

        let id = match input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => validate_entity_id(explicit, "blog_draft_id")?,
            None => format!("draft-{}", Uuid::now_v7()),
        };

        let tx = self.conn.unchecked_transaction()?;
        let now = format_utc(now_utc());
        let existing_owner: Option<String> =
            tx.query_row("SELECT author_id FROM blog_drafts WHERE id = ?1", [&id], |r| r.get(0)).optional()?;

        match existing_owner {
            Some(owner) if owner != author_id => {
                return Err(invalid_input(format!("blog draft `{id}` belongs to a different author")));
            }
            Some(_) => {
                tx.execute(
                    "UPDATE blog_drafts
                     SET channel = ?1, title = ?2, body = ?3, tags_json = ?4, status = ?5, updated_at = ?6
                     WHERE id = ?7 AND author_id = ?8",
                    params![channel, title, &input.body, tags_json, status, &now, &id, author_id],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO blog_drafts (
                        id, author_id, channel, title, body, tags_json, status, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![&id, author_id, channel, title, &input.body, tags_json, status, &now, &now],
                )?;
            }
        }

        let record = tx.query_row(
            "SELECT id, author_id, channel, title, body, tags_json, status, created_at, updated_at
             FROM blog_drafts
             WHERE id = ?1 AND author_id = ?2",
            params![&id, author_id],
            row_to_blog_draft,
        )?;
        tx.commit()?;
        Ok(record)
    }

    /// Reads a blog draft only if it belongs to `author_id`.
    pub fn read_blog_draft(&self, id: &str, author_id: &str) -> Result<Option<BlogDraftRecord>> {
        let id = id.trim();
        let author_id = author_id.trim();
        if id.is_empty() || author_id.is_empty() {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT id, author_id, channel, title, body, tags_json, status, created_at, updated_at
                 FROM blog_drafts
                 WHERE id = ?1 AND author_id = ?2",
                params![id, author_id],
                row_to_blog_draft,
            )
            .optional()
    }

    /// Lists all blog drafts belonging exclusively to `author_id`, newest-updated first.
    pub fn list_blog_drafts(&self, author_id: &str) -> Result<Vec<BlogDraftRecord>> {
        let author_id = author_id.trim();
        if author_id.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, author_id, channel, title, body, tags_json, status, created_at, updated_at
             FROM blog_drafts
             WHERE author_id = ?1
             ORDER BY updated_at DESC, id DESC",
        )?;
        stmt.query_map([author_id], row_to_blog_draft)?.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use pao_protocol::{AgentKind, EventBody};

    fn sample_skill(id: &str, default_room: Option<&str>) -> SkillInfo {
        SkillInfo {
            id: id.into(),
            version: "1.0.0".into(),
            builtin: true,
            description: format!("{id} skill"),
            allowed_tools: vec!["Read".into()],
            representative: true,
            companion_skills: Vec::new(),
            default_room: default_room.map(str::to_string),
        }
    }

    #[test]
    fn schema_v2_migrates_cleanly_to_v3_and_preserves_existing_data() {
        let dir = std::env::temp_dir().join(format!("pao-store-v2-to-v3-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.db");
        let session_id = Uuid::now_v7();

        // Build a genuine v2 schema database before opening via v3 Store.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE events (
                    seq INTEGER PRIMARY KEY AUTOINCREMENT,
                    id TEXT NOT NULL UNIQUE,
                    at INTEGER NOT NULL,
                    session_id TEXT NOT NULL,
                    task_id TEXT,
                    body TEXT NOT NULL
                 );
                 CREATE TABLE commands (
                    cmd_id TEXT PRIMARY KEY,
                    outcome TEXT NOT NULL
                 );
                 CREATE TABLE publish_intents (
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
                 CREATE TABLE budget_ledger (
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
                 );",
            )
            .unwrap();
            let body = serde_json::to_string(&EventBody::SessionCreated {
                agent: AgentKind::Mock,
                model: None,
                workspace: "/tmp".into(),
                parent_session_id: None,
                hidden_from_sidebar: false,
                office_room_id: None,
            })
            .unwrap();
            conn.execute(
                "INSERT INTO events (id, at, session_id, task_id, body) VALUES (?1, 1000, ?2, NULL, ?3)",
                params![Uuid::now_v7().to_string(), session_id.to_string(), body],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
        }

        // Reopen with v3 Store: existing v2 data must survive and v3 tables must work.
        {
            let store = Store::open(&path).unwrap();
            let version: i64 = store.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
            assert_eq!(version, 3);
            assert_eq!(store.events_after(0).unwrap().len(), 1);

            store.ensure_default_office_rooms(&[]).unwrap();
            let snap = store.office_snapshot(&HashMap::new()).unwrap();
            assert_eq!(snap.rooms.len(), 3);

            let draft = store
                .save_blog_draft(&BlogDraftInput {
                    id: None,
                    author_id: "owner".into(),
                    channel: "naver-blog".into(),
                    title: "Migrated DB Draft".into(),
                    body: "hello".into(),
                    tags: vec!["pao".into()],
                    status: "draft".into(),
                })
                .unwrap();
            assert!(store.read_blog_draft(&draft.id, "owner").unwrap().is_some());
        }

        // Opening a database with newer schema version (v4) must fail closed.
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 4).unwrap();
        }
        assert!(Store::open(&path).is_err());

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn default_room_seeding_groups_skills_and_preserves_owner_customizations() {
        let store = Store::open_in_memory().unwrap();
        let skills = vec![
            sample_skill("code-agent", Some("dev-room")),
            sample_skill("naver-blog", Some("marketing-room")),
            sample_skill("naver-blog", Some("marketing-room")), // duplicate ignored
            sample_skill("ops-monitor", Some("ops-room")),
            sample_skill("unassigned-helper", None),
        ];

        store.ensure_default_office_rooms(&skills).unwrap();
        let snap = store.office_snapshot(&HashMap::new()).unwrap();
        assert_eq!(snap.rooms.len(), 3);
        assert_eq!(snap.rooms[0].id, "dev-room");
        assert_eq!(snap.rooms[0].name, "개발");
        assert_eq!(snap.rooms[0].skill_ids, vec!["code-agent"]);
        assert!(snap.rooms[0].is_default);

        assert_eq!(snap.rooms[1].id, "marketing-room");
        assert_eq!(snap.rooms[1].name, "마케팅");
        assert_eq!(snap.rooms[1].skill_ids, vec!["naver-blog"]);

        assert_eq!(snap.rooms[2].id, "ops-room");
        assert_eq!(snap.rooms[2].name, "운영팀");
        assert_eq!(snap.rooms[2].skill_ids, vec!["ops-monitor"]);

        // Owner customizes marketing-room name & skills.
        let edited = store
            .save_office_room(
                Some("marketing-room"),
                "나의 마케팅 스튜디오",
                "커스텀 설명",
                "quill",
                &["blog-pm".into(), "tistory-blog".into()],
            )
            .unwrap();
        assert_eq!(edited.name, "나의 마케팅 스튜디오");
        assert!(edited.is_default);

        // Subsequent startup seeding must NOT overwrite owner customizations.
        store.ensure_default_office_rooms(&[sample_skill("naver-blog", Some("marketing-room"))]).unwrap();
        let after = store.get_office_room("marketing-room").unwrap().unwrap();
        assert_eq!(after.name, "나의 마케팅 스튜디오");
        assert_eq!(after.description, "커스텀 설명");
        assert_eq!(after.avatar_key, "quill");
        assert_eq!(after.skill_ids, vec!["blog-pm", "tistory-blog"]);
    }

    #[test]
    fn custom_room_crud_rehomes_tasks_and_disables_schedules_on_delete() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();

        // Create custom room.
        let custom =
            store.save_office_room(None, "리서치실", "트렌드 분석 전용", "search", &["web-research".into()]).unwrap();
        assert!(!custom.is_default);
        assert_eq!(custom.name, "리서치실");

        // Update custom room.
        let updated = store
            .save_office_room(
                Some(&custom.id),
                "마켓 리서치실",
                "주간 리서치",
                "chart",
                &["web-research".into(), "summarizer".into()],
            )
            .unwrap();
        assert_eq!(updated.id, custom.id);
        assert_eq!(updated.name, "마켓 리서치실");
        assert_eq!(updated.skill_ids.len(), 2);

        // Attach a task and an enabled schedule to the custom room.
        let task = store.create_office_task(&custom.id, "시장 조사", "요약", None, None).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 5, 9, 0, 0).unwrap();
        let sched = store
            .save_office_schedule(
                &OfficeScheduleInput {
                    schedule_id: None,
                    room_id: custom.id.clone(),
                    name: "주간 리서치".into(),
                    prompt: "트렌드 정리".into(),
                    representative_skill: None,
                    cron_expr: "0 9 * * 1".into(),
                    enabled: true,
                    ..Default::default()
                },
                now,
            )
            .unwrap();
        assert!(sched.enabled);

        // Deleting nonexistent room returns Ok(false).
        assert!(!store.delete_office_room("nonexistent-room").unwrap());

        // Deleting default room is rejected with clear error.
        assert!(store.delete_office_room("dev-room").is_err());

        // Deleting custom room succeeds, re-homes its task to default fallback room, and disables its schedule.
        assert!(store.delete_office_room(&custom.id).unwrap());
        assert!(store.get_office_room(&custom.id).unwrap().is_none());

        let rehomed_task = store.get_office_task(&task.id).unwrap().unwrap();
        assert_eq!(rehomed_task.room_id, "dev-room");

        let rehomed_sched = store.get_office_schedule(&sched.id).unwrap().unwrap();
        assert_eq!(rehomed_sched.room_id, "dev-room");
        assert!(!rehomed_sched.enabled);
        assert!(rehomed_sched.next_run_at.is_none());
    }

    #[test]
    fn manual_subtasks_add_toggle_undo_delete_and_workflow_upsert_sync() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();

        let wf_id = Uuid::now_v7();
        let sess_id = Uuid::now_v7();
        let created = store
            .upsert_workflow_office_task(&WorkflowTaskUpsert {
                workflow_id: wf_id,
                room_id: "dev-room".into(),
                title: "성수동 카페 포스팅".into(),
                status: OfficeTaskStatus::InProgress,
                session_id: Some(sess_id),
                summary: "초안 작성 중".into(),
                artifact_ids: vec!["draft-1.md".into()],
            })
            .unwrap();
        assert_eq!(created.status, OfficeTaskStatus::InProgress);
        assert_eq!(created.artifact_ids, vec!["draft-1.md"]);

        // Add manual checklist subtasks.
        let s1 = store.add_office_subtask(&created.id, "사진 보정 확인", "owner").unwrap();
        let s2 = store.add_office_subtask(&created.id, "네이버 태그 검수", "blog-evaluator").unwrap();
        assert!(!s1.done);
        assert!(!s2.done);

        // Toggle done -> true, then undo -> false.
        let checked = store.toggle_office_subtask(&created.id, &s1.id, true).unwrap().unwrap();
        assert!(checked.done);
        let undone = store.toggle_office_subtask(&created.id, &s1.id, false).unwrap().unwrap();
        assert!(!undone.done);

        // Mismatched task_id returns None / false (isolation).
        assert!(store.toggle_office_subtask("wrong-task", &s1.id, true).unwrap().is_none());
        assert!(!store.delete_office_subtask("wrong-task", &s2.id).unwrap());

        // Delete s2.
        assert!(store.delete_office_subtask(&created.id, &s2.id).unwrap());

        // Upserting the same workflow_id updates status/summary, merges artifacts, and preserves remaining subtasks!
        let synced = store
            .upsert_workflow_office_task(&WorkflowTaskUpsert {
                workflow_id: wf_id,
                room_id: "dev-room".into(),
                title: "성수동 카페 포스팅".into(),
                status: OfficeTaskStatus::AwaitingReview,
                session_id: None,
                summary: "검수 대기".into(),
                artifact_ids: vec!["draft-1.md".into(), "preview.png".into()],
            })
            .unwrap();
        assert_eq!(synced.id, created.id);
        assert_eq!(synced.session_id, Some(sess_id));
        assert_eq!(synced.status, OfficeTaskStatus::AwaitingReview);
        assert_eq!(synced.artifact_ids, vec!["draft-1.md", "preview.png"]);
        assert_eq!(synced.subtasks.len(), 1);
        assert_eq!(synced.subtasks[0].id, s1.id);

        // Attach extra artifact + update status directly.
        let attached = store
            .attach_office_task_artifacts(&created.id, &["preview.png".into(), "meta.json".into()])
            .unwrap()
            .unwrap();
        assert_eq!(attached.artifact_ids, vec!["draft-1.md", "preview.png", "meta.json"]);

        let done_task = store.update_office_task_status(&created.id, OfficeTaskStatus::Done, None).unwrap().unwrap();
        assert_eq!(done_task.status, OfficeTaskStatus::Done);
        assert_eq!(done_task.summary, "검수 대기");
    }

    #[test]
    fn feed_orders_newest_first_and_caps_at_max_items() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();

        let base = Utc.with_ymd_and_hms(2026, 12, 5, 10, 0, 0).unwrap();
        for i in 0..(OFFICE_FEED_MAX_ITEMS + 15) {
            let at = base + chrono::Duration::seconds(i as i64);
            // Passing empty room_name verifies automatic resolution from office_rooms.
            store.append_office_feed_at("dev-room", "", "blog-writer", &format!("event #{i}"), "INFO", at).unwrap();
        }

        let snap = store.office_snapshot(&HashMap::new()).unwrap();
        assert_eq!(snap.feed.len(), OFFICE_FEED_MAX_ITEMS);
        assert_eq!(snap.feed[0].message, format!("event #{}", OFFICE_FEED_MAX_ITEMS + 14));
        assert_eq!(snap.feed[0].room_name, "개발");
        assert_eq!(snap.feed[0].level, "info");
        assert_eq!(snap.feed[OFFICE_FEED_MAX_ITEMS - 1].message, "event #15");
    }

    #[test]
    fn schedules_validate_cron_filter_due_jobs_and_advance_after_run() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();

        let t0 = Utc.with_ymd_and_hms(2026, 12, 5, 8, 30, 0).unwrap();

        // Invalid cron expressions must be rejected via pao_core::validate_cron_expr.
        for bad_cron in ["not a cron", "* * *", "60 9 * * *", "0 9 31 2 *"] {
            let err = store.save_office_schedule(
                &OfficeScheduleInput {
                    schedule_id: None,
                    room_id: "dev-room".into(),
                    name: "잘못된 스케줄".into(),
                    prompt: "글 작성".into(),
                    representative_skill: Some("blog-pm".into()),
                    cron_expr: bad_cron.into(),
                    enabled: true,
                    ..Default::default()
                },
                t0,
            );
            assert!(err.is_err(), "expected invalid cron `{bad_cron}` to fail");
        }

        // Enabled schedule: daily at 09:00 local time.
        let enabled = store
            .save_office_schedule(
                &OfficeScheduleInput {
                    schedule_id: None,
                    room_id: "dev-room".into(),
                    name: "아침 블로그 초안".into(),
                    prompt: "오늘의 AI 뉴스 정리".into(),
                    representative_skill: Some("blog-pm".into()),
                    cron_expr: "0 9 * * *".into(),
                    enabled: true,
                    ..Default::default()
                },
                t0,
            )
            .unwrap();
        let expected_first = pao_core::next_scheduled_run_in_tz("0 9 * * *", t0, &Local).unwrap();
        assert_eq!(enabled.next_run_at, Some(expected_first));

        // Disabled schedule: never due (`idle_llm_calls = 0`).
        let disabled = store
            .save_office_schedule(
                &OfficeScheduleInput {
                    schedule_id: None,
                    room_id: "marketing-room".into(),
                    name: "비활성 작업".into(),
                    prompt: "체크".into(),
                    representative_skill: None,
                    cron_expr: "* * * * *".into(),
                    enabled: false,
                    ..Default::default()
                },
                t0,
            )
            .unwrap();
        assert!(disabled.next_run_at.is_none());

        // Before expected_first -> no due schedules.
        let before = expected_first - chrono::Duration::seconds(1);
        assert!(store.due_office_schedules(before).unwrap().is_empty());

        // At expected_first -> exactly the enabled schedule is due.
        let due = store.due_office_schedules(expected_first).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, enabled.id);

        // Mark ran at expected_first -> advances next_run_at to next local 09:00.
        store.mark_office_schedule_ran(&enabled.id, expected_first, "ok", Some("task-123")).unwrap();
        assert!(store.due_office_schedules(expected_first).unwrap().is_empty());

        let reloaded = store.get_office_schedule(&enabled.id).unwrap().unwrap();
        assert_eq!(reloaded.last_run_at, Some(expected_first));
        assert_eq!(reloaded.last_status.as_deref(), Some("ok"));
        assert_eq!(reloaded.last_task_id.as_deref(), Some("task-123"));
        let expected_second = pao_core::next_scheduled_run_in_tz("0 9 * * *", expected_first, &Local).unwrap();
        assert_eq!(reloaded.next_run_at, Some(expected_second));

        // Startup reconciliation repairs legacy wrong future next_run_at without dropping due runs.
        let bogus_future = expected_first + chrono::Duration::hours(9);
        store
            .conn
            .execute(
                "UPDATE office_schedules SET next_run_at = ?1 WHERE id = ?2",
                params![format_utc(bogus_future), &enabled.id],
            )
            .unwrap();
        assert_eq!(store.refresh_future_office_schedules(expected_first).unwrap(), 1);
        assert_eq!(store.get_office_schedule(&enabled.id).unwrap().unwrap().next_run_at, Some(expected_second));

        // Delete schedule.
        assert!(store.delete_office_schedule(&enabled.id).unwrap());
        assert!(!store.delete_office_schedule(&enabled.id).unwrap());
    }

    #[test]
    fn snapshot_projects_counts_and_live_room_overlays() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();

        let t1 = store.create_office_task("dev-room", "포스팅 1", "초안 완료", None, None).unwrap();
        let _t2 = store.create_office_task("dev-room", "포스팅 2", "작성 중", None, None).unwrap();
        let t3 = store.create_office_task("ops-room", "이미지 검수", "확인 필요", None, None).unwrap();
        store.update_office_task_status(&t1.id, OfficeTaskStatus::AwaitingReview, None).unwrap();
        store.update_office_task_status(&t3.id, OfficeTaskStatus::AwaitingReview, None).unwrap();

        let mut overlays = HashMap::new();
        overlays.insert("dev-room".to_string(), (OfficeRoomStatus::Working, "블로그 초안 다듬는 중".to_string()));

        let snap = store.office_snapshot(&overlays).unwrap();
        assert_eq!(snap.total_pending_review, 2);

        let blog = snap.rooms.iter().find(|r| r.id == "dev-room").unwrap();
        assert_eq!(blog.pending_review_count, 1);
        assert_eq!(blog.active_task_count, 1);
        assert_eq!(blog.status, OfficeRoomStatus::Working);
        assert_eq!(blog.status_bubble, "블로그 초안 다듬는 중");

        let browser = snap.rooms.iter().find(|r| r.id == "marketing-room").unwrap();
        assert_eq!(browser.pending_review_count, 0);
        assert_eq!(browser.active_task_count, 0);
        assert_eq!(browser.status, OfficeRoomStatus::Idle);
        assert!(browser.status_bubble.is_empty());

        let review = snap.rooms.iter().find(|r| r.id == "ops-room").unwrap();
        assert_eq!(review.pending_review_count, 1);
        assert_eq!(review.status, OfficeRoomStatus::AwaitingReview);
    }

    #[test]
    fn blog_drafts_enforce_strict_author_isolation() {
        let store = Store::open_in_memory().unwrap();

        let owner_draft = store
            .save_blog_draft(&BlogDraftInput {
                id: Some("draft-shared-id".into()),
                author_id: "owner".into(),
                channel: "naver-blog".into(),
                title: "오너 초안".into(),
                body: "오너 비밀 메모".into(),
                tags: vec!["일상".into(), "카페".into(), "일상".into()],
                status: "draft".into(),
            })
            .unwrap();
        assert_eq!(owner_draft.tags, vec!["일상", "카페"]);

        let guest_draft = store
            .save_blog_draft(&BlogDraftInput {
                id: None,
                author_id: "friend-a".into(),
                channel: "tistory-blog".into(),
                title: "지인 초안".into(),
                body: "지인 글".into(),
                tags: vec!["여행".into()],
                status: "ready".into(),
            })
            .unwrap();

        // Owner sees only owner's draft; Guest sees only guest's draft.
        assert_eq!(store.list_blog_drafts("owner").unwrap().len(), 1);
        assert_eq!(store.list_blog_drafts("owner").unwrap()[0].id, owner_draft.id);
        assert_eq!(store.list_blog_drafts("friend-a").unwrap().len(), 1);
        assert_eq!(store.list_blog_drafts("friend-a").unwrap()[0].id, guest_draft.id);

        // Cross-author read MUST return None.
        assert!(store.read_blog_draft(&owner_draft.id, "friend-a").unwrap().is_none());
        assert!(store.read_blog_draft(&guest_draft.id, "owner").unwrap().is_none());

        // Cross-author overwrite by guessing draft ID MUST fail closed.
        let hijack = store.save_blog_draft(&BlogDraftInput {
            id: Some(owner_draft.id.clone()),
            author_id: "friend-a".into(),
            channel: "naver-blog".into(),
            title: "덮어쓰기 시도".into(),
            body: "pwned".into(),
            tags: vec![],
            status: "draft".into(),
        });
        assert!(hijack.is_err());

        // Owner's own update succeeds and preserves created_at.
        let updated = store
            .save_blog_draft(&BlogDraftInput {
                id: Some(owner_draft.id.clone()),
                author_id: "owner".into(),
                channel: "naver-blog".into(),
                title: "오너 초안 v2".into(),
                body: "수정 완료".into(),
                tags: vec!["카페".into()],
                status: "ready".into(),
            })
            .unwrap();
        assert_eq!(updated.created_at, owner_draft.created_at);
        assert_eq!(updated.title, "오너 초안 v2");
        assert_eq!(updated.status, "ready");
    }

    #[test]
    fn entity_id_validation_and_office_text_bounds_fail_closed() {
        let store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();

        // Strict validate_entity_id: reject '/', ':', spaces, control chars, >64 chars.
        for bad_id in ["../escape", "room/a", "room:a", "room a", "room\x07", &"a".repeat(65)] {
            assert!(
                store.save_office_room(Some(bad_id), "방", "설명", "office", &[]).is_err(),
                "bad room_id `{bad_id}` must be rejected"
            );
        }

        // Room text & skill bounds.
        assert!(store.save_office_room(None, &"가".repeat(161), "ok", "office", &[]).is_err());
        assert!(store.save_office_room(None, "ok", &"가".repeat(4001), "office", &[]).is_err());
        assert!(store.save_office_room(None, "ok", "ok", "bad/avatar", &[]).is_err());
        let too_many_skills: Vec<String> = (0..33).map(|i| format!("skill-{i}")).collect();
        assert!(store.save_office_room(None, "ok", "ok", "office", &too_many_skills).is_err());
        assert!(store.save_office_room(None, "ok", "ok", "office", &["Bad/Skill".into()]).is_err());

        // Task & subtask bounds (4000 Unicode chars allowed for unabridged reports, 4001 rejected).
        assert!(store.create_office_task("dev-room", &"가".repeat(161), "ok", None, None).is_err());
        assert!(store.create_office_task("dev-room", "ok", &"가".repeat(4001), None, None).is_err());
        let task = store.create_office_task("dev-room", "정상 태스크", &"가".repeat(4000), None, None).unwrap();
        assert_eq!(task.summary.chars().count(), 4000);
        assert!(store.update_office_task_status(&task.id, OfficeTaskStatus::Done, Some(&"가".repeat(4001))).is_err());
        assert!(store.add_office_subtask(&task.id, &"가".repeat(161), "owner").is_err());
        assert!(store.add_office_subtask(&task.id, "ok", &"가".repeat(161)).is_err());

        // Schedule bounds.
        let now = Utc.with_ymd_and_hms(2026, 12, 5, 9, 0, 0).unwrap();
        assert!(
            store
                .save_office_schedule(
                    &OfficeScheduleInput {
                        schedule_id: Some("bad:id".into()),
                        room_id: "dev-room".into(),
                        name: "ok".into(),
                        prompt: "ok".into(),
                        representative_skill: None,
                        cron_expr: "0 9 * * *".into(),
                        enabled: true,
                        ..Default::default()
                    },
                    now,
                )
                .is_err()
        );
        assert!(
            store
                .save_office_schedule(
                    &OfficeScheduleInput {
                        schedule_id: None,
                        room_id: "dev-room".into(),
                        name: "가".repeat(161),
                        prompt: "ok".into(),
                        representative_skill: None,
                        cron_expr: "0 9 * * *".into(),
                        enabled: true,
                        ..Default::default()
                    },
                    now,
                )
                .is_err()
        );
        assert!(
            store
                .save_office_schedule(
                    &OfficeScheduleInput {
                        schedule_id: None,
                        room_id: "dev-room".into(),
                        name: "ok".into(),
                        prompt: "가".repeat(8001),
                        representative_skill: None,
                        cron_expr: "0 9 * * *".into(),
                        enabled: true,
                        ..Default::default()
                    },
                    now,
                )
                .is_err()
        );
        assert!(
            store
                .save_office_schedule(
                    &OfficeScheduleInput {
                        schedule_id: None,
                        room_id: "dev-room".into(),
                        name: "ok".into(),
                        prompt: "ok".into(),
                        representative_skill: Some("Invalid Skill!".into()),
                        cron_expr: "0 9 * * *".into(),
                        enabled: true,
                        ..Default::default()
                    },
                    now,
                )
                .is_err()
        );
        // Subtask-based employee saves without explicit prompt, preserves collaboration fields, and survives partial updates.
        let emp = store
            .save_office_schedule(
                &OfficeScheduleInput {
                    schedule_id: None,
                    room_id: "dev-room".into(),
                    name: "배포 담당 직원".into(),
                    prompt: "".into(),
                    representative_skill: None,
                    cron_expr: "0 9 * * *".into(),
                    enabled: false,
                    avatar_key: Some("emp-coder".into()),
                    subtasks: vec![EmployeeSubtaskWire {
                        id: "s1".into(),
                        title: "테스트 실행".into(),
                        prompt: "cargo test를 실행한다".into(),
                        assignee_employee_id: Some("emp-dev-1".into()),
                        depends_on: vec![],
                        input_contract: Some("branch".into()),
                        output_contract: Some("test-report".into()),
                        verification_check: None,
                    }],
                    favorite: Some(true),
                },
                now,
            )
            .unwrap();
        assert_eq!(emp.avatar_key, "emp-coder");
        assert!(emp.favorite);
        assert_eq!(emp.total_steps, 1);
        assert_eq!(emp.subtasks[0].output_contract.as_deref(), Some("test-report"));
    }
}
