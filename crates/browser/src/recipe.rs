//! Programming-by-Demonstration (PbD) version-pinned recipe recorder and Fail-Closed executor.
//!
//! Enforces:
//! - Automatic redaction of sensitive values during recording and validation (POL-SEC-01).
//! - Prohibition of ephemeral `@ref` selectors; only stable accessibility selectors are persisted.
//! - Version-pinned `workflow.json` + `tests.json` serialization and validation.
//! - Fail-Closed execution when an accessibility selector matches `0` or `> 1` elements.
//! - Editor body overwrite regression guard (`Ctrl+A` / `Cmd+A` / `Meta+A` blocked; `Home` + `Shift+End` allowed).

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt;

/// Deterministic placeholder written in place of any detected secret value.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Current `workflow.json` schema version.
pub const WORKFLOW_SCHEMA_VERSION: u32 = 1;

const SENSITIVE_FIELD_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "cookie",
    "auth",
    "otp",
    "totp",
    "2fa",
    "mfa",
    "email",
    "e-mail",
    "api_key",
    "apikey",
    "api-key",
    "session",
    "credit",
    "card",
    "cvv",
    "cvc",
    "ssn",
    "pin",
    "bearer",
    "private_key",
    "private-key",
    "access_key",
];

/// Structured error returned by the PbD recorder, validator, and Fail-Closed executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipeError {
    InvalidState(String),
    EphemeralRefForbidden { selector: String },
    InvalidSelector { reason: String },
    UnredactedSecret { step_index: usize },
    MissingPinnedVersion,
    VersionMismatch { workflow_version: String, tests_version: String },
    UnsafeUrl { step_index: usize, url: String, reason: String },
    OriginNotAllowed { step_index: usize, url: String },
    ForbiddenEditorOverwrite { step_index: usize, key: String },
    SelectorNotFound { step_index: usize, selector: String },
    AmbiguousSelector { step_index: usize, count: usize, selector: String },
    SerializationError(String),
    RuntimeError { step_index: usize, message: String },
    FixtureMismatch { fixture: String, expected_steps: usize, actual_steps: usize },
}

impl fmt::Display for RecipeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidState(msg) => write!(f, "invalid recorder state: {msg}"),
            Self::EphemeralRefForbidden { selector } => {
                write!(f, "ephemeral @ref selector is forbidden in recipes: {selector}")
            }
            Self::InvalidSelector { reason } => write!(f, "invalid accessibility selector: {reason}"),
            Self::UnredactedSecret { step_index } => {
                write!(f, "step {step_index} contains an unredacted sensitive value")
            }
            Self::MissingPinnedVersion => write!(f, "recipe must specify a non-empty pinned version"),
            Self::VersionMismatch { workflow_version, tests_version } => write!(
                f,
                "version lock mismatch: workflow.json is '{workflow_version}' but tests.json is '{tests_version}'"
            ),
            Self::UnsafeUrl { step_index, url, reason } => {
                write!(f, "step {step_index} has unsafe URL '{url}': {reason}")
            }
            Self::OriginNotAllowed { step_index, url } => {
                write!(f, "step {step_index} URL '{url}' is not in recipe allowed_origins")
            }
            Self::ForbiddenEditorOverwrite { step_index, key } => {
                write!(f, "step {step_index} blocked by editor overwrite regression guard: forbidden key '{key}'")
            }
            Self::SelectorNotFound { step_index, selector } => {
                write!(f, "step {step_index} fail-closed: selector not found ({selector})")
            }
            Self::AmbiguousSelector { step_index, count, selector } => {
                write!(f, "step {step_index} fail-closed: ambiguous selector matched {count} elements ({selector})")
            }
            Self::SerializationError(msg) => write!(f, "recipe JSON error: {msg}"),
            Self::RuntimeError { step_index, message } => {
                write!(f, "step {step_index} runtime error: {message}")
            }
            Self::FixtureMismatch { fixture, expected_steps, actual_steps } => {
                write!(f, "fixture '{fixture}' expected {expected_steps} executed steps, got {actual_steps}")
            }
        }
    }
}

impl std::error::Error for RecipeError {}

/// Returns `true` if `raw` looks like an ephemeral browser snapshot ref (e.g. `@e12`, `@ref:3`, `ref=e12`, `@42`).
pub fn is_ephemeral_ref(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('@') {
        if rest.is_empty() {
            return false;
        }
        if rest.starts_with("ref:") || rest.starts_with("ref=") || rest == "ref" {
            return true;
        }
        // `@123` or `@e12` / `@el12`
        if rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
        let mut chars = rest.chars();
        if let Some(first) = chars.next()
            && first.is_ascii_alphabetic()
            && chars.as_str().chars().all(|c| c.is_ascii_digit())
            && !chars.as_str().is_empty()
        {
            return true;
        }
    }
    if lower.starts_with("ref=") || lower.starts_with("ref:") {
        return true;
    }
    // Also catch embedded `@e12` / `@ref:3` tokens inside composite selector strings.
    trimmed.split_whitespace().any(|tok| {
        let t = tok.to_ascii_lowercase();
        t.starts_with("@ref:")
            || t.starts_with("@ref=")
            || t.starts_with("ref=")
            || t.starts_with("ref:")
            || (t.starts_with('@')
                && t.len() >= 2
                && t[1..].chars().any(|c| c.is_ascii_digit())
                && t[1..].chars().all(|c| c.is_ascii_alphanumeric()))
    })
}

/// Returns `true` if a field name, label, or hint indicates a sensitive input.
pub fn is_sensitive_field(hint: &str) -> bool {
    let lower = hint.to_ascii_lowercase();
    SENSITIVE_FIELD_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

/// Returns `true` if `text` contains a secret-like literal (Bearer/JWT/API key, cookie header, email, credit card).
pub fn contains_sensitive_value(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == REDACTED_PLACEHOLDER {
        return false;
    }
    // Parameterized template slot like `{{title}}` is safe.
    if trimmed.starts_with("{{") && trimmed.ends_with("}}") && trimmed.len() > 4 {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("bearer ")
        || lower.starts_with("cookie:")
        || lower.starts_with("set-cookie:")
        || lower.contains("session_id=")
        || lower.contains("sessionid=")
        || lower.contains("access_token=")
        || lower.contains("refresh_token=")
    {
        return true;
    }

    // Known API key / token prefixes.
    for token in trimmed.split(|c: char| c.is_whitespace() || c == ';' || c == ',' || c == '"' || c == '\'') {
        if token.starts_with("sk-")
            || token.starts_with("ghp_")
            || token.starts_with("gho_")
            || token.starts_with("ghu_")
            || token.starts_with("AKIA")
            || token.starts_with("AIza")
            || token.starts_with("xoxb-")
            || token.starts_with("xoxp-")
        {
            return true;
        }
        // JWT shape: header.payload.signature starting with `eyJ`
        if token.starts_with("eyJ") && token.matches('.').count() == 2 && token.len() >= 20 {
            return true;
        }
        // Email address pattern: local@domain.tld
        if is_email_like(token) {
            return true;
        }
    }

    // Credit card number heuristic: 13..=19 digits with optional spaces or hyphens.
    is_card_number_like(trimmed)
}

fn is_email_like(token: &str) -> bool {
    let Some((local, domain)) = token.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    let Some((host, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    !host.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

fn is_card_number_like(text: &str) -> bool {
    if !text.chars().all(|c| c.is_ascii_digit() || c == ' ' || c == '-') {
        return false;
    }
    let digits = text.chars().filter(char::is_ascii_digit).count();
    (13..=19).contains(&digits)
}

fn is_otp_like(text: &str) -> bool {
    let trimmed = text.trim();
    (4..=8).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_digit())
}

/// Redacts sensitive values based on both field context and value patterns.
pub fn redact_sensitive_value(value: &str, field_hint: Option<&str>) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == REDACTED_PLACEHOLDER {
        return value.to_string();
    }
    if trimmed.starts_with("{{") && trimmed.ends_with("}}") && trimmed.len() > 4 {
        return value.to_string();
    }
    if let Some(hint) = field_hint
        && (is_sensitive_field(hint) || (hint.to_ascii_lowercase().contains("code") && is_otp_like(trimmed)))
    {
        return REDACTED_PLACEHOLDER.to_string();
    }
    if contains_sensitive_value(value) {
        return REDACTED_PLACEHOLDER.to_string();
    }
    value.to_string()
}

/// Returns `true` if the key chord would trigger a full-editor select-all (`Ctrl+A` / `Cmd+A` / `Meta+A`).
///
/// Safe line/caption selection chords such as `Home`, `Shift+End`, `Shift+Home` return `false`.
pub fn is_forbidden_select_all_key(key: &str) -> bool {
    let normalized = key.trim().to_ascii_lowercase().replace(' ', "");
    if normalized == "selectall" || normalized == "select_all" || normalized == "select-all" {
        return true;
    }
    let parts: Vec<&str> = normalized.split('+').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return false;
    }
    let has_primary_modifier =
        parts.iter().any(|p| matches!(*p, "ctrl" | "control" | "cmd" | "command" | "meta" | "super"));
    let has_a_key = parts.iter().any(|p| matches!(*p, "a" | "keya"));
    has_primary_modifier && has_a_key
}

/// Stable accessibility selector persisted in `workflow.json`.
///
/// Ephemeral `@ref` tokens are strictly rejected.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccessibilitySelector {
    pub role: Option<String>,
    pub name: Option<String>,
    pub label: Option<String>,
    pub test_id: Option<String>,
    pub exact: bool,
}

impl AccessibilitySelector {
    pub fn by_role_name(role: impl Into<String>, name: impl Into<String>) -> Self {
        Self { role: Some(role.into()), name: Some(name.into()), label: None, test_id: None, exact: true }
    }

    pub fn by_label(label: impl Into<String>) -> Self {
        Self { role: None, name: None, label: Some(label.into()), test_id: None, exact: true }
    }

    pub fn by_test_id(test_id: impl Into<String>) -> Self {
        Self { role: None, name: None, label: None, test_id: Some(test_id.into()), exact: true }
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(role) = &self.role {
            parts.push(format!("role={role}"));
        }
        if let Some(name) = &self.name {
            parts.push(format!("name={name}"));
        }
        if let Some(label) = &self.label {
            parts.push(format!("label={label}"));
        }
        if let Some(test_id) = &self.test_id {
            parts.push(format!("test_id={test_id}"));
        }
        parts.join(", ")
    }

    pub fn validate(&self) -> Result<(), RecipeError> {
        let fields = [self.role.as_deref(), self.name.as_deref(), self.label.as_deref(), self.test_id.as_deref()];
        let mut has_locator = false;
        for field in fields.into_iter().flatten() {
            let trimmed = field.trim();
            if !trimmed.is_empty() {
                has_locator = true;
            }
            if is_ephemeral_ref(trimmed) {
                return Err(RecipeError::EphemeralRefForbidden { selector: trimmed.to_string() });
            }
        }
        if !has_locator {
            return Err(RecipeError::InvalidSelector {
                reason: "at least one of role, name, label, or test_id must be non-empty".into(),
            });
        }
        Ok(())
    }

    fn is_sensitive_context(&self) -> bool {
        [self.name.as_deref(), self.label.as_deref(), self.test_id.as_deref()]
            .into_iter()
            .flatten()
            .any(is_sensitive_field)
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        if let Some(role) = &self.role {
            map.insert("role".into(), json!(role));
        }
        if let Some(name) = &self.name {
            map.insert("name".into(), json!(name));
        }
        if let Some(label) = &self.label {
            map.insert("label".into(), json!(label));
        }
        if let Some(test_id) = &self.test_id {
            map.insert("test_id".into(), json!(test_id));
        }
        map.insert("exact".into(), json!(self.exact));
        Value::Object(map)
    }

    pub fn from_json(value: &Value) -> Result<Self, RecipeError> {
        let obj =
            value.as_object().ok_or_else(|| RecipeError::SerializationError("selector must be an object".into()))?;
        Ok(Self {
            role: opt_string(obj, "role")?,
            name: opt_string(obj, "name")?,
            label: opt_string(obj, "label")?,
            test_id: opt_string(obj, "test_id")?,
            exact: obj.get("exact").and_then(Value::as_bool).unwrap_or(true),
        })
    }
}

/// Deterministic recipe step persisted in `workflow.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipeStep {
    Goto { url: String },
    Click { selector: AccessibilitySelector },
    Fill { selector: AccessibilitySelector, value: String, field_hint: Option<String> },
    Press { key: String, selector: Option<AccessibilitySelector> },
    WaitFor { selector: AccessibilitySelector, timeout_ms: u64 },
}

impl RecipeStep {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Goto { url } => json!({ "op": "goto", "url": url }),
            Self::Click { selector } => json!({ "op": "click", "selector": selector.to_json() }),
            Self::Fill { selector, value, field_hint } => {
                let mut map = Map::new();
                map.insert("op".into(), json!("fill"));
                map.insert("selector".into(), selector.to_json());
                map.insert("value".into(), json!(value));
                if let Some(hint) = field_hint {
                    map.insert("field_hint".into(), json!(hint));
                }
                Value::Object(map)
            }
            Self::Press { key, selector } => {
                let mut map = Map::new();
                map.insert("op".into(), json!("press"));
                map.insert("key".into(), json!(key));
                if let Some(sel) = selector {
                    map.insert("selector".into(), sel.to_json());
                }
                Value::Object(map)
            }
            Self::WaitFor { selector, timeout_ms } => json!({
                "op": "wait_for",
                "selector": selector.to_json(),
                "timeout_ms": timeout_ms,
            }),
        }
    }

    pub fn from_json(value: &Value) -> Result<Self, RecipeError> {
        let obj = value.as_object().ok_or_else(|| RecipeError::SerializationError("step must be an object".into()))?;
        let op = req_string(obj, "op")?;
        match op.as_str() {
            "goto" => Ok(Self::Goto { url: req_string(obj, "url")? }),
            "click" => Ok(Self::Click { selector: AccessibilitySelector::from_json(req_field(obj, "selector")?)? }),
            "fill" => Ok(Self::Fill {
                selector: AccessibilitySelector::from_json(req_field(obj, "selector")?)?,
                value: req_string(obj, "value")?,
                field_hint: opt_string(obj, "field_hint")?,
            }),
            "press" => {
                let selector = match obj.get("selector") {
                    Some(v) if !v.is_null() => Some(AccessibilitySelector::from_json(v)?),
                    _ => None,
                };
                Ok(Self::Press { key: req_string(obj, "key")?, selector })
            }
            "wait_for" => Ok(Self::WaitFor {
                selector: AccessibilitySelector::from_json(req_field(obj, "selector")?)?,
                timeout_ms: obj.get("timeout_ms").and_then(Value::as_u64).unwrap_or(5_000),
            }),
            other => Err(RecipeError::SerializationError(format!("unknown step op: {other}"))),
        }
    }
}

/// Version-pinned `workflow.json` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowSpec {
    pub schema_version: u32,
    pub recipe_id: String,
    pub version: String,
    pub channel: String,
    pub allowed_origins: Vec<String>,
    pub steps: Vec<RecipeStep>,
    pub integrity_hash: String,
}

impl WorkflowSpec {
    /// Computes a deterministic 64-bit FNV-1a hex integrity digest over version + canonical steps.
    pub fn compute_integrity_hash(version: &str, steps: &[RecipeStep]) -> String {
        let canonical = json!({
            "version": version,
            "steps": steps.iter().map(RecipeStep::to_json).collect::<Vec<_>>(),
        })
        .to_string();
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in canonical.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("fnv1a64:{hash:016x}")
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema_version": self.schema_version,
            "recipe_id": self.recipe_id,
            "version": self.version,
            "channel": self.channel,
            "allowed_origins": self.allowed_origins,
            "steps": self.steps.iter().map(RecipeStep::to_json).collect::<Vec<_>>(),
            "integrity_hash": self.integrity_hash,
        })
    }

    pub fn from_json(value: &Value) -> Result<Self, RecipeError> {
        let obj = value
            .as_object()
            .ok_or_else(|| RecipeError::SerializationError("workflow.json must be an object".into()))?;
        let schema_version = obj
            .get("schema_version")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(WORKFLOW_SCHEMA_VERSION);
        let recipe_id = req_string(obj, "recipe_id")?;
        let version = req_string(obj, "version")?;
        let channel = req_string(obj, "channel")?;
        let allowed_origins = match obj.get("allowed_origins") {
            Some(Value::Array(arr)) => arr
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(ToString::to_string)
                        .ok_or_else(|| RecipeError::SerializationError("allowed_origins must be strings".into()))
                })
                .collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
            Some(_) => return Err(RecipeError::SerializationError("allowed_origins must be an array".into())),
        };
        let steps_arr = req_field(obj, "steps")?
            .as_array()
            .ok_or_else(|| RecipeError::SerializationError("steps must be an array".into()))?;
        let steps = steps_arr.iter().map(RecipeStep::from_json).collect::<Result<Vec<_>, _>>()?;
        let integrity_hash =
            opt_string(obj, "integrity_hash")?.unwrap_or_else(|| Self::compute_integrity_hash(&version, &steps));
        Ok(Self { schema_version, recipe_id, version, channel, allowed_origins, steps, integrity_hash })
    }
}

/// Regression guards enforced on every recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegressionGuards {
    pub forbid_select_all_overwrite: bool,
    pub forbid_ephemeral_refs: bool,
    pub require_unique_selector_match: bool,
}

impl Default for RegressionGuards {
    fn default() -> Self {
        Self { forbid_select_all_overwrite: true, forbid_ephemeral_refs: true, require_unique_selector_match: true }
    }
}

impl RegressionGuards {
    pub fn to_json(&self) -> Value {
        json!({
            "forbid_select_all_overwrite": self.forbid_select_all_overwrite,
            "forbid_ephemeral_refs": self.forbid_ephemeral_refs,
            "require_unique_selector_match": self.require_unique_selector_match,
        })
    }

    pub fn from_json(value: &Value) -> Result<Self, RecipeError> {
        let obj = value
            .as_object()
            .ok_or_else(|| RecipeError::SerializationError("regression_guards must be an object".into()))?;
        Ok(Self {
            forbid_select_all_overwrite: obj
                .get("forbid_select_all_overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            forbid_ephemeral_refs: obj.get("forbid_ephemeral_refs").and_then(Value::as_bool).unwrap_or(true),
            require_unique_selector_match: obj
                .get("require_unique_selector_match")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        })
    }
}

/// Replay fixture stored in `tests.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeFixture {
    pub name: String,
    pub inputs: BTreeMap<String, String>,
    pub expected_step_count: usize,
}

impl RecipeFixture {
    pub fn to_json(&self) -> Value {
        let mut inputs_map = Map::new();
        for (k, v) in &self.inputs {
            inputs_map.insert(k.clone(), json!(v));
        }
        json!({
            "name": self.name,
            "inputs": Value::Object(inputs_map),
            "expected_step_count": self.expected_step_count,
        })
    }

    pub fn from_json(value: &Value) -> Result<Self, RecipeError> {
        let obj =
            value.as_object().ok_or_else(|| RecipeError::SerializationError("fixture must be an object".into()))?;
        let name = req_string(obj, "name")?;
        let mut inputs = BTreeMap::new();
        if let Some(Value::Object(map)) = obj.get("inputs") {
            for (k, v) in map {
                let s = v
                    .as_str()
                    .ok_or_else(|| RecipeError::SerializationError("fixture input values must be strings".into()))?;
                inputs.insert(k.clone(), s.to_string());
            }
        }
        let expected_step_count =
            obj.get("expected_step_count").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        Ok(Self { name, inputs, expected_step_count })
    }
}

/// Version-locked `tests.json` payload paired with `workflow.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeTests {
    pub workflow_version: String,
    pub fixtures: Vec<RecipeFixture>,
    pub regression_guards: RegressionGuards,
}

impl RecipeTests {
    pub fn to_json(&self) -> Value {
        json!({
            "workflow_version": self.workflow_version,
            "fixtures": self.fixtures.iter().map(RecipeFixture::to_json).collect::<Vec<_>>(),
            "regression_guards": self.regression_guards.to_json(),
        })
    }

    pub fn from_json(value: &Value) -> Result<Self, RecipeError> {
        let obj =
            value.as_object().ok_or_else(|| RecipeError::SerializationError("tests.json must be an object".into()))?;
        let workflow_version = req_string(obj, "workflow_version")?;
        let fixtures = match obj.get("fixtures") {
            Some(Value::Array(arr)) => arr.iter().map(RecipeFixture::from_json).collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
            Some(_) => return Err(RecipeError::SerializationError("fixtures must be an array".into())),
        };
        let regression_guards = match obj.get("regression_guards") {
            Some(v) => RegressionGuards::from_json(v)?,
            None => RegressionGuards::default(),
        };
        Ok(Self { workflow_version, fixtures, regression_guards })
    }
}

/// Complete version-pinned recipe bundle (`workflow.json` + `tests.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeSpec {
    pub workflow: WorkflowSpec,
    pub tests: RecipeTests,
}

impl RecipeSpec {
    pub fn to_workflow_json(&self) -> Value {
        self.workflow.to_json()
    }

    pub fn from_workflow_json(value: &Value) -> Result<WorkflowSpec, RecipeError> {
        WorkflowSpec::from_json(value)
    }

    pub fn to_tests_json(&self) -> Value {
        self.tests.to_json()
    }

    pub fn from_tests_json(value: &Value) -> Result<RecipeTests, RecipeError> {
        RecipeTests::from_json(value)
    }

    /// Validates the recipe under the default strict URL policy (loopback disallowed).
    pub fn validate(&self) -> Result<(), RecipeError> {
        self.validate_with_policy(false)
    }

    /// Validates version pinning, selector stability, secret redaction, URL safety, and regression guards.
    pub fn validate_with_policy(&self, allow_loopback: bool) -> Result<(), RecipeError> {
        if self.workflow.version.trim().is_empty() {
            return Err(RecipeError::MissingPinnedVersion);
        }
        if self.workflow.version != self.tests.workflow_version {
            return Err(RecipeError::VersionMismatch {
                workflow_version: self.workflow.version.clone(),
                tests_version: self.tests.workflow_version.clone(),
            });
        }

        for (step_index, step) in self.workflow.steps.iter().enumerate() {
            match step {
                RecipeStep::Goto { url } => {
                    crate::check_url_with_policy(url, allow_loopback).map_err(|reason| RecipeError::UnsafeUrl {
                        step_index,
                        url: url.clone(),
                        reason,
                    })?;
                    if !self.workflow.allowed_origins.is_empty()
                        && !self.workflow.allowed_origins.iter().any(|origin| url.starts_with(origin.as_str()))
                    {
                        return Err(RecipeError::OriginNotAllowed { step_index, url: url.clone() });
                    }
                }
                RecipeStep::Click { selector } => {
                    selector.validate()?;
                }
                RecipeStep::Fill { selector, value, field_hint } => {
                    selector.validate()?;
                    let sensitive_context =
                        selector.is_sensitive_context() || field_hint.as_deref().is_some_and(is_sensitive_field);
                    if contains_sensitive_value(value)
                        || (sensitive_context
                            && !value.is_empty()
                            && value != REDACTED_PLACEHOLDER
                            && !(value.starts_with("{{") && value.ends_with("}}")))
                    {
                        return Err(RecipeError::UnredactedSecret { step_index });
                    }
                }
                RecipeStep::Press { key, selector } => {
                    if let Some(sel) = selector {
                        sel.validate()?;
                    }
                    if is_forbidden_select_all_key(key) {
                        return Err(RecipeError::ForbiddenEditorOverwrite { step_index, key: key.clone() });
                    }
                }
                RecipeStep::WaitFor { selector, .. } => {
                    selector.validate()?;
                }
            }
        }

        Ok(())
    }
}

/// Raw user-demonstrated action fed into [`RecipeRecorder`] during a teaching session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordedAction {
    Goto { url: String },
    Click { selector: AccessibilitySelector },
    Fill { selector: AccessibilitySelector, value: String, field_hint: Option<String> },
    Press { key: String, selector: Option<AccessibilitySelector> },
    WaitFor { selector: AccessibilitySelector, timeout_ms: u64 },
}

/// Lifecycle state of [`RecipeRecorder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderState {
    Idle,
    Teaching,
}

/// PbD recorder (`StartTeaching` / `StopTeaching`) that produces a version-pinned [`RecipeSpec`]
/// with zero LLM calls, automatic secret redaction, and strict `@ref` rejection.
#[derive(Debug, Clone)]
pub struct RecipeRecorder {
    state: RecorderState,
    recipe_id: String,
    version: String,
    channel: String,
    allowed_origins: Vec<String>,
    steps: Vec<RecipeStep>,
    redacted_count: usize,
}

impl Default for RecipeRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl RecipeRecorder {
    pub fn new() -> Self {
        Self {
            state: RecorderState::Idle,
            recipe_id: String::new(),
            version: String::new(),
            channel: String::new(),
            allowed_origins: Vec::new(),
            steps: Vec::new(),
            redacted_count: 0,
        }
    }

    pub fn state(&self) -> RecorderState {
        self.state
    }

    pub fn redacted_count(&self) -> usize {
        self.redacted_count
    }

    /// Starts a PbD teaching session (`StartTeaching`).
    pub fn start_teaching(
        &mut self,
        recipe_id: impl Into<String>,
        version: impl Into<String>,
        channel: impl Into<String>,
        allowed_origins: Vec<String>,
    ) -> Result<(), RecipeError> {
        if self.state == RecorderState::Teaching {
            return Err(RecipeError::InvalidState("teaching session already active".into()));
        }
        let version = version.into();
        if version.trim().is_empty() {
            return Err(RecipeError::MissingPinnedVersion);
        }
        self.recipe_id = recipe_id.into();
        self.version = version;
        self.channel = channel.into();
        self.allowed_origins = allowed_origins;
        self.steps.clear();
        self.redacted_count = 0;
        self.state = RecorderState::Teaching;
        Ok(())
    }

    /// Records a single demonstrated action, redacting secrets and rejecting `@ref` selectors
    /// and forbidden select-all overwrite chords.
    pub fn record(&mut self, action: RecordedAction) -> Result<(), RecipeError> {
        if self.state != RecorderState::Teaching {
            return Err(RecipeError::InvalidState("cannot record action while not in Teaching state".into()));
        }
        let step_index = self.steps.len();
        let step = match action {
            RecordedAction::Goto { url } => {
                crate::check_url_with_policy(&url, false).map_err(|reason| RecipeError::UnsafeUrl {
                    step_index,
                    url: url.clone(),
                    reason,
                })?;
                RecipeStep::Goto { url }
            }
            RecordedAction::Click { selector } => {
                selector.validate()?;
                RecipeStep::Click { selector }
            }
            RecordedAction::Fill { selector, value, field_hint } => {
                selector.validate()?;
                let effective_hint = field_hint
                    .as_deref()
                    .or(selector.label.as_deref())
                    .or(selector.name.as_deref())
                    .or(selector.test_id.as_deref());
                let sanitized = redact_sensitive_value(&value, effective_hint);
                if sanitized == REDACTED_PLACEHOLDER && value != REDACTED_PLACEHOLDER {
                    self.redacted_count += 1;
                }
                RecipeStep::Fill { selector, value: sanitized, field_hint }
            }
            RecordedAction::Press { key, selector } => {
                if let Some(sel) = &selector {
                    sel.validate()?;
                }
                if is_forbidden_select_all_key(&key) {
                    return Err(RecipeError::ForbiddenEditorOverwrite { step_index, key });
                }
                RecipeStep::Press { key, selector }
            }
            RecordedAction::WaitFor { selector, timeout_ms } => {
                selector.validate()?;
                RecipeStep::WaitFor { selector, timeout_ms }
            }
        };
        self.steps.push(step);
        Ok(())
    }

    /// Stops the PbD teaching session (`StopTeaching`) and emits a validated, version-pinned [`RecipeSpec`].
    pub fn stop_teaching(&mut self, fixtures: Vec<RecipeFixture>) -> Result<RecipeSpec, RecipeError> {
        if self.state != RecorderState::Teaching {
            return Err(RecipeError::InvalidState("no active teaching session to stop".into()));
        }
        self.state = RecorderState::Idle;
        let steps = std::mem::take(&mut self.steps);
        let integrity_hash = WorkflowSpec::compute_integrity_hash(&self.version, &steps);
        let workflow = WorkflowSpec {
            schema_version: WORKFLOW_SCHEMA_VERSION,
            recipe_id: std::mem::take(&mut self.recipe_id),
            version: self.version.clone(),
            channel: std::mem::take(&mut self.channel),
            allowed_origins: std::mem::take(&mut self.allowed_origins),
            steps,
            integrity_hash,
        };
        let tests = RecipeTests {
            workflow_version: std::mem::take(&mut self.version),
            fixtures,
            regression_guards: RegressionGuards::default(),
        };
        let spec = RecipeSpec { workflow, tests };
        spec.validate()?;
        Ok(spec)
    }
}

/// Abstraction over the browser/DOM driver so [`RecipeExecutor`] can be tested deterministically.
pub trait RecipeRuntime {
    /// Returns the exact number of elements matching `selector` in the current accessibility tree.
    fn resolve_selector(&self, selector: &AccessibilitySelector) -> Result<usize, String>;
    fn goto(&mut self, url: &str) -> Result<(), String>;
    fn click(&mut self, selector: &AccessibilitySelector) -> Result<(), String>;
    fn fill(&mut self, selector: &AccessibilitySelector, value: &str) -> Result<(), String>;
    fn press(&mut self, key: &str, selector: Option<&AccessibilitySelector>) -> Result<(), String>;
    fn wait_for(&mut self, selector: &AccessibilitySelector, timeout_ms: u64) -> Result<(), String>;
}

/// Execution summary for a single recipe run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionReport {
    pub recipe_id: String,
    pub version: String,
    pub executed_steps: usize,
}

/// Execution summary for a single `tests.json` fixture replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixtureReport {
    pub fixture_name: String,
    pub executed_steps: usize,
}

/// Deterministic, Fail-Closed recipe executor.
#[derive(Debug, Clone, Default)]
pub struct RecipeExecutor {
    pub allow_loopback: bool,
}

impl RecipeExecutor {
    pub fn new() -> Self {
        Self { allow_loopback: false }
    }

    /// Executes `spec` against `runtime` with Fail-Closed selector uniqueness (`count == 1`)
    /// and editor overwrite regression guards.
    pub fn execute<R: RecipeRuntime>(
        &self,
        spec: &RecipeSpec,
        runtime: &mut R,
        inputs: &BTreeMap<String, String>,
    ) -> Result<ExecutionReport, RecipeError> {
        spec.validate_with_policy(self.allow_loopback)?;

        for (step_index, step) in spec.workflow.steps.iter().enumerate() {
            match step {
                RecipeStep::Goto { url } => {
                    runtime.goto(url).map_err(|message| RecipeError::RuntimeError { step_index, message })?;
                }
                RecipeStep::Click { selector } => {
                    ensure_unique_selector(runtime, selector, step_index)?;
                    runtime.click(selector).map_err(|message| RecipeError::RuntimeError { step_index, message })?;
                }
                RecipeStep::Fill { selector, value, .. } => {
                    ensure_unique_selector(runtime, selector, step_index)?;
                    let resolved_value = resolve_template_value(value, inputs);
                    runtime
                        .fill(selector, &resolved_value)
                        .map_err(|message| RecipeError::RuntimeError { step_index, message })?;
                }
                RecipeStep::Press { key, selector } => {
                    if is_forbidden_select_all_key(key) {
                        return Err(RecipeError::ForbiddenEditorOverwrite { step_index, key: key.clone() });
                    }
                    if let Some(sel) = selector {
                        ensure_unique_selector(runtime, sel, step_index)?;
                    }
                    runtime
                        .press(key, selector.as_ref())
                        .map_err(|message| RecipeError::RuntimeError { step_index, message })?;
                }
                RecipeStep::WaitFor { selector, timeout_ms } => {
                    ensure_unique_selector(runtime, selector, step_index)?;
                    runtime
                        .wait_for(selector, *timeout_ms)
                        .map_err(|message| RecipeError::RuntimeError { step_index, message })?;
                }
            }
        }

        Ok(ExecutionReport {
            recipe_id: spec.workflow.recipe_id.clone(),
            version: spec.workflow.version.clone(),
            executed_steps: spec.workflow.steps.len(),
        })
    }

    /// Replays all fixtures defined in `spec.tests.fixtures` using a fresh runtime per fixture.
    pub fn run_fixtures<R, F>(&self, spec: &RecipeSpec, mut make_runtime: F) -> Result<Vec<FixtureReport>, RecipeError>
    where
        R: RecipeRuntime,
        F: FnMut(&RecipeFixture) -> R,
    {
        spec.validate_with_policy(self.allow_loopback)?;
        let mut reports = Vec::with_capacity(spec.tests.fixtures.len());
        for fixture in &spec.tests.fixtures {
            let mut runtime = make_runtime(fixture);
            let report = self.execute(spec, &mut runtime, &fixture.inputs)?;
            if fixture.expected_step_count > 0 && report.executed_steps != fixture.expected_step_count {
                return Err(RecipeError::FixtureMismatch {
                    fixture: fixture.name.clone(),
                    expected_steps: fixture.expected_step_count,
                    actual_steps: report.executed_steps,
                });
            }
            reports.push(FixtureReport { fixture_name: fixture.name.clone(), executed_steps: report.executed_steps });
        }
        Ok(reports)
    }
}

fn ensure_unique_selector<R: RecipeRuntime>(
    runtime: &R,
    selector: &AccessibilitySelector,
    step_index: usize,
) -> Result<(), RecipeError> {
    let count =
        runtime.resolve_selector(selector).map_err(|message| RecipeError::RuntimeError { step_index, message })?;
    match count {
        0 => Err(RecipeError::SelectorNotFound { step_index, selector: selector.describe() }),
        1 => Ok(()),
        n => Err(RecipeError::AmbiguousSelector { step_index, count: n, selector: selector.describe() }),
    }
}

fn resolve_template_value(template: &str, inputs: &BTreeMap<String, String>) -> String {
    let trimmed = template.trim();
    if let Some(inner) = trimmed.strip_prefix("{{").and_then(|s| s.strip_suffix("}}")) {
        let key = inner.trim();
        if let Some(val) = inputs.get(key) {
            return val.clone();
        }
    }
    template.to_string()
}

fn req_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a Value, RecipeError> {
    obj.get(key).ok_or_else(|| RecipeError::SerializationError(format!("missing required field '{key}'")))
}

fn req_string(obj: &Map<String, Value>, key: &str) -> Result<String, RecipeError> {
    req_field(obj, key)?
        .as_str()
        .map(ToString::to_string)
        .ok_or_else(|| RecipeError::SerializationError(format!("field '{key}' must be a string")))
}

fn opt_string(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, RecipeError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(RecipeError::SerializationError(format!("field '{key}' must be a string"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Debug, Default)]
    struct MockRuntime {
        counts: HashMap<String, usize>,
        dispatched: Vec<String>,
    }

    impl MockRuntime {
        fn with_count(mut self, selector: &AccessibilitySelector, count: usize) -> Self {
            self.counts.insert(selector.describe(), count);
            self
        }
    }

    impl RecipeRuntime for MockRuntime {
        fn resolve_selector(&self, selector: &AccessibilitySelector) -> Result<usize, String> {
            Ok(*self.counts.get(&selector.describe()).unwrap_or(&0))
        }

        fn goto(&mut self, url: &str) -> Result<(), String> {
            self.dispatched.push(format!("goto:{url}"));
            Ok(())
        }

        fn click(&mut self, selector: &AccessibilitySelector) -> Result<(), String> {
            self.dispatched.push(format!("click:{}", selector.describe()));
            Ok(())
        }

        fn fill(&mut self, selector: &AccessibilitySelector, value: &str) -> Result<(), String> {
            self.dispatched.push(format!("fill:{}={value}", selector.describe()));
            Ok(())
        }

        fn press(&mut self, key: &str, selector: Option<&AccessibilitySelector>) -> Result<(), String> {
            let target = selector.map(AccessibilitySelector::describe).unwrap_or_default();
            self.dispatched.push(format!("press:{key}@{target}"));
            Ok(())
        }

        fn wait_for(&mut self, selector: &AccessibilitySelector, timeout_ms: u64) -> Result<(), String> {
            self.dispatched.push(format!("wait_for:{}({timeout_ms})", selector.describe()));
            Ok(())
        }
    }

    #[test]
    fn recorder_redacts_passwords_tokens_cookies_emails_and_api_keys() {
        let mut rec = RecipeRecorder::new();
        rec.start_teaching("naver-login-draft", "1.0.0", "naver_blog", vec!["https://blog.naver.com".into()]).unwrap();

        let cases = [
            (AccessibilitySelector::by_label("Password"), "hunter2!", Some("password")),
            (AccessibilitySelector::by_label("Auth Header"), "Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig", None),
            (AccessibilitySelector::by_label("API Key"), "sk-live-1234567890abcdef", None),
            (AccessibilitySelector::by_label("GitHub Token"), "ghp_1234567890abcdef", None),
            (AccessibilitySelector::by_label("Session"), "Cookie: session_id=abc123", None),
            (AccessibilitySelector::by_label("Contact"), "owner@example.com", None),
            (AccessibilitySelector::by_label("OTP"), "482910", Some("otp_code")),
        ];

        for (selector, secret, hint) in cases {
            rec.record(RecordedAction::Fill {
                selector,
                value: secret.into(),
                field_hint: hint.map(ToString::to_string),
            })
            .unwrap();
        }
        // Safe non-sensitive field should remain intact.
        rec.record(RecordedAction::Fill {
            selector: AccessibilitySelector::by_role_name("textbox", "Post Title"),
            value: "{{title}}".into(),
            field_hint: Some("title".into()),
        })
        .unwrap();

        assert_eq!(rec.redacted_count(), 7);
        let spec = rec.stop_teaching(vec![]).unwrap();
        let workflow_str = spec.to_workflow_json().to_string();
        for leaked in [
            "hunter2!",
            "eyJhbGciOiJIUzI1NiJ9",
            "sk-live-1234567890abcdef",
            "ghp_1234567890abcdef",
            "session_id=abc123",
            "owner@example.com",
            "482910",
        ] {
            assert!(!workflow_str.contains(leaked), "secret leaked into workflow.json: {leaked}");
        }
        assert!(workflow_str.contains("{{title}}"));
    }

    #[test]
    fn recorder_and_validator_reject_ephemeral_ref_selectors() {
        let mut rec = RecipeRecorder::new();
        rec.start_teaching("ref-test", "1.0.0", "naver_blog", vec![]).unwrap();

        for bad in ["@e1", "@e12", "@ref:42", "@ref=7", "ref=e7", "ref:99", "@123"] {
            let err =
                rec.record(RecordedAction::Click { selector: AccessibilitySelector::by_test_id(bad) }).unwrap_err();
            assert!(
                matches!(err, RecipeError::EphemeralRefForbidden { .. }),
                "expected EphemeralRefForbidden for {bad}, got {err:?}"
            );
        }
    }

    #[test]
    fn workflow_and_tests_json_round_trip_and_version_pinning() {
        let mut rec = RecipeRecorder::new();
        rec.start_teaching("naver-draft", "2.1.0", "naver_blog", vec!["https://blog.naver.com".into()]).unwrap();
        rec.record(RecordedAction::Goto { url: "https://blog.naver.com/postwrite".into() }).unwrap();
        rec.record(RecordedAction::Fill {
            selector: AccessibilitySelector::by_role_name("textbox", "Title"),
            value: "{{title}}".into(),
            field_hint: None,
        })
        .unwrap();
        let mut inputs = BTreeMap::new();
        inputs.insert("title".into(), "Hello PAO".into());
        let spec = rec
            .stop_teaching(vec![RecipeFixture { name: "basic_post".into(), inputs, expected_step_count: 2 }])
            .unwrap();

        let wf_json = spec.to_workflow_json();
        let tests_json = spec.to_tests_json();

        let parsed = RecipeSpec {
            workflow: RecipeSpec::from_workflow_json(&wf_json).unwrap(),
            tests: RecipeSpec::from_tests_json(&tests_json).unwrap(),
        };
        assert_eq!(parsed, spec);
        assert!(parsed.validate().is_ok());

        // Version mismatch must be rejected.
        let mut mismatched = parsed;
        mismatched.tests.workflow_version = "2.0.0".into();
        assert!(matches!(mismatched.validate().unwrap_err(), RecipeError::VersionMismatch { .. }));
    }

    #[test]
    fn executor_fail_closed_on_missing_or_ambiguous_selector_with_zero_dispatches() {
        let title_sel = AccessibilitySelector::by_role_name("textbox", "Title");
        let save_sel = AccessibilitySelector::by_role_name("button", "Save Draft");

        let mut rec = RecipeRecorder::new();
        rec.start_teaching("draft", "1.0.0", "naver_blog", vec![]).unwrap();
        rec.record(RecordedAction::Click { selector: title_sel.clone() }).unwrap();
        rec.record(RecordedAction::Click { selector: save_sel.clone() }).unwrap();
        let spec = rec.stop_teaching(vec![]).unwrap();

        let executor = RecipeExecutor::new();
        let inputs = BTreeMap::new();

        // count == 0 -> SelectorNotFound, 0 actions dispatched.
        let mut rt_missing = MockRuntime::default();
        let err = executor.execute(&spec, &mut rt_missing, &inputs).unwrap_err();
        assert!(matches!(err, RecipeError::SelectorNotFound { step_index: 0, .. }));
        assert!(rt_missing.dispatched.is_empty());

        // count > 1 -> AmbiguousSelector, 0 actions dispatched.
        let mut rt_ambiguous = MockRuntime::default().with_count(&title_sel, 2);
        let err = executor.execute(&spec, &mut rt_ambiguous, &inputs).unwrap_err();
        assert!(matches!(err, RecipeError::AmbiguousSelector { step_index: 0, count: 2, .. }));
        assert!(rt_ambiguous.dispatched.is_empty());
    }

    #[test]
    fn executor_succeeds_when_unique_match_and_runs_fixtures() {
        let title_sel = AccessibilitySelector::by_role_name("textbox", "Title");
        let caption_sel = AccessibilitySelector::by_role_name("textbox", "Caption");

        let mut rec = RecipeRecorder::new();
        rec.start_teaching("naver-caption", "1.0.0", "naver_blog", vec![]).unwrap();
        rec.record(RecordedAction::Fill { selector: title_sel.clone(), value: "{{title}}".into(), field_hint: None })
            .unwrap();
        rec.record(RecordedAction::Click { selector: caption_sel.clone() }).unwrap();
        rec.record(RecordedAction::Press { key: "Home".into(), selector: None }).unwrap();
        rec.record(RecordedAction::Press { key: "Shift+End".into(), selector: None }).unwrap();

        let mut inputs = BTreeMap::new();
        inputs.insert("title".into(), "Cafe Review".into());
        let spec = rec
            .stop_teaching(vec![RecipeFixture {
                name: "caption_edit".into(),
                inputs: inputs.clone(),
                expected_step_count: 4,
            }])
            .unwrap();

        let executor = RecipeExecutor::new();
        let mut rt = MockRuntime::default().with_count(&title_sel, 1).with_count(&caption_sel, 1);
        let report = executor.execute(&spec, &mut rt, &inputs).unwrap();
        assert_eq!(report.executed_steps, 4);
        assert_eq!(
            rt.dispatched,
            vec![
                "fill:role=textbox, name=Title=Cafe Review",
                "click:role=textbox, name=Caption",
                "press:Home@",
                "press:Shift+End@",
            ]
        );

        let fixture_reports = executor
            .run_fixtures(&spec, |_| MockRuntime::default().with_count(&title_sel, 1).with_count(&caption_sel, 1))
            .unwrap();
        assert_eq!(fixture_reports.len(), 1);
        assert_eq!(fixture_reports[0].executed_steps, 4);
    }

    #[test]
    fn regression_guard_blocks_select_all_and_allows_home_shift_end() {
        let mut rec = RecipeRecorder::new();
        rec.start_teaching("guard-test", "1.0.0", "naver_blog", vec![]).unwrap();

        for forbidden in ["Ctrl+A", "Control+a", "Cmd+A", "Command+A", "Meta+a", "SelectAll"] {
            let err = rec.record(RecordedAction::Press { key: forbidden.into(), selector: None }).unwrap_err();
            assert!(
                matches!(err, RecipeError::ForbiddenEditorOverwrite { .. }),
                "expected ForbiddenEditorOverwrite for {forbidden}, got {err:?}"
            );
        }

        // Safe caption/line editing sequence must be allowed.
        rec.record(RecordedAction::Press { key: "Home".into(), selector: None }).unwrap();
        rec.record(RecordedAction::Press { key: "Shift+End".into(), selector: None }).unwrap();
        let mut spec = rec.stop_teaching(vec![]).unwrap();
        assert!(spec.validate().is_ok());

        // Even if injected directly into WorkflowSpec, both validate() and execute() must block it.
        spec.workflow.steps.push(RecipeStep::Press { key: "Control+A".into(), selector: None });
        assert!(matches!(spec.validate().unwrap_err(), RecipeError::ForbiddenEditorOverwrite { step_index: 2, .. }));
        let mut rt = MockRuntime::default();
        let err = RecipeExecutor::new().execute(&spec, &mut rt, &BTreeMap::new()).unwrap_err();
        assert!(matches!(err, RecipeError::ForbiddenEditorOverwrite { step_index: 2, .. }));
        assert!(rt.dispatched.is_empty());
    }
}
