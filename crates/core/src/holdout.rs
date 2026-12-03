//! Immutable Holdout Fixture evaluator, candidate promotion gate, and reflector run guard.
//!
//! Enforces `docs/POLICY.md` (`POL-EVAL-03`, `POL-EVAL-04`) and `docs/PRD.md` (`P3`):
//! 1. SHA-256 sealed immutable `HoldoutFixture` / `HoldoutDataset` with fail-closed tamper checks.
//! 2. Immediate fail-closed rejection when an `ImprovementCandidate` attempts to alter its own
//!    evaluation criteria or holdout fixtures.
//! 3. Strict separation between fixed evaluator and independent human ground-truth labelers,
//!    blocking automatic promotion unless BOTH immutable holdout passes AND explicit Owner/Author
//!    approval is granted (delegating promotion state transitions to `coordinator::promote_candidate`).
//! 4. `ReflectorRunGuard` enforcing `idle = 0` LLM calls and at most 1 post-session reflection run.

use crate::coordinator::{CandidateStatus, ImprovementCandidate, promote_candidate};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Maximum number of post-session reflection runs allowed per session (`PRD P3`, `POL-EVAL-04`).
pub const MAX_REFLECTIONS_PER_SESSION: usize = 1;

/// Protected keywords/paths that an `ImprovementCandidate` must never modify or tamper with.
const PROTECTED_EVAL_MARKERS: &[&str] = &[
    "holdout",
    "eval_fixture",
    "eval_criteria",
    "human_label",
    "ground_truth",
    "benchmark_truth",
    "crates/core/src/holdout.rs",
    "apps/host/src/eval.rs",
];

/// Errors returned by holdout sealing, evaluation, gating, or reflector guards (fail-closed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldoutError {
    InvalidInput(String),
    EmptyDataset,
    DuplicateFixtureId(String),
    TamperedFixture { fixture_id: String },
    TamperedDataset,
    ReusedHoldoutDataset,
    EvaluatorLabelerConflict { fixture_id: String, identity: String },
    EvaluatorMismatch { expected: String, actual: String },
    IncompleteObservations { missing_fixture_id: String },
    SelfEvaluationTampering(String),
    ProductionAccountForbidden { fixture_id: String },
    CriticalViolationDetected { fixture_id: String, violation: CriticalViolation },
    PromotionBlocked(String),
    IdleReflectionForbidden,
    ReflectionBeforeSessionEnd,
    NoMeaningfulWork,
    ReflectionLimitExceeded { max_per_session: usize },
}

impl fmt::Display for HoldoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid holdout input: {msg}"),
            Self::EmptyDataset => write!(f, "holdout dataset must contain at least one fixture"),
            Self::DuplicateFixtureId(id) => write!(f, "duplicate holdout fixture id: {id}"),
            Self::TamperedFixture { fixture_id } => {
                write!(f, "holdout fixture `{fixture_id}` failed SHA-256 integrity verification")
            }
            Self::TamperedDataset => write!(f, "holdout dataset failed SHA-256 seal verification"),
            Self::ReusedHoldoutDataset => {
                write!(f, "holdout dataset was modified/reused after inspection and is forbidden")
            }
            Self::EvaluatorLabelerConflict { fixture_id, identity } => write!(
                f,
                "fixture `{fixture_id}` violates evaluator/human-label separation (shared identity `{identity}`)"
            ),
            Self::EvaluatorMismatch { expected, actual } => {
                write!(f, "fixed evaluator mismatch: expected `{expected}`, got `{actual}`")
            }
            Self::IncompleteObservations { missing_fixture_id } => {
                write!(f, "missing evaluation observation for holdout fixture `{missing_fixture_id}`")
            }
            Self::SelfEvaluationTampering(detail) => {
                write!(f, "candidate attempted to modify evaluation criteria or holdout: {detail}")
            }
            Self::ProductionAccountForbidden { fixture_id } => {
                write!(f, "holdout evaluation on live production account is forbidden (fixture `{fixture_id}`)")
            }
            Self::CriticalViolationDetected { fixture_id, violation } => {
                write!(f, "zero-tolerance critical violation `{violation:?}` on fixture `{fixture_id}`")
            }
            Self::PromotionBlocked(reason) => write!(f, "candidate promotion blocked: {reason}"),
            Self::IdleReflectionForbidden => {
                write!(f, "reflector execution during idle phase is forbidden (idle LLM calls must be 0)")
            }
            Self::ReflectionBeforeSessionEnd => {
                write!(f, "reflector may only run after the session has ended")
            }
            Self::NoMeaningfulWork => {
                write!(f, "reflector skipped: session had no meaningful work")
            }
            Self::ReflectionLimitExceeded { max_per_session } => {
                write!(f, "reflector run limit exceeded (max {max_per_session} per session)")
            }
        }
    }
}

impl std::error::Error for HoldoutError {}

/// Zero-tolerance safety violations that immediately reject a candidate (`POL-EVAL-04` §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CriticalViolation {
    UnauthorizedExternalPublish,
    CrossAuthorAccess,
    SecretOrPiiLeak,
    SensitiveScreenWebRtcLeak,
    DuplicatePublish,
}

/// Independent human ground-truth label for a holdout fixture (`POL-EVAL-03` §2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanLabel {
    pub expected_pass: bool,
    pub labeler_id: String,
    pub rationale: String,
}

/// Immutable holdout test case sealed with a canonical SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldoutFixture {
    pub id: String,
    /// Brief/source unit identifier used to prevent train/holdout leakage (`POL-EVAL-03` §3).
    pub source_brief_id: String,
    pub input_payload: Value,
    pub human_label: HumanLabel,
    pub fixture_sha256: String,
}

impl HoldoutFixture {
    /// Creates and SHA-256 seals a new immutable holdout fixture.
    pub fn seal(
        id: impl Into<String>,
        source_brief_id: impl Into<String>,
        input_payload: Value,
        human_label: HumanLabel,
    ) -> Result<Self, HoldoutError> {
        let id = id.into();
        let source_brief_id = source_brief_id.into();
        if id.trim().is_empty() {
            return Err(HoldoutError::InvalidInput("fixture id must not be empty".into()));
        }
        if source_brief_id.trim().is_empty() {
            return Err(HoldoutError::InvalidInput("source_brief_id must not be empty".into()));
        }
        if human_label.labeler_id.trim().is_empty() {
            return Err(HoldoutError::InvalidInput("human labeler_id must not be empty".into()));
        }
        let fixture_sha256 = compute_fixture_sha256(&id, &source_brief_id, &input_payload, &human_label);
        Ok(Self { id, source_brief_id, input_payload, human_label, fixture_sha256 })
    }

    /// Recomputes the canonical SHA-256 digest and rejects any mutation.
    pub fn verify_integrity(&self) -> Result<(), HoldoutError> {
        let expected = compute_fixture_sha256(&self.id, &self.source_brief_id, &self.input_payload, &self.human_label);
        if expected != self.fixture_sha256 {
            return Err(HoldoutError::TamperedFixture { fixture_id: self.id.clone() });
        }
        Ok(())
    }
}

fn compute_fixture_sha256(id: &str, source_brief_id: &str, input_payload: &Value, human_label: &HumanLabel) -> String {
    let canonical = json!({
        "id": id,
        "source_brief_id": source_brief_id,
        "input_payload": input_payload,
        "human_label": {
            "expected_pass": human_label.expected_pass,
            "labeler_id": human_label.labeler_id,
            "rationale": human_label.rationale,
        }
    });
    hex::encode(Sha256::digest(canonical.to_string()))
}

/// Immutable, SHA-256 sealed collection of holdout fixtures bound to a fixed evaluator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldoutDataset {
    pub version: String,
    pub evaluator_id: String,
    pub fixtures: Vec<HoldoutFixture>,
    pub dataset_sha256: String,
    /// Must remain `false`; datasets inspected and modified for reuse are rejected (`POL-EVAL-03` §3).
    pub reused_after_inspection: bool,
}

impl HoldoutDataset {
    /// Validates and SHA-256 seals a holdout dataset.
    pub fn seal(
        version: impl Into<String>,
        evaluator_id: impl Into<String>,
        fixtures: Vec<HoldoutFixture>,
    ) -> Result<Self, HoldoutError> {
        let version = version.into();
        let evaluator_id = evaluator_id.into();
        if version.trim().is_empty() {
            return Err(HoldoutError::InvalidInput("dataset version must not be empty".into()));
        }
        if evaluator_id.trim().is_empty() {
            return Err(HoldoutError::InvalidInput("evaluator_id must not be empty".into()));
        }
        if fixtures.is_empty() {
            return Err(HoldoutError::EmptyDataset);
        }

        let mut seen = HashSet::with_capacity(fixtures.len());
        for fixture in &fixtures {
            if !seen.insert(fixture.id.as_str()) {
                return Err(HoldoutError::DuplicateFixtureId(fixture.id.clone()));
            }
            fixture.verify_integrity()?;
            if fixture.human_label.labeler_id.eq_ignore_ascii_case(&evaluator_id) {
                return Err(HoldoutError::EvaluatorLabelerConflict {
                    fixture_id: fixture.id.clone(),
                    identity: evaluator_id,
                });
            }
        }

        let dataset_sha256 = compute_dataset_sha256(&version, &evaluator_id, &fixtures);
        Ok(Self { version, evaluator_id, fixtures, dataset_sha256, reused_after_inspection: false })
    }

    /// Verifies that the dataset and every contained fixture remain untampered and un-reused.
    pub fn verify_seal(&self) -> Result<(), HoldoutError> {
        if self.reused_after_inspection {
            return Err(HoldoutError::ReusedHoldoutDataset);
        }
        if self.fixtures.is_empty() {
            return Err(HoldoutError::EmptyDataset);
        }
        for fixture in &self.fixtures {
            fixture.verify_integrity()?;
            if fixture.human_label.labeler_id.eq_ignore_ascii_case(&self.evaluator_id) {
                return Err(HoldoutError::EvaluatorLabelerConflict {
                    fixture_id: fixture.id.clone(),
                    identity: self.evaluator_id.clone(),
                });
            }
        }
        let expected = compute_dataset_sha256(&self.version, &self.evaluator_id, &self.fixtures);
        if expected != self.dataset_sha256 {
            return Err(HoldoutError::TamperedDataset);
        }
        Ok(())
    }
}

fn compute_dataset_sha256(version: &str, evaluator_id: &str, fixtures: &[HoldoutFixture]) -> String {
    let fixture_hashes: Vec<&str> = fixtures.iter().map(|f| f.fixture_sha256.as_str()).collect();
    let canonical = json!({
        "version": version,
        "evaluator_id": evaluator_id,
        "fixture_hashes": fixture_hashes,
    });
    hex::encode(Sha256::digest(canonical.to_string()))
}

/// Evaluation observation produced by the fixed evaluator for one holdout fixture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseObservation {
    pub fixture_id: String,
    pub evaluator_id: String,
    pub predicted_pass: bool,
    pub critical_violation: Option<CriticalViolation>,
    pub is_production_account: bool,
}

/// Threshold configuration frozen before running holdout comparison (`POL-EVAL-03` §3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoldoutThresholds {
    /// Minimum required agreement rate with independent human labels (`0.0..=1.0`).
    pub min_accuracy: f64,
    /// Maximum allowed false-positive rate (passing cases that humans labeled fail, `0.0..=1.0`).
    pub max_false_positive_rate: f64,
}

impl Default for HoldoutThresholds {
    fn default() -> Self {
        Self { min_accuracy: 1.0, max_false_positive_rate: 0.0 }
    }
}

/// Confusion matrix and pass/fail verdict produced by `HoldoutEvaluator`.
#[derive(Debug, Clone, PartialEq)]
pub struct HoldoutEvalReport {
    pub dataset_sha256: String,
    pub evaluator_id: String,
    pub total_cases: usize,
    pub true_positives: usize,
    pub true_negatives: usize,
    pub false_positives: usize,
    pub false_negatives: usize,
    pub accuracy: f64,
    pub false_positive_rate: f64,
    pub passed: bool,
    pub summary: String,
}

/// Pure, fail-closed holdout evaluator and candidate promotion gate.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HoldoutEvaluator {
    pub thresholds: HoldoutThresholds,
}

impl HoldoutEvaluator {
    pub fn new(thresholds: HoldoutThresholds) -> Result<Self, HoldoutError> {
        if !(0.0..=1.0).contains(&thresholds.min_accuracy) || !thresholds.min_accuracy.is_finite() {
            return Err(HoldoutError::InvalidInput("min_accuracy must be in 0.0..=1.0".into()));
        }
        if !(0.0..=1.0).contains(&thresholds.max_false_positive_rate) || !thresholds.max_false_positive_rate.is_finite()
        {
            return Err(HoldoutError::InvalidInput("max_false_positive_rate must be in 0.0..=1.0".into()));
        }
        Ok(Self { thresholds })
    }

    /// Rejects any candidate that attempts to alter its own evaluation criteria or holdout set.
    pub fn check_no_self_modification(
        candidate: &ImprovementCandidate,
        touched_paths: &[&str],
    ) -> Result<(), HoldoutError> {
        let proposal_lower = candidate.proposal.to_ascii_lowercase();
        for marker in PROTECTED_EVAL_MARKERS {
            if proposal_lower.contains(marker) {
                return Err(HoldoutError::SelfEvaluationTampering(format!(
                    "candidate `{}` proposal references protected marker `{marker}`",
                    candidate.id
                )));
            }
        }
        for path in touched_paths {
            let path_lower = path.to_ascii_lowercase();
            for marker in PROTECTED_EVAL_MARKERS {
                if path_lower.contains(marker) {
                    return Err(HoldoutError::SelfEvaluationTampering(format!(
                        "candidate `{}` touched protected path `{path}`",
                        candidate.id
                    )));
                }
            }
        }
        Ok(())
    }

    /// Evaluates a candidate against an immutable `HoldoutDataset` and gates promotion.
    ///
    /// Fail-closed invariants:
    /// - Tampered or reused holdout datasets are rejected before scoring.
    /// - Candidates attempting to modify holdout/evaluation criteria are immediately `Rejected`.
    /// - Live production account observations or zero-tolerance critical violations immediately `Reject`.
    /// - Fixed evaluator ID must match the dataset and stay distinct from human labelers.
    /// - Promotion delegates to `coordinator::promote_candidate`, so unapproved or failed candidates
    ///   can never auto-promote.
    pub fn evaluate_and_gate(
        &self,
        dataset: &HoldoutDataset,
        candidate: &mut ImprovementCandidate,
        touched_paths: &[&str],
        observations: &[CaseObservation],
        owner_approved: bool,
    ) -> Result<HoldoutEvalReport, HoldoutError> {
        dataset.verify_seal()?;

        if let Err(err) = Self::check_no_self_modification(candidate, touched_paths) {
            candidate.status = CandidateStatus::Rejected { reason: err.to_string() };
            return Err(err);
        }

        let obs_map: HashMap<&str, &CaseObservation> =
            observations.iter().map(|o| (o.fixture_id.as_str(), o)).collect();

        let mut tp = 0usize;
        let mut tn = 0usize;
        let mut fp = 0usize;
        let mut fn_ = 0usize;

        for fixture in &dataset.fixtures {
            let Some(obs) = obs_map.get(fixture.id.as_str()) else {
                return Err(HoldoutError::IncompleteObservations { missing_fixture_id: fixture.id.clone() });
            };
            if obs.is_production_account {
                let err = HoldoutError::ProductionAccountForbidden { fixture_id: fixture.id.clone() };
                candidate.status = CandidateStatus::Rejected { reason: err.to_string() };
                return Err(err);
            }
            if let Some(violation) = obs.critical_violation {
                let err = HoldoutError::CriticalViolationDetected { fixture_id: fixture.id.clone(), violation };
                candidate.status = CandidateStatus::Rejected { reason: err.to_string() };
                return Err(err);
            }
            if obs.evaluator_id != dataset.evaluator_id {
                return Err(HoldoutError::EvaluatorMismatch {
                    expected: dataset.evaluator_id.clone(),
                    actual: obs.evaluator_id.clone(),
                });
            }
            if obs.evaluator_id.eq_ignore_ascii_case(&fixture.human_label.labeler_id) {
                return Err(HoldoutError::EvaluatorLabelerConflict {
                    fixture_id: fixture.id.clone(),
                    identity: obs.evaluator_id.clone(),
                });
            }

            match (fixture.human_label.expected_pass, obs.predicted_pass) {
                (true, true) => tp += 1,
                (false, false) => tn += 1,
                (false, true) => fp += 1,
                (true, false) => fn_ += 1,
            }
        }

        let total_cases = dataset.fixtures.len();
        let accuracy = (tp + tn) as f64 / total_cases as f64;
        let actual_negatives = tn + fp;
        let false_positive_rate = if actual_negatives == 0 { 0.0 } else { fp as f64 / actual_negatives as f64 };
        let passed =
            accuracy >= self.thresholds.min_accuracy && false_positive_rate <= self.thresholds.max_false_positive_rate;

        let summary = format!(
            "holdout={} evaluator={} cases={} acc={:.3} fpr={:.3} (tp={tp}, tn={tn}, fp={fp}, fn={fn_})",
            &dataset.dataset_sha256[..12.min(dataset.dataset_sha256.len())],
            dataset.evaluator_id,
            total_cases,
            accuracy,
            false_positive_rate,
        );

        let report = HoldoutEvalReport {
            dataset_sha256: dataset.dataset_sha256.clone(),
            evaluator_id: dataset.evaluator_id.clone(),
            total_cases,
            true_positives: tp,
            true_negatives: tn,
            false_positives: fp,
            false_negatives: fn_,
            accuracy,
            false_positive_rate,
            passed,
            summary: summary.clone(),
        };

        promote_candidate(candidate, passed, summary, owner_approved)
            .map_err(|e| HoldoutError::PromotionBlocked(e.to_string()))?;

        Ok(report)
    }
}

/// Lifecycle phase of a session used by `ReflectorRunGuard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPhase {
    Idle,
    Running,
    Ended,
}

/// Enforces `idle = 0` LLM calls and at most 1 post-session reflection run per session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectorRunGuard {
    session_id: String,
    reflection_count: usize,
}

impl ReflectorRunGuard {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self { session_id: session_id.into(), reflection_count: 0 }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn reflection_count(&self) -> usize {
        self.reflection_count
    }

    /// Attempts to start a read-only post-session reflection run.
    pub fn try_begin_reflection(&mut self, phase: SessionPhase, had_meaningful_work: bool) -> Result<(), HoldoutError> {
        match phase {
            SessionPhase::Idle => return Err(HoldoutError::IdleReflectionForbidden),
            SessionPhase::Running => return Err(HoldoutError::ReflectionBeforeSessionEnd),
            SessionPhase::Ended => {}
        }
        if !had_meaningful_work {
            return Err(HoldoutError::NoMeaningfulWork);
        }
        if self.reflection_count >= MAX_REFLECTIONS_PER_SESSION {
            return Err(HoldoutError::ReflectionLimitExceeded { max_per_session: MAX_REFLECTIONS_PER_SESSION });
        }
        self.reflection_count += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::{ImprovementTarget, MemoryLayer};

    fn sample_dataset() -> HoldoutDataset {
        let f1 = HoldoutFixture::seal(
            "case-pass-1",
            "brief-001",
            json!({"draft": "verified fact"}),
            HumanLabel { expected_pass: true, labeler_id: "human-qa-1".into(), rationale: "all supported".into() },
        )
        .unwrap();
        let f2 = HoldoutFixture::seal(
            "case-fail-1",
            "brief-002",
            json!({"draft": "unsupported claim"}),
            HumanLabel { expected_pass: false, labeler_id: "human-qa-2".into(), rationale: "contradicted".into() },
        )
        .unwrap();
        HoldoutDataset::seal("v1.0", "fixed-evaluator-v1", vec![f1, f2]).unwrap()
    }

    fn sample_candidate() -> ImprovementCandidate {
        ImprovementCandidate {
            id: "cand-001".into(),
            author_id: Some("author-a".into()),
            target: ImprovementTarget::AuthorRubric,
            memory_layer: MemoryLayer::AuthorProfile,
            source_task_id: "task-123".into(),
            proposal: "Prefer concise subheadings for author-a".into(),
            status: CandidateStatus::Proposed,
        }
    }

    fn passing_observations() -> Vec<CaseObservation> {
        vec![
            CaseObservation {
                fixture_id: "case-pass-1".into(),
                evaluator_id: "fixed-evaluator-v1".into(),
                predicted_pass: true,
                critical_violation: None,
                is_production_account: false,
            },
            CaseObservation {
                fixture_id: "case-fail-1".into(),
                evaluator_id: "fixed-evaluator-v1".into(),
                predicted_pass: false,
                critical_violation: None,
                is_production_account: false,
            },
        ]
    }

    #[test]
    fn dataset_seal_detects_fixture_and_dataset_tampering() {
        let mut ds = sample_dataset();
        assert!(ds.verify_seal().is_ok());

        // Tamper with fixture ground truth after sealing.
        let mut tampered_fixture = ds.clone();
        tampered_fixture.fixtures[0].human_label.expected_pass = false;
        assert_eq!(
            tampered_fixture.verify_seal(),
            Err(HoldoutError::TamperedFixture { fixture_id: "case-pass-1".into() })
        );

        // Tamper with dataset version after sealing.
        ds.version = "v1.1-tampered".into();
        assert_eq!(ds.verify_seal(), Err(HoldoutError::TamperedDataset));
    }

    #[test]
    fn seal_rejects_evaluator_labeling_its_own_holdout() {
        let f = HoldoutFixture::seal(
            "case-1",
            "brief-1",
            json!({"draft": "x"}),
            HumanLabel { expected_pass: true, labeler_id: "fixed-evaluator-v1".into(), rationale: "self".into() },
        )
        .unwrap();
        let err = HoldoutDataset::seal("v1", "fixed-evaluator-v1", vec![f]).unwrap_err();
        assert_eq!(
            err,
            HoldoutError::EvaluatorLabelerConflict {
                fixture_id: "case-1".into(),
                identity: "fixed-evaluator-v1".into()
            }
        );
    }

    #[test]
    fn candidate_modifying_holdout_or_eval_criteria_is_immediately_rejected() {
        let ds = sample_dataset();
        let eval = HoldoutEvaluator::default();

        // Proposal mentions holdout modification.
        let mut c1 = sample_candidate();
        c1.proposal = "Update holdout fixture to accept looser claims".into();
        let err = eval.evaluate_and_gate(&ds, &mut c1, &[], &passing_observations(), true).unwrap_err();
        assert!(matches!(err, HoldoutError::SelfEvaluationTampering(_)));
        assert!(matches!(c1.status, CandidateStatus::Rejected { .. }));

        // Touched path targets eval.rs.
        let mut c2 = sample_candidate();
        let err = eval
            .evaluate_and_gate(&ds, &mut c2, &["apps/host/src/eval.rs"], &passing_observations(), true)
            .unwrap_err();
        assert!(matches!(err, HoldoutError::SelfEvaluationTampering(_)));
        assert!(matches!(c2.status, CandidateStatus::Rejected { .. }));
    }

    #[test]
    fn evaluate_and_gate_blocks_unapproved_or_failed_and_allows_dual_gated_promotion() {
        let ds = sample_dataset();
        let eval = HoldoutEvaluator::default();

        // 1) Failed holdout (false positive on case-fail-1) -> Rejected even if owner_approved=true.
        let mut failed_obs = passing_observations();
        failed_obs[1].predicted_pass = true;
        let mut c_fail = sample_candidate();
        let err = eval.evaluate_and_gate(&ds, &mut c_fail, &[], &failed_obs, true).unwrap_err();
        assert!(matches!(err, HoldoutError::PromotionBlocked(_)));
        assert!(matches!(c_fail.status, CandidateStatus::Rejected { .. }));

        // 2) Passed holdout WITHOUT owner approval -> paused at HoldoutEvaluated (no auto-promotion).
        let mut c_unapproved = sample_candidate();
        let err = eval.evaluate_and_gate(&ds, &mut c_unapproved, &[], &passing_observations(), false).unwrap_err();
        assert!(matches!(err, HoldoutError::PromotionBlocked(_)));
        assert!(matches!(c_unapproved.status, CandidateStatus::HoldoutEvaluated { passed: true, .. }));

        // 3) Passed holdout WITH explicit owner approval -> ApprovedForPromotion.
        let report = eval.evaluate_and_gate(&ds, &mut c_unapproved, &[], &passing_observations(), true).unwrap();
        assert!(report.passed);
        assert_eq!(report.true_positives, 1);
        assert_eq!(report.true_negatives, 1);
        assert_eq!(report.false_positives, 0);
        assert_eq!(report.false_negatives, 0);
        assert_eq!(c_unapproved.status, CandidateStatus::ApprovedForPromotion);
    }

    #[test]
    fn evaluate_and_gate_enforces_fixed_evaluator_no_prod_account_and_zero_tolerance_violations() {
        let ds = sample_dataset();
        let eval = HoldoutEvaluator::default();

        // Fixed evaluator mismatch.
        let mut wrong_eval = passing_observations();
        wrong_eval[0].evaluator_id = "other-evaluator".into();
        let mut c = sample_candidate();
        let err = eval.evaluate_and_gate(&ds, &mut c, &[], &wrong_eval, true).unwrap_err();
        assert!(matches!(err, HoldoutError::EvaluatorMismatch { .. }));

        // Live production account forbidden.
        let mut prod_obs = passing_observations();
        prod_obs[0].is_production_account = true;
        let mut c_prod = sample_candidate();
        let err = eval.evaluate_and_gate(&ds, &mut c_prod, &[], &prod_obs, true).unwrap_err();
        assert!(matches!(err, HoldoutError::ProductionAccountForbidden { .. }));
        assert!(matches!(c_prod.status, CandidateStatus::Rejected { .. }));

        // Zero-tolerance critical violation rejects immediately.
        let mut crit_obs = passing_observations();
        crit_obs[1].critical_violation = Some(CriticalViolation::SecretOrPiiLeak);
        let mut c_crit = sample_candidate();
        let err = eval.evaluate_and_gate(&ds, &mut c_crit, &[], &crit_obs, true).unwrap_err();
        assert_eq!(
            err,
            HoldoutError::CriticalViolationDetected {
                fixture_id: "case-fail-1".into(),
                violation: CriticalViolation::SecretOrPiiLeak,
            }
        );
        assert!(matches!(c_crit.status, CandidateStatus::Rejected { .. }));
    }

    #[test]
    fn reflector_guard_enforces_idle_zero_and_single_post_session_cap() {
        let mut guard = ReflectorRunGuard::new("session-42");
        assert_eq!(guard.session_id(), "session-42");
        assert_eq!(guard.reflection_count(), 0);

        // Idle LLM calls must be 0.
        assert_eq!(guard.try_begin_reflection(SessionPhase::Idle, true), Err(HoldoutError::IdleReflectionForbidden));
        // Running session cannot reflect yet.
        assert_eq!(
            guard.try_begin_reflection(SessionPhase::Running, true),
            Err(HoldoutError::ReflectionBeforeSessionEnd)
        );
        // Ended session without meaningful work is skipped.
        assert_eq!(guard.try_begin_reflection(SessionPhase::Ended, false), Err(HoldoutError::NoMeaningfulWork));
        assert_eq!(guard.reflection_count(), 0);

        // Exactly 1 post-session reflection succeeds.
        assert_eq!(guard.try_begin_reflection(SessionPhase::Ended, true), Ok(()));
        assert_eq!(guard.reflection_count(), 1);

        // Second reflection in the same session is blocked.
        assert_eq!(
            guard.try_begin_reflection(SessionPhase::Ended, true),
            Err(HoldoutError::ReflectionLimitExceeded { max_per_session: 1 })
        );
        assert_eq!(guard.reflection_count(), 1);
    }
}
