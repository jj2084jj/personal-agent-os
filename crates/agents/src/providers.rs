//! Multi-provider and runtime connection registry (`docs/PRD.md` F6/P5).
//!
//! Enforces fail-closed selection gates before any runtime or model is dispatched:
//! - `POL-AUTH-04`: Runtimes without verified host tool-approval callback, local
//!   setting/MCP isolation, and OS sandbox (`host_approval_verified`,
//!   `setting_isolation_verified`, `sandbox_verified`) are blocked across **all**
//!   roles — including read-only roles (`blog-writer`, `blog-evaluator`).
//!   Bypass flags (such as `--dangerously-skip-permissions`) are unconditionally rejected.
//! - `POL-BUDGET-02`: Subscription/opaque CLI runtimes (`BillingMode::SubscriptionUnknownCli`)
//!   surface cost as `unknown (CLI)` and are blocked whenever a task requires a strict
//!   pre-reserved USD `hard_cap`.
//! - `POL-BUDGET-05`: Enforces per-author daily/monthly USD & token limits and filters
//!   candidates by `DataEgressPolicy` (`LocalOnly`, `ApprovedCloud`, `AnyCloud`) plus
//!   required `CapabilityFlags` (`tools`, `vision`, `structured_output`, `cancel`).
//! - `ADR-009`: Catalog models start as `Candidate` and transition to `Verified` or
//!   `Failed { reason }` only from live turn outcomes.

use pao_core::orchestration::ModelTier;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt;

/// CLI flags or settings fragments that bypass Host permission interception or OS sandboxing (`POL-AUTH-04`).
const FORBIDDEN_BYPASS_PATTERNS: &[&str] = &[
    "--dangerously-skip-permissions",
    "bypassPermissions",
    "danger-full-access",
    "--dangerously-bypass-approvals-and-sandbox",
    "--yolo",
    "--no-sandbox",
    "--trust-all-tools",
    "allowUnsandboxedCommands\":true",
    "autoAllowBashIfSandboxed\":true",
];

/// Common secret prefixes rejected from declarative `ConnectionProfile` metadata (`POL-SEC-01`).
const SECRET_VALUE_PREFIXES: &[&str] = &["sk-ant-", "sk-proj-", "sk-live-", "AIzaSy", "Bearer ", "ghp_", "xoxb-"];

/// Model/inference vendor classification.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Anthropic,
    OpenAI,
    Google,
    Local,
}

impl ProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAI => "openai",
            Self::Google => "google",
            Self::Local => "local",
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local)
    }
}

/// Execution transport / CLI adapter kind (`docs/PRD.md` F6.3).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    ClaudeCli,
    AgyCli,
    CodexCli,
    GeminiCli,
    OpenCodeCli,
    DirectApi,
    LocalApi,
}

impl RuntimeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ClaudeCli => "claude_cli",
            Self::AgyCli => "agy_cli",
            Self::CodexCli => "codex_cli",
            Self::GeminiCli => "gemini_cli",
            Self::OpenCodeCli => "opencode_cli",
            Self::DirectApi => "direct_api",
            Self::LocalApi => "local_api",
        }
    }

    pub fn is_cli(&self) -> bool {
        matches!(self, Self::ClaudeCli | Self::AgyCli | Self::CodexCli | Self::GeminiCli | Self::OpenCodeCli)
    }

    pub fn is_api(&self) -> bool {
        matches!(self, Self::DirectApi | Self::LocalApi)
    }
}

/// Outbound data boundary for prompts, sources, and manuscripts (`POL-BUDGET-05`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DataEgressPolicy {
    /// Data must stay on the local host (`ProviderKind::Local` + `RuntimeKind::LocalApi`).
    LocalOnly,
    /// Data may stay local or go only to Owner-approved cloud providers.
    ApprovedCloud,
    /// Any configured cloud or local endpoint is permitted.
    AnyCloud,
}

/// Cost accounting certainty for `RootBudgetLedger` (`POL-BUDGET-02`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum BillingMode {
    /// Deterministic token/USD pricing supporting atomic pre-reservation and hard caps.
    MeteredUsd,
    /// Subscription quota or CLI with opaque internal subcalls; surfaced as `unknown (CLI)`.
    SubscriptionUnknownCli,
}

impl BillingMode {
    pub fn is_unknown_cli(&self) -> bool {
        matches!(self, Self::SubscriptionUnknownCli)
    }

    pub fn supports_strict_hard_cap(&self) -> bool {
        matches!(self, Self::MeteredUsd)
    }

    pub fn ledger_cost_label(&self) -> &'static str {
        match self {
            Self::MeteredUsd => "metered_usd",
            Self::SubscriptionUnknownCli => "unknown (CLI)",
        }
    }
}

/// Verified runtime and model capabilities (`POL-AUTH-04`, `POL-BUDGET-05`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CapabilityFlags {
    pub supports_tools: bool,
    pub supports_vision: bool,
    pub supports_structured_output: bool,
    pub host_approval_verified: bool,
    pub setting_isolation_verified: bool,
    pub sandbox_verified: bool,
    pub supports_cancel: bool,
}

impl CapabilityFlags {
    /// True only when host approval interception, setting/MCP isolation, and OS sandbox
    /// have all been verified by live tests (`POL-AUTH-04`).
    pub fn is_isolation_verified(&self) -> bool {
        self.host_approval_verified && self.setting_isolation_verified && self.sandbox_verified
    }
}

/// Staged activation gate for new CLI adapters (`docs/PRD.md` F6.3 / P5).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RolloutStage {
    /// Blocked across all roles (including read-only) pending isolation spike (`POL-AUTH-04`).
    BlockedUnverified,
    /// Stage 1: permitted only for read-only roles (`allows_side_effects == false`).
    ReadOnlyStructuredOnly,
    /// Stage 2: permitted for both read-only and side-effecting roles once fully verified.
    Full,
}

/// Live turn verification status for a catalog model (`ADR-009`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelVerificationState {
    Candidate,
    Verified,
    Failed { reason: String },
}

/// Model entry attached to a [`ConnectionProfile`] (`ADR-009`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ModelCatalogEntry {
    pub model_id: String,
    pub verification: ModelVerificationState,
}

impl ModelCatalogEntry {
    pub fn candidate(model_id: impl Into<String>) -> Self {
        Self { model_id: model_id.into(), verification: ModelVerificationState::Candidate }
    }

    pub fn verified(model_id: impl Into<String>) -> Self {
        Self { model_id: model_id.into(), verification: ModelVerificationState::Verified }
    }
}

/// Declarative, secret-free connection profile for a provider + runtime pair.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ConnectionProfile {
    pub id: String,
    pub display_name: String,
    pub provider: ProviderKind,
    pub runtime: RuntimeKind,
    pub default_model: String,
    pub models: Vec<ModelCatalogEntry>,
    pub billing_mode: BillingMode,
    pub data_egress: DataEgressPolicy,
    pub capabilities: CapabilityFlags,
    pub rollout_stage: RolloutStage,
    pub binary_or_endpoint: Option<String>,
    pub fixed_args: Vec<String>,
    /// KeyStore/Vault reference alias only — plaintext API keys/tokens are forbidden (`POL-SEC-01`).
    pub credential_ref: Option<String>,
    pub enabled: bool,
}

impl ConnectionProfile {
    /// Enforces structural, secret-free, and policy invariants before registration.
    pub fn validate(&self) -> Result<(), ProviderError> {
        if !is_valid_profile_id(&self.id) {
            return Err(ProviderError::InvalidProfileId(self.id.clone()));
        }
        if self.display_name.trim().is_empty() {
            return Err(ProviderError::InvalidConfiguration {
                profile_id: self.id.clone(),
                reason: "display_name must not be empty".into(),
            });
        }
        if !is_safe_model_id(&self.default_model) {
            return Err(ProviderError::InvalidConfiguration {
                profile_id: self.id.clone(),
                reason: format!("unsafe or empty default_model `{}`", self.default_model),
            });
        }
        for entry in &self.models {
            if !is_safe_model_id(&entry.model_id) {
                return Err(ProviderError::InvalidConfiguration {
                    profile_id: self.id.clone(),
                    reason: format!("unsafe catalog model_id `{}`", entry.model_id),
                });
            }
        }

        // POL-AUTH-04: Reject permission/sandbox bypass flags anywhere in fixed_args.
        for arg in &self.fixed_args {
            if let Some(bad) = FORBIDDEN_BYPASS_PATTERNS.iter().find(|p| arg.contains(**p)) {
                return Err(ProviderError::ForbiddenBypassFlag {
                    profile_id: self.id.clone(),
                    flag: (*bad).to_string(),
                });
            }
            if looks_like_plaintext_secret(arg) {
                return Err(ProviderError::PlaintextSecretForbidden { profile_id: self.id.clone() });
            }
        }

        // POL-SEC-01: `credential_ref` and `binary_or_endpoint` must never embed raw secrets.
        if let Some(cred) = &self.credential_ref {
            let trimmed = cred.trim();
            if trimmed.is_empty() || looks_like_plaintext_secret(trimmed) {
                return Err(ProviderError::PlaintextSecretForbidden { profile_id: self.id.clone() });
            }
        }
        if let Some(ep) = &self.binary_or_endpoint
            && looks_like_plaintext_secret(ep)
        {
            return Err(ProviderError::PlaintextSecretForbidden { profile_id: self.id.clone() });
        }

        // POL-BUDGET-02: CLI adapters cannot claim deterministic pre-reservable MeteredUsd billing.
        if self.runtime.is_cli() && self.billing_mode == BillingMode::MeteredUsd {
            return Err(ProviderError::InvalidConfiguration {
                profile_id: self.id.clone(),
                reason: "CLI runtimes must use BillingMode::SubscriptionUnknownCli (POL-BUDGET-02)".into(),
            });
        }

        // POL-BUDGET-05: Local provider/runtime/egress triad must stay consistent; cloud providers
        // can never claim `DataEgressPolicy::LocalOnly`.
        match (self.provider, self.runtime, self.data_egress) {
            (ProviderKind::Local, RuntimeKind::LocalApi, DataEgressPolicy::LocalOnly) => {}
            (ProviderKind::Local, _, _) | (_, RuntimeKind::LocalApi, _) | (_, _, DataEgressPolicy::LocalOnly) => {
                return Err(ProviderError::InvalidConfiguration {
                    profile_id: self.id.clone(),
                    reason: "Local provider, LocalApi runtime, and LocalOnly egress must be paired together".into(),
                });
            }
            _ => {}
        }

        Ok(())
    }

    /// Evaluates whether this profile is eligible for `req` (`POL-AUTH-04`, `POL-BUDGET-02`, `POL-BUDGET-05`, `ADR-009`).
    pub fn check_eligibility(&self, req: &ProviderSelectionRequest) -> Result<String, ProviderRejectionReason> {
        // 1. POL-AUTH-04: Unconditional isolation & host-approval verification across ALL roles
        // (including read-only roles such as `blog-writer` and `blog-evaluator`).
        if !self.capabilities.host_approval_verified {
            return Err(ProviderRejectionReason::UnverifiedHostApproval);
        }
        if !self.capabilities.setting_isolation_verified {
            return Err(ProviderRejectionReason::UnverifiedSettingIsolation);
        }
        if !self.capabilities.sandbox_verified {
            return Err(ProviderRejectionReason::UnverifiedSandbox);
        }

        match self.rollout_stage {
            RolloutStage::BlockedUnverified => {
                return Err(ProviderRejectionReason::BlockedByRolloutStage(RolloutStage::BlockedUnverified));
            }
            RolloutStage::ReadOnlyStructuredOnly if req.allows_side_effects => {
                return Err(ProviderRejectionReason::BlockedByRolloutStage(RolloutStage::ReadOnlyStructuredOnly));
            }
            RolloutStage::ReadOnlyStructuredOnly | RolloutStage::Full => {}
        }

        if !self.enabled {
            return Err(ProviderRejectionReason::Disabled);
        }

        if !self.capabilities.supports_cancel {
            return Err(ProviderRejectionReason::MissingCapability("supports_cancel"));
        }

        // 2. POL-BUDGET-02: Strict hard-cap tasks require deterministic USD pre-reservation on an API runtime.
        if req.requires_strict_hard_cap && (!self.billing_mode.supports_strict_hard_cap() || self.runtime.is_cli()) {
            return Err(ProviderRejectionReason::UnknownCliCostForbiddenForHardCap);
        }

        // 3. POL-BUDGET-05: Outbound data egress & Owner-approved provider allowlist.
        match req.data_egress_policy {
            DataEgressPolicy::LocalOnly => {
                if self.provider != ProviderKind::Local
                    || self.runtime != RuntimeKind::LocalApi
                    || self.data_egress != DataEgressPolicy::LocalOnly
                {
                    return Err(ProviderRejectionReason::DataEgressDenied {
                        required: DataEgressPolicy::LocalOnly,
                        actual: self.data_egress,
                        provider: self.provider,
                    });
                }
            }
            DataEgressPolicy::ApprovedCloud => {
                if self.data_egress == DataEgressPolicy::AnyCloud {
                    return Err(ProviderRejectionReason::DataEgressDenied {
                        required: DataEgressPolicy::ApprovedCloud,
                        actual: self.data_egress,
                        provider: self.provider,
                    });
                }
                if !self.provider.is_local()
                    && let Some(allowed) = &req.approved_providers
                    && !allowed.contains(&self.provider)
                {
                    return Err(ProviderRejectionReason::ProviderNotApproved(self.provider));
                }
            }
            DataEgressPolicy::AnyCloud => {
                if !self.provider.is_local()
                    && let Some(allowed) = &req.approved_providers
                    && !allowed.contains(&self.provider)
                {
                    return Err(ProviderRejectionReason::ProviderNotApproved(self.provider));
                }
            }
        }

        // 4. POL-BUDGET-05: Task capability requirements.
        if req.requires_tools && !self.capabilities.supports_tools {
            return Err(ProviderRejectionReason::MissingCapability("supports_tools"));
        }
        if req.requires_vision && !self.capabilities.supports_vision {
            return Err(ProviderRejectionReason::MissingCapability("supports_vision"));
        }
        if req.requires_structured_output && !self.capabilities.supports_structured_output {
            return Err(ProviderRejectionReason::MissingCapability("supports_structured_output"));
        }

        // 5. POL-UI-03 & ADR-009: Model ID safety + live turn verification check.
        let target_model = req.requested_model.as_deref().unwrap_or(&self.default_model);
        if !is_safe_model_id(target_model) {
            return Err(ProviderRejectionReason::InvalidModelId(target_model.to_string()));
        }
        if let Some(entry) = self.models.iter().find(|m| m.model_id == target_model) {
            if let ModelVerificationState::Failed { reason } = &entry.verification {
                return Err(ProviderRejectionReason::ModelUnavailable {
                    model_id: target_model.to_string(),
                    reason: reason.clone(),
                });
            }
        } else if req.requested_model.is_some() {
            return Err(ProviderRejectionReason::ModelUnavailable {
                model_id: target_model.to_string(),
                reason: "model is not registered in profile allowlist".into(),
            });
        }

        Ok(target_model.to_string())
    }

    /// Resolves the preferred non-failed catalog model for `tier` within this profile (`ORCH-07`).
    ///
    /// Returns `None` when no tier-specific model matches or all matching models are `Failed`.
    /// First-live-catalog fallback is handled by [`Self::tier_fallback_models`].
    pub fn model_for_tier(&self, tier: ModelTier) -> Option<String> {
        let live: Vec<&str> = self
            .models
            .iter()
            .filter(|m| !matches!(m.verification, ModelVerificationState::Failed { .. }))
            .map(|m| m.model_id.as_str())
            .collect();

        if self.provider == ProviderKind::Local || self.runtime == RuntimeKind::LocalApi || self.id == "ollama-local" {
            if let Some(first) = live.first() {
                return Some((*first).to_string());
            }
            if self.models.is_empty() && is_safe_model_id(&self.default_model) {
                return Some(self.default_model.clone());
            }
            return None;
        }

        if live.is_empty() {
            return None;
        }

        if self.runtime == RuntimeKind::AgyCli || self.id == "agy-cli" {
            let preferred: &[&str] = match tier {
                ModelTier::Reasoning => &["gemini-4-neon-high", "claude-opus-5-5-high", "gemini-4-neon-medium"],
                ModelTier::Coding => &["gemini-4-neon-high", "claude-sonnet-5-5-high", "gemini-4-carbon-high"],
                ModelTier::Balanced | ModelTier::Vision => {
                    &["gemini-4-carbon-high", "gemini-4-carbon-medium", "gemini-4-neon-medium"]
                }
                ModelTier::Fast => &["gemini-4-carbon-low", "gemini-4-carbon-medium"],
                ModelTier::Local => return None,
            };
            return pick_live_exact(&live, preferred);
        }

        if self.provider == ProviderKind::Anthropic || matches!(self.id.as_str(), "claude-cli" | "anthropic-direct") {
            let families: &[&str] = match tier {
                ModelTier::Reasoning => &["opus", "fable", "sonnet", "haiku"],
                ModelTier::Coding | ModelTier::Balanced | ModelTier::Vision => &["sonnet", "opus", "haiku"],
                ModelTier::Fast => &["haiku", "sonnet"],
                ModelTier::Local => return None,
            };
            return pick_live_by_family(&live, families);
        }

        if self.id == "raon-direct" {
            return pick_live_exact(&live, &["raon-1-mini"]);
        }

        if self.provider == ProviderKind::OpenAI
            || matches!(self.runtime, RuntimeKind::CodexCli | RuntimeKind::OpenCodeCli)
            || matches!(self.id.as_str(), "codex-cli" | "openai-direct" | "opencode-cli")
        {
            let preferred: &[&str] = match tier {
                ModelTier::Reasoning | ModelTier::Coding => {
                    &["o3", "gpt-5.3-codex", "gpt-5.2-codex", "gpt-4.1", "gpt-5-codex", "gpt-5.5", "gpt-5.1-codex-mini"]
                }
                ModelTier::Balanced | ModelTier::Vision => &["gpt-5.2-codex", "gpt-4.1", "gpt-5-codex", "gpt-5.5"],
                ModelTier::Fast => &["gpt-5.1-codex-mini", "gpt-4.1-mini", "o4-mini"],
                ModelTier::Local => return None,
            };
            return pick_live_exact(&live, preferred);
        }

        if self.provider == ProviderKind::Google
            || self.runtime == RuntimeKind::GeminiCli
            || matches!(self.id.as_str(), "gemini-cli" | "google-direct")
        {
            let preferred: &[&str] = match tier {
                ModelTier::Reasoning | ModelTier::Coding => &["gemini-2.5-pro"],
                ModelTier::Balanced | ModelTier::Fast | ModelTier::Vision => {
                    &["gemini-3.5-flash-lite", "gemini-2.5-flash"]
                }
                ModelTier::Local => return None,
            };
            return pick_live_exact(&live, preferred);
        }

        None
    }

    /// Collects ordered `(tier, model_id)` candidates starting at `start_tier` and walking
    /// `start_tier.downgrade_chain()` without duplicate `model_id`s (`ORCH-07`, `ORCH-09`).
    /// Falls back to the first non-failed catalog model when no tier-specific match exists.
    pub fn tier_fallback_models(&self, start_tier: ModelTier) -> Vec<(ModelTier, String)> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let chain = start_tier.downgrade_chain();
        for tier in std::iter::once(start_tier).chain(chain.iter().copied()) {
            if let Some(model_id) = self.model_for_tier(tier)
                && seen.insert(model_id.clone())
            {
                out.push((tier, model_id));
            }
        }
        if out.is_empty() {
            if let Some(first_live) =
                self.models.iter().find(|m| !matches!(m.verification, ModelVerificationState::Failed { .. }))
            {
                out.push((start_tier, first_live.model_id.clone()));
            } else if self.models.is_empty() && is_safe_model_id(&self.default_model) {
                out.push((start_tier, self.default_model.clone()));
            }
        }
        out
    }
}

/// Per-author daily and monthly budget/token envelope (`POL-BUDGET-05`).
#[derive(Debug, Clone, PartialEq)]
pub struct AuthorQuotaState {
    pub author_id: String,
    pub daily_spent_usd: f64,
    pub daily_limit_usd: f64,
    pub monthly_spent_usd: f64,
    pub monthly_limit_usd: f64,
    pub daily_used_tokens: u64,
    pub daily_limit_tokens: u64,
    pub monthly_used_tokens: u64,
    pub monthly_limit_tokens: u64,
}

impl AuthorQuotaState {
    /// Fail-closed check ensuring an author's daily and monthly USD & token envelopes can absorb `(tokens, usd)`.
    pub fn check_within_limits(&self, estimated_tokens: u64, estimated_usd: f64) -> Result<(), ProviderError> {
        let id = self.author_id.trim();
        if id.is_empty() {
            return Err(ProviderError::AuthorQuotaExceeded {
                author_id: String::new(),
                reason: "author_id must not be empty when author quota enforcement is active".into(),
            });
        }
        for (name, v) in [
            ("estimated_usd", estimated_usd),
            ("daily_spent_usd", self.daily_spent_usd),
            ("daily_limit_usd", self.daily_limit_usd),
            ("monthly_spent_usd", self.monthly_spent_usd),
            ("monthly_limit_usd", self.monthly_limit_usd),
        ] {
            if !v.is_finite() || v < 0.0 {
                return Err(ProviderError::AuthorQuotaExceeded {
                    author_id: id.to_string(),
                    reason: format!("{name} must be a finite non-negative amount"),
                });
            }
        }

        if self.daily_spent_usd + estimated_usd > self.daily_limit_usd + 1e-9 {
            return Err(ProviderError::AuthorQuotaExceeded {
                author_id: id.to_string(),
                reason: format!(
                    "daily USD quota exceeded (${:.4} + ${:.4} > ${:.4})",
                    self.daily_spent_usd, estimated_usd, self.daily_limit_usd
                ),
            });
        }
        if self.monthly_spent_usd + estimated_usd > self.monthly_limit_usd + 1e-9 {
            return Err(ProviderError::AuthorQuotaExceeded {
                author_id: id.to_string(),
                reason: format!(
                    "monthly USD quota exceeded (${:.4} + ${:.4} > ${:.4})",
                    self.monthly_spent_usd, estimated_usd, self.monthly_limit_usd
                ),
            });
        }
        if self.daily_used_tokens.saturating_add(estimated_tokens) > self.daily_limit_tokens {
            return Err(ProviderError::AuthorQuotaExceeded {
                author_id: id.to_string(),
                reason: format!(
                    "daily token quota exceeded ({} + {} > {})",
                    self.daily_used_tokens, estimated_tokens, self.daily_limit_tokens
                ),
            });
        }
        if self.monthly_used_tokens.saturating_add(estimated_tokens) > self.monthly_limit_tokens {
            return Err(ProviderError::AuthorQuotaExceeded {
                author_id: id.to_string(),
                reason: format!(
                    "monthly token quota exceeded ({} + {} > {})",
                    self.monthly_used_tokens, estimated_tokens, self.monthly_limit_tokens
                ),
            });
        }
        Ok(())
    }
}

/// Policy-first routing & eligibility query for selecting a [`ConnectionProfile`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderSelectionRequest {
    pub role_id: String,
    /// False for read-only roles (`blog-writer`, `blog-evaluator`), true for side-effect roles.
    pub allows_side_effects: bool,
    pub requires_tools: bool,
    pub requires_vision: bool,
    pub requires_structured_output: bool,
    /// True for unattended/acquaintance batch runs requiring atomic USD pre-reservation (`POL-BUDGET-02`).
    pub requires_strict_hard_cap: bool,
    pub data_egress_policy: DataEgressPolicy,
    /// Explicit cloud provider allowlist when `data_egress_policy` is `ApprovedCloud`.
    pub approved_providers: Option<Vec<ProviderKind>>,
    pub preferred_profile_id: Option<String>,
    pub requested_model: Option<String>,
    pub estimated_tokens: u64,
    pub estimated_usd: f64,
    pub author_quota: Option<AuthorQuotaState>,
}

/// Selected profile + resolved model after passing all `POL-AUTH-04` and `POL-BUDGET-*` gates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedProvider {
    pub profile_id: String,
    pub provider: ProviderKind,
    pub runtime: RuntimeKind,
    pub model_id: String,
    pub billing_mode: BillingMode,
    pub is_unknown_cli_cost: bool,
}

/// Specific reason a [`ConnectionProfile`] was rejected during fail-closed filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderRejectionReason {
    Disabled,
    UnverifiedHostApproval,
    UnverifiedSettingIsolation,
    UnverifiedSandbox,
    BlockedByRolloutStage(RolloutStage),
    UnknownCliCostForbiddenForHardCap,
    DataEgressDenied { required: DataEgressPolicy, actual: DataEgressPolicy, provider: ProviderKind },
    ProviderNotApproved(ProviderKind),
    MissingCapability(&'static str),
    InvalidModelId(String),
    ModelUnavailable { model_id: String, reason: String },
}

/// Errors returned by [`ProviderRegistry`] validation, mutation, and routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    InvalidProfileId(String),
    DuplicateProfileId(String),
    UnknownProfile(String),
    ForbiddenBypassFlag { profile_id: String, flag: String },
    PlaintextSecretForbidden { profile_id: String },
    InvalidConfiguration { profile_id: String, reason: String },
    AuthorQuotaExceeded { author_id: String, reason: String },
    NoEligibleProvider { role_id: String, rejections: Vec<(String, ProviderRejectionReason)> },
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidProfileId(id) => write!(f, "invalid profile id `{id}` (use 1..=64 chars of a-z, 0-9, -)"),
            Self::DuplicateProfileId(id) => write!(f, "duplicate profile id `{id}`"),
            Self::UnknownProfile(id) => write!(f, "unknown connection profile `{id}`"),
            Self::ForbiddenBypassFlag { profile_id, flag } => {
                write!(f, "profile `{profile_id}` contains forbidden bypass flag `{flag}` (POL-AUTH-04)")
            }
            Self::PlaintextSecretForbidden { profile_id } => {
                write!(
                    f,
                    "profile `{profile_id}` must reference secrets via KeyStore alias, not plaintext (POL-SEC-01)"
                )
            }
            Self::InvalidConfiguration { profile_id, reason } => {
                write!(f, "invalid configuration for profile `{profile_id}`: {reason}")
            }
            Self::AuthorQuotaExceeded { author_id, reason } => {
                write!(f, "author `{author_id}` quota check failed: {reason}")
            }
            Self::NoEligibleProvider { role_id, rejections } => {
                write!(f, "no eligible provider for role `{role_id}` ({} candidates rejected)", rejections.len())
            }
        }
    }
}

impl std::error::Error for ProviderError {}

/// Deterministic evaluation order for default connection profiles when no `preferred_profile_id` is given.
const DEFAULT_PRIORITY_ORDER: &[&str] = &[
    "claude-cli",
    "anthropic-direct",
    "openai-direct",
    "google-direct",
    "raon-direct",
    "local-api",
    "agy-cli",
    "codex-cli",
    "gemini-cli",
    "opencode-cli",
];

/// Single-source registry of `ConnectionProfile`s (`docs/PRD.md` F6/P5).
#[derive(Debug, Clone, Default)]
pub struct ProviderRegistry {
    profiles: BTreeMap<String, ConnectionProfile>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Canonical P5 connection profiles covering every `ProviderKind` and `RuntimeKind`.
    ///
    /// Security posture (`POL-AUTH-04`, `POL-BUDGET-02`):
    /// - `claude-cli` is the only CLI runtime with live-measured host approval, setting/MCP
    ///   isolation, and OS sandbox (`crates/agents/src/claude.rs`).
    /// - `agy-cli`, `codex-cli`, `gemini-cli`, and `opencode-cli` default to
    ///   `RolloutStage::BlockedUnverified` with unverified isolation flags so they fail-close
    ///   across **every** role (including read-only `blog-writer` / `blog-evaluator`) until
    ///   spike verification passes.
    /// - `DirectApi` and `LocalApi` runtimes execute inside the PAO Rust Host's own tool/policy
    ///   mediator with `BillingMode::MeteredUsd` for strict `hard_cap` and `LocalOnly` tasks.
    pub fn with_defaults() -> Self {
        let mut reg = Self::new();
        for profile in default_connection_profiles() {
            reg.insert_new(profile).expect("built-in ConnectionProfile must satisfy invariants");
        }
        reg
    }

    /// Inserts a new profile, rejecting duplicates or policy invariant violations.
    pub fn insert_new(&mut self, profile: ConnectionProfile) -> Result<(), ProviderError> {
        profile.validate()?;
        if self.profiles.contains_key(&profile.id) {
            return Err(ProviderError::DuplicateProfileId(profile.id));
        }
        self.profiles.insert(profile.id.clone(), profile);
        Ok(())
    }

    /// Inserts or replaces a validated `ConnectionProfile`.
    pub fn register(&mut self, profile: ConnectionProfile) -> Result<(), ProviderError> {
        profile.validate()?;
        self.profiles.insert(profile.id.clone(), profile);
        Ok(())
    }

    /// Explicitly promotes an existing profile to `RolloutStage::Full` with verified
    /// isolation flags on Owner opt-in (`~/.pao/provider_approvals.json`).
    /// Still re-validates forbidden bypass flags (`POL-AUTH-04`) before committing.
    pub fn approve_profile(&mut self, profile_id: &str) -> Result<(), ProviderError> {
        let mut profile = self
            .profiles
            .get(profile_id)
            .cloned()
            .ok_or_else(|| ProviderError::UnknownProfile(profile_id.to_string()))?;
        profile.capabilities.host_approval_verified = true;
        profile.capabilities.setting_isolation_verified = true;
        profile.capabilities.sandbox_verified = true;
        profile.capabilities.supports_cancel = true;
        profile.rollout_stage = RolloutStage::Full;
        self.register(profile)
    }

    pub fn get(&self, id: &str) -> Option<&ConnectionProfile> {
        self.profiles.get(id)
    }

    pub fn list(&self) -> Vec<&ConnectionProfile> {
        self.profiles.values().collect()
    }

    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    /// Checks whether a specific profile satisfies `req` without selecting fallbacks.
    pub fn check_profile(
        &self,
        profile_id: &str,
        req: &ProviderSelectionRequest,
    ) -> Result<(), ProviderRejectionReason> {
        let Some(profile) = self.profiles.get(profile_id) else {
            return Err(ProviderRejectionReason::Disabled);
        };
        profile.check_eligibility(req).map(|_| ())
    }

    /// Selects the first eligible `ConnectionProfile` after enforcing author quotas (`POL-BUDGET-05`),
    /// CLI isolation (`POL-AUTH-04`), hard-cap billing (`POL-BUDGET-02`), and data egress.
    /// Never falls back to an unverified runtime, disallowed cloud provider, or another author's quota.
    pub fn select(&self, req: &ProviderSelectionRequest) -> Result<SelectedProvider, ProviderError> {
        if !req.estimated_usd.is_finite() || req.estimated_usd < 0.0 {
            return Err(ProviderError::AuthorQuotaExceeded {
                author_id: req.author_quota.as_ref().map(|q| q.author_id.clone()).unwrap_or_default(),
                reason: "estimated_usd must be finite and non-negative".into(),
            });
        }
        if let Some(quota) = &req.author_quota {
            quota.check_within_limits(req.estimated_tokens, req.estimated_usd)?;
        }

        let mut rejections = Vec::new();

        if let Some(pref_id) = &req.preferred_profile_id {
            let Some(profile) = self.profiles.get(pref_id) else {
                return Err(ProviderError::UnknownProfile(pref_id.clone()));
            };
            return match profile.check_eligibility(req) {
                Ok(model_id) => Ok(to_selected(profile, model_id)),
                Err(reason) => Err(ProviderError::NoEligibleProvider {
                    role_id: req.role_id.clone(),
                    rejections: vec![(profile.id.clone(), reason)],
                }),
            };
        }

        for candidate in self.ordered_candidates() {
            match candidate.check_eligibility(req) {
                Ok(model_id) => return Ok(to_selected(candidate, model_id)),
                Err(reason) => rejections.push((candidate.id.clone(), reason)),
            }
        }

        Err(ProviderError::NoEligibleProvider { role_id: req.role_id.clone(), rejections })
    }

    /// Updates a model's live turn verification status (`ADR-009`).
    pub fn record_model_turn_result(
        &mut self,
        profile_id: &str,
        model_id: &str,
        outcome: Result<(), String>,
    ) -> Result<(), ProviderError> {
        if !is_safe_model_id(model_id) {
            return Err(ProviderError::InvalidConfiguration {
                profile_id: profile_id.to_string(),
                reason: format!("unsafe model_id `{model_id}`"),
            });
        }
        let profile =
            self.profiles.get_mut(profile_id).ok_or_else(|| ProviderError::UnknownProfile(profile_id.to_string()))?;

        let next_state = match outcome {
            Ok(()) => ModelVerificationState::Verified,
            Err(reason) => ModelVerificationState::Failed {
                reason: if reason.trim().is_empty() { "unknown turn failure".into() } else { reason },
            },
        };

        if let Some(entry) = profile.models.iter_mut().find(|m| m.model_id == model_id) {
            entry.verification = next_state;
        } else {
            profile.models.push(ModelCatalogEntry { model_id: model_id.to_string(), verification: next_state });
        }
        Ok(())
    }

    /// Returns eligible cross-platform fallback profiles in Owner-specified `priority_order`
    /// (`ORCH-09` Fail-Closed: excludes `exclude_profile_id`, requires live connectivity in
    /// `connected_ids`, and enforces `profile.check_eligibility(req).is_ok()`).
    pub fn cross_platform_candidates(
        &self,
        exclude_profile_id: &str,
        priority_order: &[String],
        connected_ids: &HashSet<String>,
        req: &ProviderSelectionRequest,
    ) -> Vec<&ConnectionProfile> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for id in priority_order {
            if id == exclude_profile_id || !connected_ids.contains(id) || !seen.insert(id.as_str()) {
                continue;
            }
            let Some(profile) = self.profiles.get(id) else {
                continue;
            };
            if profile.check_eligibility(req).is_ok() {
                out.push(profile);
            }
        }
        out
    }

    fn ordered_candidates(&self) -> Vec<&ConnectionProfile> {
        let mut out = Vec::with_capacity(self.profiles.len());
        for &known_id in DEFAULT_PRIORITY_ORDER {
            if let Some(p) = self.profiles.get(known_id) {
                out.push(p);
            }
        }
        for (id, p) in &self.profiles {
            if !DEFAULT_PRIORITY_ORDER.contains(&id.as_str()) {
                out.push(p);
            }
        }
        out
    }
}

fn to_selected(profile: &ConnectionProfile, model_id: String) -> SelectedProvider {
    SelectedProvider {
        profile_id: profile.id.clone(),
        provider: profile.provider,
        runtime: profile.runtime,
        model_id,
        billing_mode: profile.billing_mode,
        is_unknown_cli_cost: profile.billing_mode.is_unknown_cli(),
    }
}

fn is_valid_profile_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Validates model identifiers against CLI flag injection (`--...`), whitespace, and path traversal (`POL-UI-03`).
pub fn is_safe_model_id(model_id: &str) -> bool {
    !model_id.is_empty()
        && model_id.len() <= 128
        && !model_id.starts_with('-')
        && !model_id.contains("..")
        && model_id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn looks_like_plaintext_secret(s: &str) -> bool {
    SECRET_VALUE_PREFIXES.iter().any(|prefix| s.contains(prefix))
}

fn pick_live_exact(live: &[&str], preferred: &[&str]) -> Option<String> {
    for target in preferred {
        if let Some(found) = live.iter().find(|m| m.eq_ignore_ascii_case(target)) {
            return Some((*found).to_string());
        }
    }
    None
}

fn pick_live_by_family(live: &[&str], families: &[&str]) -> Option<String> {
    for fam in families {
        if let Some(exact) = live.iter().find(|m| m.eq_ignore_ascii_case(fam)) {
            return Some((*exact).to_string());
        }
        let fam_lower = fam.to_ascii_lowercase();
        if let Some(partial) = live.iter().find(|m| m.to_ascii_lowercase().contains(&fam_lower)) {
            return Some((*partial).to_string());
        }
    }
    None
}

fn default_connection_profiles() -> Vec<ConnectionProfile> {
    vec![
        // 1. Claude Code CLI — live-measured host approval, setting isolation, and Seatbelt sandbox.
        ConnectionProfile {
            id: "claude-cli".into(),
            display_name: "Claude Code CLI".into(),
            provider: ProviderKind::Anthropic,
            runtime: RuntimeKind::ClaudeCli,
            default_model: "sonnet".into(),
            models: vec![
                ModelCatalogEntry::verified("sonnet"),
                ModelCatalogEntry::verified("opus"),
                ModelCatalogEntry::verified("haiku"),
            ],
            billing_mode: BillingMode::SubscriptionUnknownCli,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: true,
                setting_isolation_verified: true,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::Full,
            binary_or_endpoint: Some("claude".into()),
            fixed_args: vec![
                "-p".into(),
                "--input-format".into(),
                "stream-json".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--permission-prompt-tool".into(),
                "stdio".into(),
                "--setting-sources".into(),
                "".into(),
                "--strict-mcp-config".into(),
            ],
            credential_ref: None,
            enabled: true,
        },
        // 2. Antigravity CLI (`agy`) — `agy 1.5.22 --help` flags recorded, fail-closed across ALL roles
        // until host permission callback, setting/MCP isolation, and tool-blocking spike passes (POL-AUTH-04).
        ConnectionProfile {
            id: "agy-cli".into(),
            display_name: "Antigravity CLI (agy)".into(),
            provider: ProviderKind::Google,
            runtime: RuntimeKind::AgyCli,
            default_model: "gemini-4-neon-high".into(),
            models: vec![
                ModelCatalogEntry::verified("gemini-4-neon-high"),
                ModelCatalogEntry::verified("gemini-4-neon-medium"),
                ModelCatalogEntry::verified("gemini-4-carbon-high"),
                ModelCatalogEntry::verified("gemini-4-carbon-medium"),
                ModelCatalogEntry::verified("gemini-4-carbon-low"),
                ModelCatalogEntry::verified("gemini-4-hydrogen-medium"),
                ModelCatalogEntry::verified("claude-opus-5-5-high"),
                ModelCatalogEntry::verified("claude-opus-5-5-medium"),
                ModelCatalogEntry::verified("claude-sonnet-5-5-high"),
                ModelCatalogEntry::verified("claude-sonnet-5-5-medium"),
            ],
            billing_mode: BillingMode::SubscriptionUnknownCli,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: false,
                setting_isolation_verified: false,
                sandbox_verified: false,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::BlockedUnverified,
            binary_or_endpoint: Some("agy".into()),
            fixed_args: vec![
                "--input-format".into(),
                "stream-json".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--sandbox".into(),
                "--disable-slash-commands".into(),
            ],
            credential_ref: None,
            enabled: true,
        },
        // 3. OpenAI Codex CLI — Seatbelt sandbox measured (ADR-006) and per-session inline MCP injection
        // via `-c mcp_servers.pao.*` (`crates/agents/src/codex.rs`), while PAO host approval/setting isolation
        // remains unverified (`POL-AUTH-04`, fail-closed by default).
        ConnectionProfile {
            id: "codex-cli".into(),
            display_name: "OpenAI Codex CLI".into(),
            provider: ProviderKind::OpenAI,
            runtime: RuntimeKind::CodexCli,
            default_model: "gpt-5-codex".into(),
            models: vec![ModelCatalogEntry::candidate("gpt-5-codex"), ModelCatalogEntry::candidate("gpt-5.5")],
            billing_mode: BillingMode::SubscriptionUnknownCli,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: false,
                setting_isolation_verified: false,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::BlockedUnverified,
            binary_or_endpoint: Some("codex".into()),
            fixed_args: vec!["app-server".into()],
            credential_ref: None,
            enabled: true,
        },
        // 4. Gemini CLI — unverified isolation/approval, fail-closed by default (POL-AUTH-04).
        ConnectionProfile {
            id: "gemini-cli".into(),
            display_name: "Google Gemini CLI".into(),
            provider: ProviderKind::Google,
            runtime: RuntimeKind::GeminiCli,
            default_model: "gemini-2.5-pro".into(),
            models: vec![
                ModelCatalogEntry::candidate("gemini-2.5-pro"),
                ModelCatalogEntry::candidate("gemini-2.5-flash"),
            ],
            billing_mode: BillingMode::SubscriptionUnknownCli,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: false,
                setting_isolation_verified: false,
                sandbox_verified: false,
                supports_cancel: false,
            },
            rollout_stage: RolloutStage::BlockedUnverified,
            binary_or_endpoint: Some("gemini".into()),
            fixed_args: vec!["--sandbox".into()],
            credential_ref: None,
            enabled: true,
        },
        // 5. OpenCode CLI — multi-provider CLI, classified AnyCloud & fail-closed until verified.
        ConnectionProfile {
            id: "opencode-cli".into(),
            display_name: "OpenCode CLI".into(),
            provider: ProviderKind::OpenAI,
            runtime: RuntimeKind::OpenCodeCli,
            default_model: "gpt-4.1".into(),
            models: vec![ModelCatalogEntry::candidate("gpt-4.1")],
            billing_mode: BillingMode::SubscriptionUnknownCli,
            data_egress: DataEgressPolicy::AnyCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: false,
                supports_structured_output: false,
                host_approval_verified: false,
                setting_isolation_verified: false,
                sandbox_verified: false,
                supports_cancel: false,
            },
            rollout_stage: RolloutStage::BlockedUnverified,
            binary_or_endpoint: Some("opencode".into()),
            fixed_args: vec![],
            credential_ref: None,
            enabled: true,
        },
        // 6. Anthropic Direct API — Host-mediated HTTP transport with deterministic USD pre-reservation.
        ConnectionProfile {
            id: "anthropic-direct".into(),
            display_name: "Anthropic Direct API".into(),
            provider: ProviderKind::Anthropic,
            runtime: RuntimeKind::DirectApi,
            default_model: "claude-sonnet-5-5".into(),
            models: vec![
                ModelCatalogEntry::candidate("claude-sonnet-5-5"),
                ModelCatalogEntry::candidate("claude-opus-5-5"),
                ModelCatalogEntry::candidate("claude-haiku-5-5"),
                ModelCatalogEntry::candidate("claude-fable-5-2"),
            ],
            billing_mode: BillingMode::MeteredUsd,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: true,
                setting_isolation_verified: true,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::Full,
            binary_or_endpoint: Some("https://api.anthropic.com".into()),
            fixed_args: vec![],
            credential_ref: Some("keychain:anthropic-api-key".into()),
            enabled: true,
        },
        // 7. OpenAI Direct API — Host-mediated HTTP transport with deterministic USD pre-reservation.
        ConnectionProfile {
            id: "openai-direct".into(),
            display_name: "OpenAI Direct API".into(),
            provider: ProviderKind::OpenAI,
            runtime: RuntimeKind::DirectApi,
            default_model: "gpt-4.1".into(),
            models: vec![
                ModelCatalogEntry::candidate("gpt-4.1"),
                ModelCatalogEntry::candidate("gpt-4.1-mini"),
                ModelCatalogEntry::candidate("gpt-5.5"),
            ],
            billing_mode: BillingMode::MeteredUsd,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: true,
                setting_isolation_verified: true,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::Full,
            binary_or_endpoint: Some("https://api.openai.com".into()),
            fixed_args: vec![],
            credential_ref: Some("keychain:openai-api-key".into()),
            enabled: true,
        },
        // 8. Google Gemini Direct API — Host-mediated HTTP transport with deterministic USD pre-reservation.
        ConnectionProfile {
            id: "google-direct".into(),
            display_name: "Google Gemini Direct API".into(),
            provider: ProviderKind::Google,
            runtime: RuntimeKind::DirectApi,
            default_model: "gemini-3.5-flash-lite".into(),
            models: vec![
                ModelCatalogEntry::candidate("gemini-3.5-flash-lite"),
                ModelCatalogEntry::candidate("gemini-2.5-pro"),
            ],
            billing_mode: BillingMode::MeteredUsd,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: true,
                supports_structured_output: true,
                host_approval_verified: true,
                setting_isolation_verified: true,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::Full,
            binary_or_endpoint: Some("https://generativelanguage.googleapis.com".into()),
            fixed_args: vec![],
            credential_ref: Some("keychain:google-api-key".into()),
            enabled: true,
        },
        // 9. Krafton Raon Direct API — OpenAI-compatible HTTP transport with deterministic USD pre-reservation.
        ConnectionProfile {
            id: "raon-direct".into(),
            display_name: "Krafton Raon API".into(),
            provider: ProviderKind::OpenAI,
            runtime: RuntimeKind::DirectApi,
            default_model: "raon-1-mini".into(),
            models: vec![ModelCatalogEntry::candidate("raon-1-mini")],
            billing_mode: BillingMode::MeteredUsd,
            data_egress: DataEgressPolicy::ApprovedCloud,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: false,
                supports_structured_output: true,
                host_approval_verified: true,
                setting_isolation_verified: true,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::Full,
            binary_or_endpoint: Some("https://raon-api.krafton.ai".into()),
            fixed_args: vec![],
            credential_ref: Some("keychain:raon-api-key".into()),
            enabled: true,
        },
        // 10. Local Inference API — Zero external egress (`LocalOnly`) for private manuscripts.
        ConnectionProfile {
            id: "local-api".into(),
            display_name: "Local Host Inference API".into(),
            provider: ProviderKind::Local,
            runtime: RuntimeKind::LocalApi,
            default_model: "qwen2.5-coder:14b".into(),
            models: vec![
                ModelCatalogEntry::candidate("qwen2.5-coder:14b"),
                ModelCatalogEntry::candidate("llama3.3:8b"),
            ],
            billing_mode: BillingMode::MeteredUsd,
            data_egress: DataEgressPolicy::LocalOnly,
            capabilities: CapabilityFlags {
                supports_tools: true,
                supports_vision: false,
                supports_structured_output: true,
                host_approval_verified: true,
                setting_isolation_verified: true,
                sandbox_verified: true,
                supports_cancel: true,
            },
            rollout_stage: RolloutStage::Full,
            binary_or_endpoint: Some("http://127.0.0.1:11434".into()),
            fixed_args: vec![],
            credential_ref: None,
            enabled: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_request(role_id: &str, allows_side_effects: bool) -> ProviderSelectionRequest {
        ProviderSelectionRequest {
            role_id: role_id.into(),
            allows_side_effects,
            requires_tools: true,
            requires_vision: false,
            requires_structured_output: false,
            requires_strict_hard_cap: false,
            data_egress_policy: DataEgressPolicy::ApprovedCloud,
            approved_providers: Some(vec![ProviderKind::Anthropic, ProviderKind::Google, ProviderKind::OpenAI]),
            preferred_profile_id: None,
            requested_model: None,
            estimated_tokens: 4_000,
            estimated_usd: 0.05,
            author_quota: None,
        }
    }

    #[test]
    fn defaults_cover_all_providers_and_runtimes_with_claude_cli_verified() {
        let reg = ProviderRegistry::with_defaults();
        assert_eq!(reg.len(), 10);

        // Every ProviderKind and RuntimeKind variant is represented in defaults.
        for expected_provider in
            [ProviderKind::Anthropic, ProviderKind::OpenAI, ProviderKind::Google, ProviderKind::Local]
        {
            assert!(reg.list().iter().any(|p| p.provider == expected_provider), "missing {expected_provider:?}");
        }
        for expected_runtime in [
            RuntimeKind::ClaudeCli,
            RuntimeKind::AgyCli,
            RuntimeKind::CodexCli,
            RuntimeKind::GeminiCli,
            RuntimeKind::OpenCodeCli,
            RuntimeKind::DirectApi,
            RuntimeKind::LocalApi,
        ] {
            assert!(reg.list().iter().any(|p| p.runtime == expected_runtime), "missing {expected_runtime:?}");
        }

        let claude = reg.get("claude-cli").expect("claude-cli profile");
        assert_eq!(claude.provider, ProviderKind::Anthropic);
        assert_eq!(claude.runtime, RuntimeKind::ClaudeCli);
        assert_eq!(claude.billing_mode, BillingMode::SubscriptionUnknownCli);
        assert!(claude.capabilities.is_isolation_verified());
        assert!(claude.capabilities.supports_cancel);

        // Unverified CLIs exist in defaults for P5 configuration, but fail-closed by default.
        for id in ["agy-cli", "codex-cli", "gemini-cli", "opencode-cli"] {
            let p = reg.get(id).unwrap_or_else(|| panic!("missing default profile {id}"));
            assert!(p.runtime.is_cli());
            assert_eq!(p.billing_mode, BillingMode::SubscriptionUnknownCli);
            assert!(!p.capabilities.is_isolation_verified(), "{id} must not be marked verified before spike");
        }

        // Direct API and Local API profiles exist for hard-cap and local-only routing.
        let direct = reg.get("anthropic-direct").expect("anthropic-direct profile");
        assert_eq!(direct.runtime, RuntimeKind::DirectApi);
        assert_eq!(direct.billing_mode, BillingMode::MeteredUsd);

        let local = reg.get("local-api").expect("local-api profile");
        assert_eq!(local.provider, ProviderKind::Local);
        assert_eq!(local.runtime, RuntimeKind::LocalApi);
        assert_eq!(local.data_egress, DataEgressPolicy::LocalOnly);
        assert_eq!(local.billing_mode, BillingMode::MeteredUsd);
    }

    #[test]
    fn pol_auth_04_blocks_unverified_runtimes_even_for_read_only_roles() {
        let reg = ProviderRegistry::with_defaults();
        // Read-only roles (`blog-writer`, `blog-evaluator`) have `allows_side_effects = false`.
        let mut writer_req = base_request("blog-writer", false);
        writer_req.requires_tools = false;
        writer_req.requires_structured_output = true;

        for unverified_id in ["agy-cli", "codex-cli", "gemini-cli", "opencode-cli"] {
            let reason = reg
                .check_profile(unverified_id, &writer_req)
                .expect_err("unverified CLI must be rejected for read-only role");
            assert_eq!(reason, ProviderRejectionReason::UnverifiedHostApproval, "profile {unverified_id}");

            let mut forced = writer_req.clone();
            forced.preferred_profile_id = Some(unverified_id.into());
            assert!(matches!(reg.select(&forced), Err(ProviderError::NoEligibleProvider { .. })));
        }
    }

    #[test]
    fn pol_auth_04_enforces_staged_rollout_for_agy_and_rejects_bypass_flags() {
        let mut reg = ProviderRegistry::with_defaults();
        let mut agy = reg.get("agy-cli").expect("agy-cli").clone();

        // Attempting to sneak `--dangerously-skip-permissions` into fixed_args must fail validation.
        let mut bad = agy.clone();
        bad.id = "agy-unsafe".into();
        bad.fixed_args.push("--dangerously-skip-permissions".into());
        assert!(matches!(
            reg.register(bad),
            Err(ProviderError::ForbiddenBypassFlag { flag, .. }) if flag.contains("dangerously-skip-permissions")
        ));

        // Partial verification (host_approval + sandbox true, setting_isolation false) still blocks!
        agy.capabilities.host_approval_verified = true;
        agy.capabilities.sandbox_verified = true;
        agy.capabilities.setting_isolation_verified = false;
        agy.rollout_stage = RolloutStage::ReadOnlyStructuredOnly;
        reg.register(agy.clone()).expect("valid profile update");

        let read_only_req = ProviderSelectionRequest {
            requires_tools: false,
            requires_structured_output: true,
            preferred_profile_id: Some("agy-cli".into()),
            ..base_request("blog-evaluator", false)
        };
        assert_eq!(
            reg.check_profile("agy-cli", &read_only_req),
            Err(ProviderRejectionReason::UnverifiedSettingIsolation)
        );

        // Sandbox false alone also blocks!
        agy.capabilities.setting_isolation_verified = true;
        agy.capabilities.sandbox_verified = false;
        reg.register(agy.clone()).expect("valid profile update");
        assert_eq!(reg.check_profile("agy-cli", &read_only_req), Err(ProviderRejectionReason::UnverifiedSandbox));

        // Once all 3 isolation flags pass in Stage 1 (`ReadOnlyStructuredOnly`):
        // read-only role succeeds, side-effecting role (`channel-editor`) is still blocked!
        agy.capabilities.sandbox_verified = true;
        reg.register(agy.clone()).expect("stage 1 update");
        let picked = reg.select(&read_only_req).expect("stage 1 permits read-only evaluator");
        assert_eq!(picked.profile_id, "agy-cli");
        assert!(picked.is_unknown_cli_cost);

        let side_effect_req = ProviderSelectionRequest {
            preferred_profile_id: Some("agy-cli".into()),
            ..base_request("channel-editor", true)
        };
        assert_eq!(
            reg.check_profile("agy-cli", &side_effect_req),
            Err(ProviderRejectionReason::BlockedByRolloutStage(RolloutStage::ReadOnlyStructuredOnly))
        );

        // Stage 2 (`Full`) opens side-effecting roles as well.
        agy.rollout_stage = RolloutStage::Full;
        reg.register(agy).expect("stage 2 update");
        assert_eq!(reg.select(&side_effect_req).expect("stage 2 permits side effects").profile_id, "agy-cli");
    }

    #[test]
    fn pol_budget_02_separates_unknown_cli_cost_and_blocks_cli_under_strict_hard_cap() {
        let mut reg = ProviderRegistry::with_defaults();

        // Non-hard-cap interactive run can select `claude-cli` and marks `is_unknown_cli_cost = true`.
        let mut interactive = base_request("blog-pm", false);
        interactive.preferred_profile_id = Some("claude-cli".into());
        let chosen_cli = reg.select(&interactive).expect("claude-cli allowed without hard cap");
        assert_eq!(chosen_cli.runtime, RuntimeKind::ClaudeCli);
        assert_eq!(chosen_cli.billing_mode.ledger_cost_label(), "unknown (CLI)");
        assert!(chosen_cli.is_unknown_cli_cost);

        // Strict hard-cap run MUST reject `claude-cli` and route to a `MeteredUsd` Direct/Local API profile.
        let mut hard_cap_req = base_request("blog-writer", false);
        hard_cap_req.requires_strict_hard_cap = true;
        assert_eq!(
            reg.check_profile("claude-cli", &hard_cap_req),
            Err(ProviderRejectionReason::UnknownCliCostForbiddenForHardCap)
        );

        let chosen_api = reg.select(&hard_cap_req).expect("MeteredUsd API profile must be selected");
        assert!(chosen_api.runtime.is_api());
        assert_eq!(chosen_api.billing_mode, BillingMode::MeteredUsd);
        assert!(!chosen_api.is_unknown_cli_cost);

        // CLI profile attempting to register as MeteredUsd is rejected at validation time.
        let mut spoofed = reg.get("claude-cli").expect("claude-cli").clone();
        spoofed.id = "spoofed-cli".into();
        spoofed.billing_mode = BillingMode::MeteredUsd;
        assert!(matches!(reg.register(spoofed), Err(ProviderError::InvalidConfiguration { .. })));
    }

    #[test]
    fn pol_budget_05_enforces_data_egress_capabilities_and_author_daily_monthly_quotas() {
        let mut reg = ProviderRegistry::with_defaults();

        // 1. Private manuscript (`LocalOnly`) rejects all cloud providers and selects `local-api`.
        let mut local_only_req = base_request("blog-writer", false);
        local_only_req.data_egress_policy = DataEgressPolicy::LocalOnly;
        assert!(matches!(
            reg.check_profile("claude-cli", &local_only_req),
            Err(ProviderRejectionReason::DataEgressDenied { .. })
        ));
        assert!(matches!(
            reg.check_profile("anthropic-direct", &local_only_req),
            Err(ProviderRejectionReason::DataEgressDenied { .. })
        ));
        let chosen_local = reg.select(&local_only_req).expect("local-api satisfies LocalOnly");
        assert_eq!(chosen_local.provider, ProviderKind::Local);
        assert_eq!(chosen_local.runtime, RuntimeKind::LocalApi);

        // LocalOnly + vision (unsupported by default local-api) fails closed instead of leaking to cloud!
        let mut local_vision = local_only_req.clone();
        local_vision.requires_vision = true;
        assert!(matches!(reg.select(&local_vision), Err(ProviderError::NoEligibleProvider { .. })));

        // Cloud provider attempting to claim `LocalOnly` egress is rejected at registration.
        let mut fake_local = reg.get("openai-direct").expect("openai-direct").clone();
        fake_local.id = "fake-local".into();
        fake_local.data_egress = DataEgressPolicy::LocalOnly;
        assert!(matches!(reg.register(fake_local), Err(ProviderError::InvalidConfiguration { .. })));

        // 2. `ApprovedCloud` with only `[Google]` approved rejects Anthropic/OpenAI and picks `google-direct`.
        let mut google_only = base_request("image-inspector", false);
        google_only.requires_vision = true;
        google_only.approved_providers = Some(vec![ProviderKind::Google]);
        assert_eq!(
            reg.check_profile("anthropic-direct", &google_only),
            Err(ProviderRejectionReason::ProviderNotApproved(ProviderKind::Anthropic))
        );
        let chosen_google = reg.select(&google_only).expect("google-direct supports vision & Google allowlist");
        assert_eq!(chosen_google.provider, ProviderKind::Google);
        assert_eq!(chosen_google.runtime, RuntimeKind::DirectApi);

        // 3. Author daily/monthly quota exhaustion fails closed without falling back to local or cloud APIs.
        let mut over_daily = base_request("blog-writer", false);
        over_daily.estimated_usd = 0.30;
        over_daily.author_quota = Some(AuthorQuotaState {
            author_id: "author-kim".into(),
            daily_spent_usd: 0.80,
            daily_limit_usd: 1.00,
            monthly_spent_usd: 5.00,
            monthly_limit_usd: 20.00,
            daily_used_tokens: 10_000,
            daily_limit_tokens: 100_000,
            monthly_used_tokens: 50_000,
            monthly_limit_tokens: 1_000_000,
        });
        assert!(matches!(
            reg.select(&over_daily),
            Err(ProviderError::AuthorQuotaExceeded { author_id, .. }) if author_id == "author-kim"
        ));

        let mut over_monthly_tokens = base_request("blog-writer", false);
        over_monthly_tokens.estimated_tokens = 25_000;
        over_monthly_tokens.author_quota = Some(AuthorQuotaState {
            author_id: "author-lee".into(),
            daily_spent_usd: 0.10,
            daily_limit_usd: 5.00,
            monthly_spent_usd: 2.00,
            monthly_limit_usd: 20.00,
            daily_used_tokens: 5_000,
            daily_limit_tokens: 100_000,
            monthly_used_tokens: 990_000,
            monthly_limit_tokens: 1_000_000,
        });
        assert!(matches!(
            reg.select(&over_monthly_tokens),
            Err(ProviderError::AuthorQuotaExceeded { author_id, .. }) if author_id == "author-lee"
        ));
    }

    #[test]
    fn adr_009_tracks_model_verification_and_blocks_cli_flag_injection_and_plaintext_secrets() {
        let mut reg = ProviderRegistry::with_defaults();

        // Recording a live catalog failure marks the model `Failed` and blocks selecting it with exact reason.
        reg.record_model_turn_result("openai-direct", "gpt-5.5", Err("model_not_in_accessible_catalog".into()))
            .expect("record failure");

        let mut req = base_request("blog-writer", false);
        req.preferred_profile_id = Some("openai-direct".into());
        req.requested_model = Some("gpt-5.5".into());
        let Err(ProviderError::NoEligibleProvider { rejections, .. }) = reg.select(&req) else {
            panic!("expected failed model rejection");
        };
        assert_eq!(
            rejections[0].1,
            ProviderRejectionReason::ModelUnavailable {
                model_id: "gpt-5.5".into(),
                reason: "model_not_in_accessible_catalog".into(),
            }
        );

        // Recording a live success promotes the model to `Verified` and allows selection.
        reg.record_model_turn_result("openai-direct", "gpt-5.5", Ok(())).expect("record success");
        let selected = reg.select(&req).expect("verified model should be selectable");
        assert_eq!(selected.model_id, "gpt-5.5");

        // CLI flag injection in `requested_model` (`--dangerously-skip-permissions`) is rejected.
        req.requested_model = Some("--dangerously-skip-permissions".into());
        assert!(matches!(reg.select(&req), Err(ProviderError::NoEligibleProvider { .. })));

        // Plaintext API key in `credential_ref` is rejected by POL-SEC-01.
        let mut leaked = reg.get("anthropic-direct").expect("anthropic-direct").clone();
        leaked.id = "leaked-key".into();
        leaked.credential_ref = Some("sk-ant-api03-secret".into());
        assert!(matches!(reg.register(leaked), Err(ProviderError::PlaintextSecretForbidden { .. })));
    }

    #[test]
    fn approve_profile_enables_profile_while_keeping_defaults_fail_closed() {
        let mut reg = ProviderRegistry::with_defaults();
        let req = ProviderSelectionRequest {
            requires_tools: false,
            data_egress_policy: DataEgressPolicy::AnyCloud,
            ..base_request("chat", false)
        };

        for id in ["agy-cli", "codex-cli", "gemini-cli", "opencode-cli"] {
            assert!(reg.check_profile(id, &req).is_err(), "{id} must start fail-closed");
            reg.approve_profile(id).expect("owner approval should succeed");
            assert!(reg.check_profile(id, &req).is_ok(), "{id} must be eligible after owner approval");
        }

        assert!(matches!(reg.approve_profile("nonexistent-cli"), Err(ProviderError::UnknownProfile(_))));
    }

    #[test]
    fn model_for_tier_maps_each_platform_and_skips_failed_models() {
        let mut reg = ProviderRegistry::with_defaults();

        let claude = reg.get("claude-cli").expect("claude-cli");
        assert_eq!(claude.model_for_tier(ModelTier::Reasoning).as_deref(), Some("opus"));
        assert_eq!(claude.model_for_tier(ModelTier::Coding).as_deref(), Some("sonnet"));
        assert_eq!(claude.model_for_tier(ModelTier::Balanced).as_deref(), Some("sonnet"));
        assert_eq!(claude.model_for_tier(ModelTier::Vision).as_deref(), Some("sonnet"));
        assert_eq!(claude.model_for_tier(ModelTier::Fast).as_deref(), Some("haiku"));

        let anth = reg.get("anthropic-direct").expect("anthropic-direct");
        assert_eq!(anth.model_for_tier(ModelTier::Reasoning).as_deref(), Some("claude-opus-5-5"));
        assert_eq!(anth.model_for_tier(ModelTier::Coding).as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(anth.model_for_tier(ModelTier::Fast).as_deref(), Some("claude-haiku-5-5"));

        let agy = reg.get("agy-cli").expect("agy-cli");
        assert_eq!(agy.model_for_tier(ModelTier::Reasoning).as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(agy.model_for_tier(ModelTier::Coding).as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(agy.model_for_tier(ModelTier::Balanced).as_deref(), Some("gemini-4-carbon-high"));
        assert_eq!(agy.model_for_tier(ModelTier::Fast).as_deref(), Some("gemini-4-carbon-low"));

        let openai = reg.get("openai-direct").expect("openai-direct");
        assert_eq!(openai.model_for_tier(ModelTier::Reasoning).as_deref(), Some("gpt-4.1"));
        assert_eq!(openai.model_for_tier(ModelTier::Fast).as_deref(), Some("gpt-4.1-mini"));

        let gemini = reg.get("google-direct").expect("google-direct");
        assert_eq!(gemini.model_for_tier(ModelTier::Reasoning).as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(gemini.model_for_tier(ModelTier::Fast).as_deref(), Some("gemini-3.5-flash-lite"));

        let local = reg.get("local-api").expect("local-api");
        assert_eq!(local.model_for_tier(ModelTier::Coding).as_deref(), Some("qwen2.5-coder:14b"));

        // Marking top Reasoning model as Failed promotes next tier priority.
        reg.record_model_turn_result("agy-cli", "gemini-4-neon-high", Err("quota_exhausted".into())).unwrap();
        let agy = reg.get("agy-cli").expect("agy-cli");
        assert_eq!(agy.model_for_tier(ModelTier::Reasoning).as_deref(), Some("claude-opus-5-5-high"));
        assert_eq!(agy.model_for_tier(ModelTier::Coding).as_deref(), Some("claude-sonnet-5-5-high"));

        // Marking all catalog models Failed returns None.
        reg.record_model_turn_result("google-direct", "gemini-2.5-pro", Err("err".into())).unwrap();
        reg.record_model_turn_result("google-direct", "gemini-3.5-flash-lite", Err("err".into())).unwrap();
        let gemini = reg.get("google-direct").expect("google-direct");
        assert_eq!(gemini.model_for_tier(ModelTier::Reasoning), None);
        assert_eq!(gemini.model_for_tier(ModelTier::Fast), None);
    }

    #[test]
    fn tier_fallback_models_walks_downgrade_chain_deduplicates_and_skips_failed() {
        let mut reg = ProviderRegistry::with_defaults();

        let claude = reg.get("claude-cli").expect("claude-cli");
        assert_eq!(
            claude.tier_fallback_models(ModelTier::Reasoning),
            vec![
                (ModelTier::Reasoning, "opus".to_string()),
                (ModelTier::Balanced, "sonnet".to_string()),
                (ModelTier::Fast, "haiku".to_string()),
            ]
        );

        // Failed sonnet is skipped cleanly without duplicates.
        reg.record_model_turn_result("claude-cli", "sonnet", Err("429".into())).unwrap();
        let claude = reg.get("claude-cli").expect("claude-cli");
        assert_eq!(
            claude.tier_fallback_models(ModelTier::Reasoning),
            vec![(ModelTier::Reasoning, "opus".to_string()), (ModelTier::Fast, "haiku".to_string())]
        );

        // OpenAI deduplicates gpt-4.1 across Reasoning and Balanced.
        let openai = reg.get("openai-direct").expect("openai-direct");
        assert_eq!(
            openai.tier_fallback_models(ModelTier::Reasoning),
            vec![(ModelTier::Reasoning, "gpt-4.1".to_string()), (ModelTier::Fast, "gpt-4.1-mini".to_string())]
        );

        // When top tier fails on google-direct, downgrade chain yields Balanced -> gemini-3.5-flash-lite.
        reg.record_model_turn_result("google-direct", "gemini-2.5-pro", Err("quota".into())).unwrap();
        let gemini = reg.get("google-direct").expect("google-direct");
        assert_eq!(
            gemini.tier_fallback_models(ModelTier::Reasoning),
            vec![(ModelTier::Balanced, "gemini-3.5-flash-lite".to_string())]
        );

        // All models failed yields empty fallback list.
        reg.record_model_turn_result("google-direct", "gemini-3.5-flash-lite", Err("quota".into())).unwrap();
        let gemini = reg.get("google-direct").expect("google-direct");
        assert!(gemini.tier_fallback_models(ModelTier::Reasoning).is_empty());
    }

    #[test]
    fn cross_platform_candidates_enforces_fail_closed_approval_connection_and_exclusion() {
        let mut reg = ProviderRegistry::with_defaults();
        let req = base_request("developer", true);

        // By default, agy-cli and codex-cli are unapproved (`BlockedUnverified`), while claude-cli and
        // anthropic-direct / openai-direct are approved.
        let connected: HashSet<String> =
            ["claude-cli".to_string(), "agy-cli".to_string(), "codex-cli".to_string(), "openai-direct".to_string()]
                .into_iter()
                .collect();
        let priority = vec![
            "claude-cli".to_string(),
            "agy-cli".to_string(),
            "anthropic-direct".to_string(),
            "openai-direct".to_string(),
            "codex-cli".to_string(),
        ];

        // Excludes self (`claude-cli`), blocks unapproved (`agy-cli`, `codex-cli`), blocks disconnected (`anthropic-direct`).
        let candidates = reg.cross_platform_candidates("claude-cli", &priority, &connected, &req);
        let ids: Vec<&str> = candidates.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["openai-direct"]);

        // Once Owner approves `agy-cli`, it appears ahead of `openai-direct` according to priority_order.
        reg.approve_profile("agy-cli").expect("approve agy-cli");
        let candidates = reg.cross_platform_candidates("claude-cli", &priority, &connected, &req);
        let ids: Vec<&str> = candidates.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["agy-cli", "openai-direct"]);

        // Strict hard-cap blocks CLI profiles even if approved and connected.
        let mut strict_req = req.clone();
        strict_req.requires_strict_hard_cap = true;
        let strict_candidates = reg.cross_platform_candidates("claude-cli", &priority, &connected, &strict_req);
        let strict_ids: Vec<&str> = strict_candidates.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(strict_ids, vec!["openai-direct"]);
    }
}
