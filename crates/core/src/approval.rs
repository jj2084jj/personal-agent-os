//! Canonical 1-time approval `action_hash` computation and verification.

use pao_protocol::{ApprovalId, ApprovalRequest, TaskId};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn action_hash(approval_id: ApprovalId, task_id: TaskId, tool: &str, input: &Value) -> String {
    // serde_json objects are key-sorted (no preserve_order), so this is canonical.
    let canonical = json!({ "approval_id": approval_id, "task_id": task_id, "tool": tool, "input": input });
    hex::encode(Sha256::digest(canonical.to_string()))
}

#[derive(Debug, PartialEq)]
pub enum ApprovalError {
    Mismatch,
    Expired,
}

/// Recomputes the hash from the stored request, so a tampered stored hash fails too.
pub fn verify_approval(req: &ApprovalRequest, presented_hash: &str, now_ms: i64) -> Result<(), ApprovalError> {
    let expected = action_hash(req.approval_id, req.task_id, &req.tool, &req.input);
    if expected != req.action_hash || presented_hash != expected {
        return Err(ApprovalError::Mismatch);
    }
    if now_ms > req.expires_at {
        return Err(ApprovalError::Expired);
    }
    Ok(())
}
