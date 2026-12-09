//! SQLite persistence and pure aggregation for AI Employee evaluation runs,
//! human-approved procedure improvement proposals (with 1-click rollback),
//! Validated Production signals (Slop Meter, decision latency, Kill Date),
//! and capability frontier (`IMPOSSIBLE.md`) entries.

use crate::{Error, Result, Store};
use chrono::{DateTime, SecondsFormat, Utc};
use pao_protocol::{
    EmployeeEvalSummaryWire, EmployeeImprovementProposalWire, EmployeeRunRecordWire, EmployeeSubtaskWire,
    ImpossibleEntryWire, Uuid,
};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Type};
use std::time::SystemTime;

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

fn invalid_input(msg: impl Into<String>) -> Error {
    Error::ToSqlConversionFailure(Box::new(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg.into())))
}

#[derive(Debug, Clone)]
pub struct EmployeeRunInput {
    pub schedule_id: String,
    pub status: String,
    pub steps_completed: u32,
    pub steps_total: u32,
    pub tool_calls: u32,
    pub tool_errors: u32,
    pub approvals_asked: u32,
    pub approvals_rejected: u32,
    pub policy_denials: u32,
    pub cost_micros: u64,
    pub latency_ms: i64,
    pub decision_latency_ms: Option<i64>,
    pub reverted: bool,
    pub failure_summary: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EmployeeProposalInput {
    pub schedule_id: String,
    pub diagnosis: String,
    pub proposed_prompt: String,
    pub proposed_subtasks: Vec<EmployeeSubtaskWire>,
    pub previous_prompt: String,
    pub previous_subtasks: Vec<EmployeeSubtaskWire>,
    pub used_ai: bool,
}

#[derive(Debug, Clone)]
pub struct ImpossibleEntryInput {
    pub schedule_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub model_or_runtime: String,
    pub failed_check: String,
    pub root_cause: String,
}

pub(crate) fn ensure_office_eval_tables(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS office_employee_runs (
            id TEXT PRIMARY KEY,
            schedule_id TEXT NOT NULL,
            status TEXT NOT NULL,
            steps_completed INTEGER NOT NULL DEFAULT 0,
            steps_total INTEGER NOT NULL DEFAULT 0,
            tool_calls INTEGER NOT NULL DEFAULT 0,
            tool_errors INTEGER NOT NULL DEFAULT 0,
            approvals_asked INTEGER NOT NULL DEFAULT 0,
            approvals_rejected INTEGER NOT NULL DEFAULT 0,
            policy_denials INTEGER NOT NULL DEFAULT 0,
            cost_micros INTEGER NOT NULL DEFAULT 0,
            latency_ms INTEGER NOT NULL DEFAULT 0,
            decision_latency_ms INTEGER,
            reverted INTEGER NOT NULL DEFAULT 0,
            failure_summary TEXT,
            finished_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_office_emp_runs_sched
            ON office_employee_runs (schedule_id, finished_at DESC);
         CREATE TABLE IF NOT EXISTS office_employee_proposals (
            id TEXT PRIMARY KEY,
            schedule_id TEXT NOT NULL,
            diagnosis TEXT NOT NULL,
            proposed_prompt TEXT NOT NULL,
            proposed_subtasks_json TEXT NOT NULL DEFAULT '[]',
            previous_prompt TEXT NOT NULL,
            previous_subtasks_json TEXT NOT NULL DEFAULT '[]',
            status TEXT NOT NULL DEFAULT 'pending',
            used_ai INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_office_emp_proposals_sched
            ON office_employee_proposals (schedule_id, created_at DESC);
         CREATE TABLE IF NOT EXISTS office_impossible_entries (
            id TEXT PRIMARY KEY,
            schedule_id TEXT,
            title TEXT NOT NULL,
            prompt TEXT NOT NULL,
            model_or_runtime TEXT NOT NULL,
            failed_check TEXT NOT NULL,
            root_cause TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'open',
            attempts INTEGER NOT NULL DEFAULT 1,
            last_tried_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_office_impossible_status
            ON office_impossible_entries (status, last_tried_at DESC);",
    )?;
    Ok(())
}

/// Pure aggregation of employee run metrics and Validated Production signals.
pub fn compute_employee_eval_summary(
    runs: &[EmployeeRunRecordWire],
    proposals: &[EmployeeImprovementProposalWire],
    kill_date: Option<DateTime<Utc>>,
    target_success_rate_pct: Option<u8>,
    now: DateTime<Utc>,
) -> EmployeeEvalSummaryWire {
    let total_runs = runs.len() as u32;
    let completed_runs =
        runs.iter().filter(|r| r.status == "completed" || r.status == "awaiting_review").count() as u32;
    let failed_runs = runs.iter().filter(|r| r.status == "failed").count() as u32;
    let success_rate_pct = if total_runs == 0 {
        0
    } else {
        ((completed_runs as f64 * 100.0) / total_runs as f64).round().clamp(0.0, 100.0) as u8
    };
    let avg_cost_micros =
        if total_runs == 0 { 0 } else { runs.iter().map(|r| r.cost_micros).sum::<u64>() / total_runs as u64 };
    let avg_latency_ms =
        if total_runs == 0 { 0 } else { runs.iter().map(|r| r.latency_ms).sum::<i64>() / total_runs as i64 };

    // Runs are expected newest-first.
    let mut consecutive_failures = 0u32;
    for r in runs {
        if r.status == "failed" || r.reverted {
            consecutive_failures += 1;
        } else {
            break;
        }
    }

    // Slop meter: share of runs reverted/rejected or proposals rolled back.
    let reverted_runs = runs.iter().filter(|r| r.reverted || r.approvals_rejected > 0).count();
    let rolled_back_proposals = proposals.iter().filter(|p| p.status == "rolled_back").count();
    let applied_or_rolled = proposals.iter().filter(|p| matches!(p.status.as_str(), "applied" | "rolled_back")).count();
    let denom = runs.len() + applied_or_rolled;
    let revert_rate_pct = if denom == 0 {
        0
    } else {
        (((reverted_runs + rolled_back_proposals) as f64 * 100.0) / denom as f64).round().clamp(0.0, 100.0) as u8
    };

    let decision_samples: Vec<i64> = runs.iter().filter_map(|r| r.decision_latency_ms).collect();
    let mean_decision_latency_ms =
        (!decision_samples.is_empty()).then(|| decision_samples.iter().sum::<i64>() / decision_samples.len() as i64);

    let target = target_success_rate_pct.unwrap_or(70);
    let kill_date_overdue = kill_date.is_some_and(|kd| now >= kd && (total_runs == 0 || success_rate_pct < target));
    let needs_improvement =
        (total_runs >= 2 && success_rate_pct < target) || consecutive_failures >= 2 || revert_rate_pct >= 25;

    EmployeeEvalSummaryWire {
        total_runs,
        completed_runs,
        failed_runs,
        success_rate_pct,
        avg_cost_micros,
        avg_latency_ms,
        consecutive_failures,
        revert_rate_pct,
        mean_decision_latency_ms,
        kill_date_overdue,
        needs_improvement,
    }
}

fn row_to_run(r: &Row<'_>) -> Result<EmployeeRunRecordWire> {
    Ok(EmployeeRunRecordWire {
        id: r.get(0)?,
        schedule_id: r.get(1)?,
        status: r.get(2)?,
        steps_completed: r.get::<_, i64>(3)?.max(0) as u32,
        steps_total: r.get::<_, i64>(4)?.max(0) as u32,
        tool_calls: r.get::<_, i64>(5)?.max(0) as u32,
        tool_errors: r.get::<_, i64>(6)?.max(0) as u32,
        approvals_asked: r.get::<_, i64>(7)?.max(0) as u32,
        approvals_rejected: r.get::<_, i64>(8)?.max(0) as u32,
        policy_denials: r.get::<_, i64>(9)?.max(0) as u32,
        cost_micros: r.get::<_, i64>(10)?.max(0) as u64,
        latency_ms: r.get(11)?,
        decision_latency_ms: r.get(12)?,
        reverted: r.get::<_, i64>(13)? != 0,
        failure_summary: r.get(14)?,
        finished_at: parse_utc(r.get(15)?, 15)?,
    })
}

fn row_to_proposal(r: &Row<'_>) -> Result<EmployeeImprovementProposalWire> {
    let prop_sub_raw: String = r.get(4)?;
    let prev_sub_raw: String = r.get(6)?;
    let proposed_subtasks =
        serde_json::from_str(&prop_sub_raw).map_err(|e| Error::FromSqlConversionFailure(4, Type::Text, Box::new(e)))?;
    let previous_subtasks =
        serde_json::from_str(&prev_sub_raw).map_err(|e| Error::FromSqlConversionFailure(6, Type::Text, Box::new(e)))?;
    Ok(EmployeeImprovementProposalWire {
        id: r.get(0)?,
        schedule_id: r.get(1)?,
        diagnosis: r.get(2)?,
        proposed_prompt: r.get(3)?,
        proposed_subtasks,
        previous_prompt: r.get(5)?,
        previous_subtasks,
        status: r.get(7)?,
        used_ai: r.get::<_, i64>(8)? != 0,
        created_at: parse_utc(r.get(9)?, 9)?,
    })
}

fn row_to_impossible(r: &Row<'_>) -> Result<ImpossibleEntryWire> {
    Ok(ImpossibleEntryWire {
        id: r.get(0)?,
        schedule_id: r.get(1)?,
        title: r.get(2)?,
        prompt: r.get(3)?,
        model_or_runtime: r.get(4)?,
        failed_check: r.get(5)?,
        root_cause: r.get(6)?,
        status: r.get(7)?,
        attempts: r.get::<_, i64>(8)?.max(1) as u32,
        last_tried_at: parse_utc(r.get(9)?, 9)?,
    })
}

impl Store {
    pub fn record_employee_run(&self, input: EmployeeRunInput) -> Result<EmployeeRunRecordWire> {
        let id = format!("run-{}", Uuid::now_v7());
        let finished = now_utc();
        self.conn.execute(
            "INSERT INTO office_employee_runs (
                id, schedule_id, status, steps_completed, steps_total,
                tool_calls, tool_errors, approvals_asked, approvals_rejected,
                policy_denials, cost_micros, latency_ms, decision_latency_ms,
                reverted, failure_summary, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                id,
                input.schedule_id,
                input.status,
                input.steps_completed as i64,
                input.steps_total as i64,
                input.tool_calls as i64,
                input.tool_errors as i64,
                input.approvals_asked as i64,
                input.approvals_rejected as i64,
                input.policy_denials as i64,
                input.cost_micros as i64,
                input.latency_ms,
                input.decision_latency_ms,
                input.reverted as i64,
                input.failure_summary,
                format_utc(finished),
            ],
        )?;
        self.conn.query_row(
            "SELECT id, schedule_id, status, steps_completed, steps_total, tool_calls, tool_errors,
                    approvals_asked, approvals_rejected, policy_denials, cost_micros, latency_ms,
                    decision_latency_ms, reverted, failure_summary, finished_at
             FROM office_employee_runs WHERE id = ?1",
            [&id],
            row_to_run,
        )
    }

    pub fn list_employee_runs(&self, schedule_id: &str, limit: usize) -> Result<Vec<EmployeeRunRecordWire>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schedule_id, status, steps_completed, steps_total, tool_calls, tool_errors,
                    approvals_asked, approvals_rejected, policy_denials, cost_micros, latency_ms,
                    decision_latency_ms, reverted, failure_summary, finished_at
             FROM office_employee_runs
             WHERE schedule_id = ?1
             ORDER BY finished_at DESC
             LIMIT ?2",
        )?;
        stmt.query_map(params![schedule_id, limit as i64], row_to_run)?.collect()
    }

    pub fn insert_employee_proposal(&self, input: EmployeeProposalInput) -> Result<EmployeeImprovementProposalWire> {
        let id = format!("prop-{}", Uuid::now_v7());
        let created = now_utc();
        let prop_sub = serde_json::to_string(&input.proposed_subtasks).map_err(|e| invalid_input(e.to_string()))?;
        let prev_sub = serde_json::to_string(&input.previous_subtasks).map_err(|e| invalid_input(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO office_employee_proposals (
                id, schedule_id, diagnosis, proposed_prompt, proposed_subtasks_json,
                previous_prompt, previous_subtasks_json, status, used_ai, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9)",
            params![
                id,
                input.schedule_id,
                input.diagnosis,
                input.proposed_prompt,
                prop_sub,
                input.previous_prompt,
                prev_sub,
                input.used_ai as i64,
                format_utc(created),
            ],
        )?;
        self.get_employee_proposal(&id)?.ok_or_else(|| invalid_input("inserted proposal missing"))
    }

    pub fn get_employee_proposal(&self, proposal_id: &str) -> Result<Option<EmployeeImprovementProposalWire>> {
        self.conn
            .query_row(
                "SELECT id, schedule_id, diagnosis, proposed_prompt, proposed_subtasks_json,
                        previous_prompt, previous_subtasks_json, status, used_ai, created_at
                 FROM office_employee_proposals WHERE id = ?1",
                [proposal_id],
                row_to_proposal,
            )
            .optional()
    }

    pub fn list_employee_proposals(
        &self,
        schedule_id: &str,
        limit: usize,
    ) -> Result<Vec<EmployeeImprovementProposalWire>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schedule_id, diagnosis, proposed_prompt, proposed_subtasks_json,
                    previous_prompt, previous_subtasks_json, status, used_ai, created_at
             FROM office_employee_proposals
             WHERE schedule_id = ?1
             ORDER BY created_at DESC
             LIMIT ?2",
        )?;
        stmt.query_map(params![schedule_id, limit as i64], row_to_proposal)?.collect()
    }

    /// Atomically applies a `pending` improvement proposal to `office_schedules`.
    pub fn apply_employee_proposal(&mut self, proposal_id: &str) -> Result<EmployeeImprovementProposalWire> {
        let tx = self.conn.transaction()?;
        let prop = tx
            .query_row(
                "SELECT id, schedule_id, diagnosis, proposed_prompt, proposed_subtasks_json,
                        previous_prompt, previous_subtasks_json, status, used_ai, created_at
                 FROM office_employee_proposals WHERE id = ?1",
                [proposal_id],
                row_to_proposal,
            )
            .optional()?
            .ok_or_else(|| invalid_input(format!("proposal not found: {proposal_id}")))?;
        if prop.status != "pending" {
            return Err(invalid_input(format!("proposal `{proposal_id}` is `{}` (not pending)", prop.status)));
        }
        let subtasks_json = serde_json::to_string(&prop.proposed_subtasks).map_err(|e| invalid_input(e.to_string()))?;
        let now = format_utc(now_utc());
        let updated = tx.execute(
            "UPDATE office_schedules SET prompt = ?1, subtasks_json = ?2, updated_at = ?3 WHERE id = ?4",
            params![prop.proposed_prompt, subtasks_json, now, prop.schedule_id],
        )?;
        if updated == 0 {
            return Err(invalid_input(format!("office schedule not found: {}", prop.schedule_id)));
        }
        tx.execute("UPDATE office_employee_proposals SET status = 'applied' WHERE id = ?1", [proposal_id])?;
        tx.commit()?;
        self.get_employee_proposal(proposal_id)?.ok_or_else(|| invalid_input("applied proposal missing"))
    }

    /// Atomically rolls back an `applied` revision to its `previous_prompt` and `previous_subtasks`.
    pub fn rollback_employee_revision(&mut self, proposal_id: &str) -> Result<EmployeeImprovementProposalWire> {
        let tx = self.conn.transaction()?;
        let prop = tx
            .query_row(
                "SELECT id, schedule_id, diagnosis, proposed_prompt, proposed_subtasks_json,
                        previous_prompt, previous_subtasks_json, status, used_ai, created_at
                 FROM office_employee_proposals WHERE id = ?1",
                [proposal_id],
                row_to_proposal,
            )
            .optional()?
            .ok_or_else(|| invalid_input(format!("proposal not found: {proposal_id}")))?;
        if prop.status != "applied" {
            return Err(invalid_input(format!("proposal `{proposal_id}` is `{}` (not applied)", prop.status)));
        }
        let prev_json = serde_json::to_string(&prop.previous_subtasks).map_err(|e| invalid_input(e.to_string()))?;
        let now = format_utc(now_utc());
        tx.execute(
            "UPDATE office_schedules SET prompt = ?1, subtasks_json = ?2, updated_at = ?3 WHERE id = ?4",
            params![prop.previous_prompt, prev_json, now, prop.schedule_id],
        )?;
        tx.execute("UPDATE office_employee_proposals SET status = 'rolled_back' WHERE id = ?1", [proposal_id])?;
        tx.commit()?;
        self.get_employee_proposal(proposal_id)?.ok_or_else(|| invalid_input("rolled back proposal missing"))
    }

    pub fn dismiss_employee_proposal(&self, proposal_id: &str) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE office_employee_proposals SET status = 'dismissed' WHERE id = ?1 AND status = 'pending'",
            [proposal_id],
        )?;
        Ok(n > 0)
    }

    pub fn retire_experimental_employee(&self, schedule_id: &str) -> Result<bool> {
        let now = format_utc(now_utc());
        let n = self.conn.execute(
            "UPDATE office_schedules SET enabled = 0, next_run_at = NULL, last_status = 'retired', updated_at = ?1 WHERE id = ?2",
            params![now, schedule_id],
        )?;
        Ok(n > 0)
    }

    pub fn employee_eval_summary(
        &self,
        schedule_id: &str,
        kill_date: Option<DateTime<Utc>>,
        target_success_rate_pct: Option<u8>,
    ) -> Result<EmployeeEvalSummaryWire> {
        let runs = self.list_employee_runs(schedule_id, 50)?;
        let proposals = self.list_employee_proposals(schedule_id, 20)?;
        Ok(compute_employee_eval_summary(&runs, &proposals, kill_date, target_success_rate_pct, now_utc()))
    }

    pub fn record_impossible_entry(&self, input: ImpossibleEntryInput) -> Result<ImpossibleEntryWire> {
        let id = format!("IMP-{}", &Uuid::now_v7().simple().to_string()[..8]);
        let now = now_utc();
        self.conn.execute(
            "INSERT INTO office_impossible_entries (
                id, schedule_id, title, prompt, model_or_runtime, failed_check, root_cause, status, attempts, last_tried_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', 1, ?8)",
            params![
                id,
                input.schedule_id,
                input.title.trim(),
                input.prompt.trim(),
                input.model_or_runtime.trim(),
                input.failed_check.trim(),
                input.root_cause.trim(),
                format_utc(now),
            ],
        )?;
        self.get_impossible_entry(&id)?.ok_or_else(|| invalid_input("inserted impossible entry missing"))
    }

    pub fn get_impossible_entry(&self, entry_id: &str) -> Result<Option<ImpossibleEntryWire>> {
        self.conn
            .query_row(
                "SELECT id, schedule_id, title, prompt, model_or_runtime, failed_check, root_cause, status, attempts, last_tried_at
                 FROM office_impossible_entries WHERE id = ?1",
                [entry_id],
                row_to_impossible,
            )
            .optional()
    }

    pub fn list_impossible_entries(&self) -> Result<Vec<ImpossibleEntryWire>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schedule_id, title, prompt, model_or_runtime, failed_check, root_cause, status, attempts, last_tried_at
             FROM office_impossible_entries
             ORDER BY status ASC, last_tried_at DESC",
        )?;
        stmt.query_map([], row_to_impossible)?.collect()
    }

    pub fn bump_impossible_entry_attempt(
        &self,
        entry_id: &str,
        model_or_runtime: &str,
    ) -> Result<Option<ImpossibleEntryWire>> {
        let now = format_utc(now_utc());
        let n = self.conn.execute(
            "UPDATE office_impossible_entries
             SET attempts = attempts + 1, model_or_runtime = ?1, last_tried_at = ?2
             WHERE id = ?3",
            params![model_or_runtime, now, entry_id],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_impossible_entry(entry_id)
    }

    pub fn render_impossible_markdown(&self) -> Result<String> {
        let entries = self.list_impossible_entries()?;
        let mut out = String::from(
            "# IMPOSSIBLE.md — Capability Frontier & Re-run Log\n\n\
             > Exported from PAO SQLite (`office_impossible_entries`).\n\n",
        );
        for (heading, want) in [("## Open Frontier Entries", "open"), ("## Solved Entries", "solved")] {
            out.push_str(heading);
            out.push_str("\n\n");
            let filtered: Vec<&ImpossibleEntryWire> = entries.iter().filter(|e| e.status == want).collect();
            if filtered.is_empty() {
                out.push_str("*(None)*\n\n");
                continue;
            }
            for e in filtered {
                out.push_str(&format!(
                    "### {} — {}\n- **Root Cause**: `{}`\n- **Model / Runtime**: `{}`\n- **Attempts**: {}\n- **Failed Check**: {}\n- **Prompt**: {}\n- **Last Tried**: {}\n\n",
                    e.id, e.title, e.root_cause, e.model_or_runtime, e.attempts, e.failed_check, e.prompt, e.last_tried_at.to_rfc3339()
                ));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OfficeScheduleInput;

    #[test]
    fn employee_eval_runs_proposals_rollback_and_impossible_entries_round_trip() {
        let mut store = Store::open_in_memory().unwrap();
        store.ensure_default_office_rooms(&[]).unwrap();
        let sched = store
            .save_office_schedule(
                &OfficeScheduleInput {
                    schedule_id: None,
                    room_id: "dev-room".into(),
                    name: "테스트 직원".into(),
                    prompt: "기존 프롬프트".into(),
                    representative_skill: None,
                    cron_expr: "0 9 * * *".into(),
                    enabled: true,
                    avatar_key: None,
                    subtasks: vec![],
                    favorite: Some(true),
                },
                now_utc(),
            )
            .unwrap();

        store
            .record_employee_run(EmployeeRunInput {
                schedule_id: sched.id.clone(),
                status: "failed".into(),
                steps_completed: 1,
                steps_total: 3,
                tool_calls: 4,
                tool_errors: 2,
                approvals_asked: 1,
                approvals_rejected: 1,
                policy_denials: 0,
                cost_micros: 12_000,
                latency_ms: 8_000,
                decision_latency_ms: Some(15_000),
                reverted: false,
                failure_summary: Some("step 2 timeout".into()),
            })
            .unwrap();
        store
            .record_employee_run(EmployeeRunInput {
                schedule_id: sched.id.clone(),
                status: "failed".into(),
                steps_completed: 0,
                steps_total: 3,
                tool_calls: 2,
                tool_errors: 1,
                approvals_asked: 0,
                approvals_rejected: 0,
                policy_denials: 1,
                cost_micros: 8_000,
                latency_ms: 4_000,
                decision_latency_ms: Some(5_000),
                reverted: true,
                failure_summary: Some("policy denied".into()),
            })
            .unwrap();

        let summary = store.employee_eval_summary(&sched.id, None, Some(70)).unwrap();
        assert_eq!(summary.total_runs, 2);
        assert_eq!(summary.failed_runs, 2);
        assert_eq!(summary.consecutive_failures, 2);
        assert_eq!(summary.revert_rate_pct, 100);
        assert_eq!(summary.mean_decision_latency_ms, Some(10_000));
        assert!(summary.needs_improvement);

        let prop = store
            .insert_employee_proposal(EmployeeProposalInput {
                schedule_id: sched.id.clone(),
                diagnosis: "2회 연속 실패".into(),
                proposed_prompt: "개선된 프롬프트".into(),
                proposed_subtasks: vec![],
                previous_prompt: "기존 프롬프트".into(),
                previous_subtasks: vec![],
                used_ai: false,
            })
            .unwrap();
        let applied = store.apply_employee_proposal(&prop.id).unwrap();
        assert_eq!(applied.status, "applied");
        assert_eq!(store.get_office_schedule(&sched.id).unwrap().unwrap().prompt, "개선된 프롬프트");

        let rolled = store.rollback_employee_revision(&prop.id).unwrap();
        assert_eq!(rolled.status, "rolled_back");
        assert_eq!(store.get_office_schedule(&sched.id).unwrap().unwrap().prompt, "기존 프롬프트");

        let imp = store
            .record_impossible_entry(ImpossibleEntryInput {
                schedule_id: Some(sched.id.clone()),
                title: "자동 결제 캡차".into(),
                prompt: "결제 완료해줘".into(),
                model_or_runtime: "claude-cli".into(),
                failed_check: "captcha gate".into(),
                root_cause: "env_constraint".into(),
            })
            .unwrap();
        assert_eq!(imp.attempts, 1);
        let bumped = store.bump_impossible_entry_attempt(&imp.id, "codex-cli").unwrap().unwrap();
        assert_eq!(bumped.attempts, 2);
        assert!(store.render_impossible_markdown().unwrap().contains("자동 결제 캡차"));
    }
}
