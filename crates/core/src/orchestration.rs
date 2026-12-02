//! Pure domain orchestration model (ADR-024, ADR-026).
//!
//! Shared contract for both planes without code duplication:
//! - Build Plane: PM (coordinator) + Developer, Designer, QA, Verifier, Security
//! - Runtime Plane: User-facing skill sub-agents with strict role separation
//!   (`blog-pm`, `blog-writer`, `blog-evaluator`, `channel-editor`, `browser-operator`, `image-inspector`)
//!
//! Patterns applied:
//! - Registry (`AgentRegistry`): single source of truth for profiles and capability bounds.
//! - Strategy (`ModelRouter` / `PolicyFirstRouter`): pluggable role-based model routing.
//! - Decorator (`evaluate_agent_action`): wraps `crate::evaluate` without duplicating host policy;
//!   enforces `role fixed ceiling ∩ active skill ∩ host hard-deny`.

use crate::{Decision, PolicyCtx, tool_matches};
use pao_protocol::Risk;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

/// Logical plane an agent belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentPlane {
    /// Delivery/engineering agents (PM, Developer, Designer, QA, Verifier, Security).
    Build,
    /// User-facing skill agents invoked inside PAO runtime.
    Runtime,
}

/// Canonical role assigned to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AgentRole {
    Pm,
    PolicyWriter,
    PrdWriter,
    UiSpecWriter,
    Developer,
    Designer,
    Qa,
    Verifier,
    Security,
    Reflector,
    BlogPm,
    BlogWriter,
    BlogEvaluator,
    ChannelEditor,
    BrowserOperator,
    ImageInspector,
    Custom(String),
}

/// Abstract model capability/cost tier decoupled from vendor-specific names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelTier {
    Reasoning,
    Coding,
    Balanced,
    Vision,
    Fast,
    Local,
}

/// Role-scoped model assignment and escalation policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelAssignment {
    pub primary_tier: ModelTier,
    pub model_hint: Option<String>,
    pub fallback_tier: Option<ModelTier>,
    pub max_escalations: u8,
}

/// Least-privilege capability boundary enforced before every action and route.
/// Represents the agent's **fixed ceiling**: loading another skill at runtime
/// can only narrow permissions, never widen beyond this scope.
#[derive(Debug, Clone, PartialEq)]
pub struct CapabilityScope {
    pub allow_write: bool,
    /// Exact tool names or `prefix*` patterns. Empty means no tools are allowed (fail-closed).
    pub allowed_tools: Vec<String>,
    /// Explicit deny patterns evaluated before `allowed_tools`.
    pub denied_tools: Vec<String>,
    /// Optional exact origins (`https://blog.naver.com`). Empty means no origin restriction here.
    pub allowed_origins: Vec<String>,
    pub max_tokens: Option<u64>,
    pub max_usd: Option<f64>,
    pub requires_owner_approval_for_side_effects: bool,
}

impl CapabilityScope {
    /// Checks whether a tool name is permitted by this agent's fixed ceiling.
    pub fn permits_tool(&self, tool: &str) -> Result<(), String> {
        if tool_matches(&self.denied_tools, tool) {
            return Err(format!("tool `{tool}` is explicitly denied for this agent"));
        }
        if !tool_matches(&self.allowed_tools, tool) {
            return Err(format!("tool `{tool}` is outside this agent's allowed_tools"));
        }
        Ok(())
    }

    /// Checks whether a target URL or origin belongs to `allowed_origins` (when configured).
    /// Supports exact origin match (`https://blog.naver.com`) and strict wildcard subdomain
    /// patterns (`https://*.tistory.com` — never matches `https://evil-tistory.com` or `http://`).
    pub fn permits_origin(&self, target: &str) -> Result<(), String> {
        if self.allowed_origins.is_empty() {
            return Ok(());
        }
        let origin =
            crate::extract_origin(target, false).ok_or_else(|| format!("invalid origin in target `{target}`"))?;
        if self.allowed_origins.iter().any(|allowed| origin_matches(allowed, &origin)) {
            Ok(())
        } else {
            Err(format!("origin `{origin}` is outside agent allowed_origins"))
        }
    }

    /// Checks estimated tokens and USD cost against hard caps.
    pub fn within_budget(&self, tokens: u64, usd: f64) -> Result<(), String> {
        if !usd.is_finite() || usd < 0.0 {
            return Err("estimated cost must be a finite non-negative number".into());
        }
        if let Some(limit) = self.max_tokens
            && tokens > limit
        {
            return Err(format!("estimated tokens {tokens} exceed agent limit {limit}"));
        }
        if let Some(limit) = self.max_usd
            && usd > limit
        {
            return Err(format!("estimated cost ${usd:.4} exceeds agent limit ${limit:.4}"));
        }
        Ok(())
    }
}

/// Complete declarative contract for a single build or runtime agent.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub plane: AgentPlane,
    pub role: AgentRole,
    pub capabilities: CapabilityScope,
    pub model: ModelAssignment,
    pub skill_ids: Vec<String>,
}

/// Domain errors for registry validation and routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrchestrationError {
    InvalidAgentId(String),
    DuplicateAgentId(String),
    InvalidBudget(String),
    UnknownAgent(String),
    CapabilityViolation(String),
    BudgetExceeded(String),
}

impl fmt::Display for OrchestrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAgentId(id) => write!(f, "invalid agent id `{id}` (use 1..=64 chars of a-z, 0-9, -)"),
            Self::DuplicateAgentId(id) => write!(f, "duplicate agent id `{id}`"),
            Self::InvalidBudget(msg) => write!(f, "invalid budget: {msg}"),
            Self::UnknownAgent(id) => write!(f, "unknown agent `{id}`"),
            Self::CapabilityViolation(msg) => write!(f, "capability violation: {msg}"),
            Self::BudgetExceeded(msg) => write!(f, "budget exceeded: {msg}"),
        }
    }
}

impl std::error::Error for OrchestrationError {}

/// Single-source registry of build and runtime agents (Registry Pattern).
#[derive(Debug, Clone, Default)]
pub struct AgentRegistry {
    agents: BTreeMap<String, AgentProfile>,
}

impl AgentRegistry {
    pub fn new() -> Self {
        Self { agents: BTreeMap::new() }
    }

    /// Creates a registry populated with PAO's canonical Build (10) + Runtime (6) agents.
    pub fn with_defaults() -> Self {
        let mut reg = Self::new();
        for profile in default_profiles() {
            reg.register(profile).expect("built-in profiles are valid");
        }
        reg
    }

    pub fn register(&mut self, profile: AgentProfile) -> Result<(), OrchestrationError> {
        if !crate::is_valid_slug(&profile.id, 64) {
            return Err(OrchestrationError::InvalidAgentId(profile.id));
        }
        if self.agents.contains_key(&profile.id) {
            return Err(OrchestrationError::DuplicateAgentId(profile.id));
        }
        if let Some(usd) = profile.capabilities.max_usd
            && !(usd > 0.0 && usd.is_finite())
        {
            return Err(OrchestrationError::InvalidBudget("max_usd must be positive and finite".into()));
        }
        if let Some(tokens) = profile.capabilities.max_tokens
            && tokens == 0
        {
            return Err(OrchestrationError::InvalidBudget("max_tokens must be greater than 0".into()));
        }
        self.agents.insert(profile.id.clone(), profile);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&AgentProfile> {
        self.agents.get(id)
    }

    pub fn by_plane(&self, plane: AgentPlane) -> Vec<&AgentProfile> {
        self.agents.values().filter(|p| p.plane == plane).collect()
    }

    pub fn by_role(&self, role: &AgentRole) -> Vec<&AgentProfile> {
        self.agents.values().filter(|p| &p.role == role).collect()
    }

    pub fn find_by_skill(&self, skill_id: &str) -> Vec<&AgentProfile> {
        self.agents
            .values()
            .filter(|p| p.plane == AgentPlane::Runtime && p.skill_ids.iter().any(|s| s == skill_id))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.agents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
    }
}

/// Inputs to the model router for a single delegated step.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutingRequest {
    pub agent_id: String,
    pub needs_vision: bool,
    pub target_origin: Option<String>,
    pub estimated_tokens: u64,
    pub estimated_usd: f64,
    pub escalations_used: u8,
}

/// Chosen model assignment after capability and budget checks succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub agent_id: String,
    pub selected_tier: ModelTier,
    pub model_hint: Option<String>,
    pub escalated: bool,
}

/// Strategy Pattern: decouples how an agent request is mapped to a model tier.
pub trait ModelRouter {
    fn route(&self, registry: &AgentRegistry, req: &RoutingRequest) -> Result<RouteDecision, OrchestrationError>;
}

/// Default policy-first router: validates existence, budget, origin, and escalation caps
/// before selecting the target tier.
#[derive(Debug, Default, Clone, Copy)]
pub struct PolicyFirstRouter;

impl ModelRouter for PolicyFirstRouter {
    fn route(&self, registry: &AgentRegistry, req: &RoutingRequest) -> Result<RouteDecision, OrchestrationError> {
        let profile =
            registry.get(&req.agent_id).ok_or_else(|| OrchestrationError::UnknownAgent(req.agent_id.clone()))?;

        profile
            .capabilities
            .within_budget(req.estimated_tokens, req.estimated_usd)
            .map_err(OrchestrationError::BudgetExceeded)?;

        if let Some(origin) = &req.target_origin {
            profile.capabilities.permits_origin(origin).map_err(OrchestrationError::CapabilityViolation)?;
        }

        if req.needs_vision && profile.model.primary_tier != ModelTier::Vision {
            return match profile.model.fallback_tier {
                Some(ModelTier::Vision) if req.escalations_used < profile.model.max_escalations => Ok(RouteDecision {
                    agent_id: profile.id.clone(),
                    selected_tier: ModelTier::Vision,
                    model_hint: None,
                    escalated: true,
                }),
                _ => Err(OrchestrationError::CapabilityViolation(format!(
                    "agent `{}` cannot run vision tasks without Vision tier",
                    profile.id
                ))),
            };
        }

        if req.escalations_used > 0 {
            if req.escalations_used > profile.model.max_escalations {
                return Err(OrchestrationError::CapabilityViolation(format!(
                    "agent `{}` exceeded max_escalations ({})",
                    profile.id, profile.model.max_escalations
                )));
            }
            if let Some(fallback) = profile.model.fallback_tier {
                return Ok(RouteDecision {
                    agent_id: profile.id.clone(),
                    selected_tier: fallback,
                    model_hint: None,
                    escalated: true,
                });
            }
        }

        Ok(RouteDecision {
            agent_id: profile.id.clone(),
            selected_tier: profile.model.primary_tier,
            model_hint: profile.model.model_hint.clone(),
            escalated: false,
        })
    }
}

/// Tools considered to carry external or filesystem side effects.
const SIDE_EFFECT_TOOLS: &[&str] = &[
    "Write",
    "Edit",
    "NotebookEdit",
    "Bash",
    "mcp__pao__browser_click",
    "mcp__pao__browser_fill",
    "mcp__pao__browser_press",
    "mcp__pao__browser_login",
    "mcp__pao__browser_resume",
    "mcp__pao__blog_draft_save",
    "mcp__pao__blog_publish",
];

/// Tools that interact with an external web channel and therefore MUST supply a valid
/// `url` or `origin` whenever the agent has a non-empty `allowed_origins` boundary.
fn requires_origin_check(tool: &str) -> bool {
    matches!(
        tool,
        "mcp__pao__browser_goto"
            | "mcp__pao__browser_click"
            | "mcp__pao__browser_fill"
            | "mcp__pao__browser_press"
            | "mcp__pao__browser_login"
            | "mcp__pao__blog_draft_save"
            | "mcp__pao__blog_draft_read"
            | "mcp__pao__blog_publish"
    )
}

/// Decorator around `crate::evaluate`: enforces the agent's fixed `CapabilityScope`
/// ceiling first (so dynamically loading another skill can never widen a role) and
/// then delegates to the host's canonical policy engine without duplicating rules.
pub fn evaluate_agent_action(profile: &AgentProfile, tool: &str, input: &Value, ctx: &PolicyCtx<'_>) -> Decision {
    if let Err(reason) = profile.capabilities.permits_tool(tool) {
        return Decision::Deny(reason);
    }

    if !profile.capabilities.allow_write && matches!(tool, "Write" | "Edit" | "NotebookEdit") {
        return Decision::Deny(format!("agent `{}` is read-only", profile.id));
    }

    if !profile.capabilities.allowed_origins.is_empty() {
        match input.get("url").or_else(|| input.get("origin")).and_then(Value::as_str) {
            Some(target) => {
                if let Err(reason) = profile.capabilities.permits_origin(target) {
                    return Decision::Deny(reason);
                }
            }
            None if requires_origin_check(tool) => {
                return Decision::Deny(format!(
                    "tool `{tool}` requires an explicit `url` or `origin` within agent allowed_origins"
                ));
            }
            None => {}
        }
    }

    let base = crate::evaluate(tool, input, ctx);
    match base {
        Decision::Allow(_)
            if (profile.capabilities.requires_owner_approval_for_side_effects && SIDE_EFFECT_TOOLS.contains(&tool))
                || crate::is_always_ask(tool) =>
        {
            Decision::Ask(Risk::High)
        }
        other => other,
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Exact origin match, or safe single-label subdomain wildcard (`https://*.tistory.com`).
fn origin_matches(pattern: &str, origin: &str) -> bool {
    if pattern.eq_ignore_ascii_case(origin) {
        return true;
    }
    let Some((pat_scheme, pat_rest)) = pattern.split_once("://*.") else {
        return false;
    };
    let Some((orig_scheme, orig_host)) = origin.split_once("://") else {
        return false;
    };
    if !pat_scheme.eq_ignore_ascii_case(orig_scheme) {
        return false;
    }
    let suffix = format!(".{}", pat_rest.to_ascii_lowercase());
    let orig_lower = orig_host.to_ascii_lowercase();
    let Some(sub) = orig_lower.strip_suffix(&suffix) else {
        return false;
    };
    !sub.is_empty() && sub.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn model(primary_tier: ModelTier, hint: &str, fallback_tier: ModelTier, max_escalations: u8) -> ModelAssignment {
    ModelAssignment { primary_tier, model_hint: Some(hint.into()), fallback_tier: Some(fallback_tier), max_escalations }
}

struct ProfileSpec<'a> {
    id: &'a str,
    name: &'a str,
    plane: AgentPlane,
    role: AgentRole,
    allow_write: bool,
    allowed_tools: &'a [&'a str],
    denied_tools: &'a [&'a str],
    allowed_origins: &'a [&'a str],
    max_tokens: u64,
    max_usd: f64,
    requires_owner_approval: bool,
    model: ModelAssignment,
    skill_ids: &'a [&'a str],
}

fn build_profile(spec: ProfileSpec<'_>) -> AgentProfile {
    AgentProfile {
        id: spec.id.into(),
        name: spec.name.into(),
        plane: spec.plane,
        role: spec.role,
        capabilities: CapabilityScope {
            allow_write: spec.allow_write,
            allowed_tools: strings(spec.allowed_tools),
            denied_tools: strings(spec.denied_tools),
            allowed_origins: strings(spec.allowed_origins),
            max_tokens: Some(spec.max_tokens),
            max_usd: Some(spec.max_usd),
            requires_owner_approval_for_side_effects: spec.requires_owner_approval,
        },
        model: spec.model,
        skill_ids: strings(spec.skill_ids),
    }
}

const DOC_RW_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LS", "Write", "Edit"];
const DEV_RW_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LS", "Write", "Edit", "Bash"];
const DESIGN_RW_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LS", "Write", "Edit", "mcp__getdesign__*"];
const AUDIT_RO_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LS", "Bash"];
const RO_DENY_WRITE: &[&str] = &["Write", "Edit", "NotebookEdit"];
const DOC_WRITER_DENY: &[&str] = &["Bash", "mcp__pao__browser_*", "mcp__pao__blog_*"];
const BLOG_READ_ONLY_TOOLS: &[&str] = &["Read", "mcp__pao__skill_load"];
const BLOG_NO_PUBLISH_DENY: &[&str] =
    &["Bash", "Write", "Edit", "mcp__pao__browser_*", "mcp__pao__blog_draft_save", "mcp__pao__blog_publish"];

fn default_profiles() -> Vec<AgentProfile> {
    let reasoning = |esc| model(ModelTier::Reasoning, "opus", ModelTier::Balanced, esc);
    let balanced = |fb, esc| model(ModelTier::Balanced, "sonnet", fb, esc);
    let fast = |esc| model(ModelTier::Fast, "haiku", ModelTier::Balanced, esc);

    vec![
        // --- Build Plane (10) ---
        build_profile(ProfileSpec {
            id: "pm",
            name: "PM (메인 오케스트레이터)",
            plane: AgentPlane::Build,
            role: AgentRole::Pm,
            allow_write: true,
            allowed_tools: DOC_RW_TOOLS,
            denied_tools: &["Bash", "mcp__pao__browser_*"],
            allowed_origins: &[],
            max_tokens: 200_000,
            max_usd: 2.0,
            requires_owner_approval: false,
            model: reasoning(1),
            skill_ids: &["pao-pm"],
        }),
        build_profile(ProfileSpec {
            id: "policy-writer",
            name: "정책서 작성 에이전트 (Policy Writer)",
            plane: AgentPlane::Build,
            role: AgentRole::PolicyWriter,
            allow_write: true,
            allowed_tools: DOC_RW_TOOLS,
            denied_tools: DOC_WRITER_DENY,
            allowed_origins: &[],
            max_tokens: 150_000,
            max_usd: 2.0,
            requires_owner_approval: false,
            model: reasoning(0),
            skill_ids: &["pao-policy-writer"],
        }),
        build_profile(ProfileSpec {
            id: "prd-writer",
            name: "기획서 작성 에이전트 (PRD Writer)",
            plane: AgentPlane::Build,
            role: AgentRole::PrdWriter,
            allow_write: true,
            allowed_tools: DOC_RW_TOOLS,
            denied_tools: DOC_WRITER_DENY,
            allowed_origins: &[],
            max_tokens: 150_000,
            max_usd: 2.0,
            requires_owner_approval: false,
            model: reasoning(0),
            skill_ids: &["pao-prd-writer"],
        }),
        build_profile(ProfileSpec {
            id: "ui-spec-writer",
            name: "화면설계서 작성 에이전트 (UI Spec Writer)",
            plane: AgentPlane::Build,
            role: AgentRole::UiSpecWriter,
            allow_write: true,
            allowed_tools: DESIGN_RW_TOOLS,
            denied_tools: DOC_WRITER_DENY,
            allowed_origins: &[],
            max_tokens: 150_000,
            max_usd: 1.5,
            requires_owner_approval: false,
            model: balanced(ModelTier::Reasoning, 1),
            skill_ids: &["design-guide", "pao-ui-spec-writer"],
        }),
        build_profile(ProfileSpec {
            id: "developer",
            name: "개발자 (Rust·iOS·Android 아키텍트/구현)",
            plane: AgentPlane::Build,
            role: AgentRole::Developer,
            allow_write: true,
            allowed_tools: DEV_RW_TOOLS,
            denied_tools: &["mcp__pao__browser_login"],
            allowed_origins: &[],
            max_tokens: 300_000,
            max_usd: 3.0,
            requires_owner_approval: false,
            model: model(ModelTier::Coding, "sonnet", ModelTier::Reasoning, 1),
            skill_ids: &[
                "pao-developer",
                "incremental-implementation",
                "debugging-and-error-recovery",
                "code-simplification",
                "code-review-and-quality",
            ],
        }),
        build_profile(ProfileSpec {
            id: "designer",
            name: "디자인 (UI/UX 계약 및 저결합 화면설계)",
            plane: AgentPlane::Build,
            role: AgentRole::Designer,
            allow_write: true,
            allowed_tools: DESIGN_RW_TOOLS,
            denied_tools: &["Bash", "mcp__pao__browser_login"],
            allowed_origins: &[],
            max_tokens: 150_000,
            max_usd: 1.5,
            requires_owner_approval: false,
            model: balanced(ModelTier::Reasoning, 1),
            skill_ids: &["design-guide", "pao-ui-spec-writer"],
        }),
        build_profile(ProfileSpec {
            id: "qa",
            name: "QA (품질 보증 및 실패 테스트 우선)",
            plane: AgentPlane::Build,
            role: AgentRole::Qa,
            allow_write: true,
            allowed_tools: DEV_RW_TOOLS,
            denied_tools: &["mcp__pao__browser_login"],
            allowed_origins: &[],
            max_tokens: 150_000,
            max_usd: 1.5,
            requires_owner_approval: false,
            model: balanced(ModelTier::Fast, 1),
            skill_ids: &["pao-qa", "test-driven-development"],
        }),
        build_profile(ProfileSpec {
            id: "verifier",
            name: "검증 (빌드·계약·정적 분석 게이트)",
            plane: AgentPlane::Build,
            role: AgentRole::Verifier,
            allow_write: false,
            allowed_tools: AUDIT_RO_TOOLS,
            denied_tools: RO_DENY_WRITE,
            allowed_origins: &[],
            max_tokens: 80_000,
            max_usd: 0.5,
            requires_owner_approval: false,
            model: fast(1),
            skill_ids: &["pao-verifier"],
        }),
        build_profile(ProfileSpec {
            id: "security",
            name: "보안 (위협 모델 및 신뢰 경계 적대적 감사)",
            plane: AgentPlane::Build,
            role: AgentRole::Security,
            allow_write: false,
            allowed_tools: AUDIT_RO_TOOLS,
            denied_tools: RO_DENY_WRITE,
            allowed_origins: &[],
            max_tokens: 150_000,
            max_usd: 2.0,
            requires_owner_approval: false,
            model: reasoning(0),
            skill_ids: &["pao-security-reviewer"],
        }),
        build_profile(ProfileSpec {
            id: "reflector",
            name: "성찰 후보 추출 에이전트 (Candidate-Only Reflector)",
            plane: AgentPlane::Build,
            role: AgentRole::Reflector,
            allow_write: false,
            allowed_tools: &["Read", "Glob", "Grep", "LS"],
            denied_tools: &["Write", "Edit", "NotebookEdit", "Bash", "mcp__pao__browser_*"],
            allowed_origins: &[],
            max_tokens: 60_000,
            max_usd: 0.4,
            requires_owner_approval: false,
            model: fast(0),
            skill_ids: &["pao-reflector"],
        }),
        // --- Runtime Plane (6: 4-role blog separation + browser + vision) ---
        build_profile(ProfileSpec {
            id: "blog-pm",
            name: "글쓰기 PM 에이전트",
            plane: AgentPlane::Runtime,
            role: AgentRole::BlogPm,
            allow_write: false,
            allowed_tools: &["mcp__pao__workflow_run", "mcp__pao__skill_list", "mcp__pao__skill_load", "Read"],
            denied_tools: &["Bash", "Write", "Edit", "mcp__pao__browser_*", "mcp__pao__blog_publish"],
            allowed_origins: &[],
            max_tokens: 80_000,
            max_usd: 1.0,
            requires_owner_approval: true,
            model: reasoning(1),
            skill_ids: &["blog-pm"],
        }),
        build_profile(ProfileSpec {
            id: "blog-writer",
            name: "글 작성 에이전트",
            plane: AgentPlane::Runtime,
            role: AgentRole::BlogWriter,
            allow_write: false,
            allowed_tools: BLOG_READ_ONLY_TOOLS,
            denied_tools: BLOG_NO_PUBLISH_DENY,
            allowed_origins: &[],
            max_tokens: 120_000,
            max_usd: 1.2,
            requires_owner_approval: false,
            model: balanced(ModelTier::Fast, 1),
            skill_ids: &["blog-writer"],
        }),
        build_profile(ProfileSpec {
            id: "blog-evaluator",
            name: "글 평가 에이전트",
            plane: AgentPlane::Runtime,
            role: AgentRole::BlogEvaluator,
            allow_write: false,
            allowed_tools: BLOG_READ_ONLY_TOOLS,
            denied_tools: BLOG_NO_PUBLISH_DENY,
            allowed_origins: &[],
            max_tokens: 100_000,
            max_usd: 1.2,
            requires_owner_approval: false,
            model: reasoning(0),
            skill_ids: &["blog-evaluator"],
        }),
        build_profile(ProfileSpec {
            id: "channel-editor",
            name: "채널 편집 에이전트",
            plane: AgentPlane::Runtime,
            role: AgentRole::ChannelEditor,
            allow_write: false,
            allowed_tools: &[
                "mcp__pao__blog_draft_save",
                "mcp__pao__blog_draft_read",
                "mcp__pao__blog_publish",
                "mcp__pao__browser_screenshot",
                "mcp__pao__browser_handoff",
                "mcp__pao__browser_resume",
                "mcp__pao__skill_load",
            ],
            denied_tools: &["Bash", "Write", "Edit", "mcp__pao__browser_login"],
            allowed_origins: &[
                "https://blog.naver.com",
                "https://editor.blog.naver.com",
                "https://www.tistory.com",
                "https://*.tistory.com",
            ],
            max_tokens: 60_000,
            max_usd: 0.6,
            requires_owner_approval: true,
            model: fast(1),
            skill_ids: &["naver-blog", "tistory-blog"],
        }),
        build_profile(ProfileSpec {
            id: "browser-operator",
            name: "브라우저 접근 에이전트",
            plane: AgentPlane::Runtime,
            role: AgentRole::BrowserOperator,
            allow_write: false,
            allowed_tools: &["mcp__pao__browser_*", "mcp__pao__skill_load"],
            denied_tools: &["Bash", "Write", "Edit"],
            allowed_origins: &[],
            max_tokens: 80_000,
            max_usd: 0.8,
            requires_owner_approval: true,
            model: fast(1),
            skill_ids: &["browser-operator"],
        }),
        build_profile(ProfileSpec {
            id: "image-inspector",
            name: "이미지 확인 에이전트",
            plane: AgentPlane::Runtime,
            role: AgentRole::ImageInspector,
            allow_write: false,
            allowed_tools: &["Read", "mcp__pao__browser_screenshot", "mcp__pao__skill_load"],
            denied_tools: &[
                "Bash",
                "Write",
                "Edit",
                "mcp__pao__browser_click",
                "mcp__pao__browser_fill",
                "mcp__pao__browser_login",
                "mcp__pao__blog_publish",
            ],
            allowed_origins: &[],
            max_tokens: 60_000,
            max_usd: 0.6,
            requires_owner_approval: false,
            model: model(ModelTier::Vision, "sonnet", ModelTier::Balanced, 0),
            skill_ids: &["image-inspector"],
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;
    use std::path::Path;

    fn policy_ctx(allowed: &HashSet<String>) -> PolicyCtx<'_> {
        PolicyCtx {
            host_data_dir: Path::new("/Users/me/.pao"),
            workspace: Path::new("/Users/me/work"),
            session_allowed: allowed,
            skill_tools: None,
        }
    }

    #[test]
    fn default_registry_exposes_both_planes_and_four_blog_roles_without_duplicates() {
        let reg = AgentRegistry::with_defaults();
        assert_eq!(reg.by_plane(AgentPlane::Build).len(), 10);
        assert_eq!(reg.by_plane(AgentPlane::Runtime).len(), 6);
        assert_eq!(reg.get("policy-writer").unwrap().skill_ids, vec!["pao-policy-writer"]);
        assert_eq!(reg.get("prd-writer").unwrap().skill_ids, vec!["pao-prd-writer"]);
        assert_eq!(reg.get("ui-spec-writer").unwrap().skill_ids, vec!["design-guide", "pao-ui-spec-writer"]);
        assert_eq!(reg.get("designer").unwrap().skill_ids, vec!["design-guide", "pao-ui-spec-writer"]);
        assert!(reg.get("designer").unwrap().capabilities.permits_tool("mcp__getdesign__search").is_ok());
        assert!(reg.get("designer").unwrap().capabilities.permits_tool("Bash").is_err());
        assert_eq!(reg.get("security").unwrap().skill_ids, vec!["pao-security-reviewer"]);
        assert_eq!(reg.get("verifier").unwrap().skill_ids, vec!["pao-verifier"]);
        assert_eq!(reg.get("reflector").unwrap().skill_ids, vec!["pao-reflector"]);
        assert!(reg.get("developer").unwrap().skill_ids.contains(&"pao-developer".to_string()));
        assert_eq!(reg.get("qa").unwrap().skill_ids, vec!["pao-qa", "test-driven-development"]);
        for profile in reg.by_plane(AgentPlane::Build).into_iter().chain(reg.by_plane(AgentPlane::Runtime)) {
            assert!(!profile.skill_ids.is_empty(), "agent {} must declare at least one skill", profile.id);
        }

        let naver_agents: Vec<&str> = reg.find_by_skill("naver-blog").iter().map(|a| a.id.as_str()).collect();
        assert_eq!(naver_agents, vec!["channel-editor"]);
        let tistory_agents: Vec<&str> = reg.find_by_skill("tistory-blog").iter().map(|a| a.id.as_str()).collect();
        assert_eq!(tistory_agents, vec!["channel-editor"]);

        let dup = reg.get("pm").unwrap().clone();
        let mut reg2 = reg.clone();
        assert_eq!(reg2.register(dup), Err(OrchestrationError::DuplicateAgentId("pm".into())));
    }

    #[test]
    fn registry_json_stays_in_sync_with_default_profiles() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.agents/orchestration/registry.json");
        let raw = std::fs::read_to_string(&path).expect("registry.json must exist at repo root");
        let doc: Value = serde_json::from_str(&raw).expect("registry.json must be valid JSON");
        let reg = AgentRegistry::with_defaults();

        let tier_str = |t: ModelTier| match t {
            ModelTier::Reasoning => "reasoning",
            ModelTier::Coding => "coding",
            ModelTier::Balanced => "balanced",
            ModelTier::Vision => "vision",
            ModelTier::Fast => "fast",
            ModelTier::Local => "local",
        };
        let str_list = |v: &Value| -> Vec<String> {
            v.as_array().expect("array").iter().map(|x| x.as_str().expect("string").to_string()).collect()
        };

        for (key, plane) in [("build_agents", AgentPlane::Build), ("runtime_agents", AgentPlane::Runtime)] {
            let entries = doc[key].as_array().expect(key);
            assert_eq!(entries.len(), reg.by_plane(plane).len(), "{key} count mismatch");
            for entry in entries {
                let id = entry["id"].as_str().expect("id");
                let profile = reg.get(id).unwrap_or_else(|| panic!("missing agent `{id}` in default_profiles"));
                assert_eq!(profile.plane, plane, "plane mismatch for `{id}`");
                assert_eq!(
                    tier_str(profile.model.primary_tier),
                    entry["model_tier"].as_str().unwrap(),
                    "tier for `{id}`"
                );
                assert_eq!(
                    profile.capabilities.allow_write,
                    entry["allow_write"].as_bool().unwrap(),
                    "allow_write for `{id}`"
                );
                assert_eq!(profile.skill_ids, str_list(&entry["skill_ids"]), "skill_ids for `{id}`");
                if plane == AgentPlane::Runtime {
                    assert_eq!(
                        profile.capabilities.allowed_tools,
                        str_list(&entry["allowed_tools"]),
                        "allowed_tools for `{id}`"
                    );
                    assert_eq!(
                        profile.capabilities.denied_tools,
                        str_list(&entry["denied_tools"]),
                        "denied_tools for `{id}`"
                    );
                    assert_eq!(
                        profile.capabilities.allowed_origins,
                        str_list(&entry["allowed_origins"]),
                        "allowed_origins for `{id}`"
                    );
                    assert_eq!(profile.capabilities.max_tokens, entry["max_tokens"].as_u64(), "max_tokens for `{id}`");
                    assert_eq!(profile.capabilities.max_usd, entry["max_usd"].as_f64(), "max_usd for `{id}`");
                    assert_eq!(
                        profile.capabilities.requires_owner_approval_for_side_effects,
                        entry["requires_owner_approval_for_side_effects"].as_bool().unwrap(),
                        "requires_owner_approval for `{id}`"
                    );
                }
            }
        }
    }

    #[test]
    fn policy_first_router_assigns_role_models_and_enforces_bounds() {
        let reg = AgentRegistry::with_defaults();
        let router = PolicyFirstRouter;

        // Blog writer uses Balanced; evaluator uses Reasoning; channel editor uses Fast.
        let writer = router
            .route(
                &reg,
                &RoutingRequest {
                    agent_id: "blog-writer".into(),
                    needs_vision: false,
                    target_origin: None,
                    estimated_tokens: 10_000,
                    estimated_usd: 0.25,
                    escalations_used: 0,
                },
            )
            .unwrap();
        assert_eq!(writer.selected_tier, ModelTier::Balanced);

        let eval = router
            .route(
                &reg,
                &RoutingRequest {
                    agent_id: "blog-evaluator".into(),
                    needs_vision: false,
                    target_origin: None,
                    estimated_tokens: 10_000,
                    estimated_usd: 0.40,
                    escalations_used: 0,
                },
            )
            .unwrap();
        assert_eq!(eval.selected_tier, ModelTier::Reasoning);

        // Channel editor permits Naver/Tistory origins and rejects unrelated origins.
        let ok_editor = router
            .route(
                &reg,
                &RoutingRequest {
                    agent_id: "channel-editor".into(),
                    needs_vision: false,
                    target_origin: Some("https://www.tistory.com/manage/post".into()),
                    estimated_tokens: 4_000,
                    estimated_usd: 0.08,
                    escalations_used: 0,
                },
            )
            .unwrap();
        assert_eq!(ok_editor.selected_tier, ModelTier::Fast);

        let bad_origin = router.route(
            &reg,
            &RoutingRequest {
                agent_id: "channel-editor".into(),
                needs_vision: false,
                target_origin: Some("https://evil.example.com/phish".into()),
                estimated_tokens: 1_000,
                estimated_usd: 0.05,
                escalations_used: 0,
            },
        );
        assert!(matches!(bad_origin, Err(OrchestrationError::CapabilityViolation(_))));

        // Image inspector routes directly to Vision tier.
        let vision = router
            .route(
                &reg,
                &RoutingRequest {
                    agent_id: "image-inspector".into(),
                    needs_vision: true,
                    target_origin: None,
                    estimated_tokens: 4_000,
                    estimated_usd: 0.10,
                    escalations_used: 0,
                },
            )
            .unwrap();
        assert_eq!(vision.selected_tier, ModelTier::Vision);

        // Escalation cap & budget cap enforced.
        let over_esc = router.route(
            &reg,
            &RoutingRequest {
                agent_id: "browser-operator".into(),
                needs_vision: false,
                target_origin: None,
                estimated_tokens: 5_000,
                estimated_usd: 0.1,
                escalations_used: 2,
            },
        );
        assert!(matches!(over_esc, Err(OrchestrationError::CapabilityViolation(_))));

        let over_budget = router.route(
            &reg,
            &RoutingRequest {
                agent_id: "image-inspector".into(),
                needs_vision: true,
                target_origin: None,
                estimated_tokens: 999_999,
                estimated_usd: 0.1,
                escalations_used: 0,
            },
        );
        assert!(matches!(over_budget, Err(OrchestrationError::BudgetExceeded(_))));
    }

    #[test]
    fn four_blog_roles_cannot_cross_privilege_boundaries_or_bypass_host_policy() {
        let reg = AgentRegistry::with_defaults();
        let blog_pm = reg.get("blog-pm").unwrap();
        let writer = reg.get("blog-writer").unwrap();
        let evaluator = reg.get("blog-evaluator").unwrap();
        let editor = reg.get("channel-editor").unwrap();
        let inspector = reg.get("image-inspector").unwrap();

        let mut session_allowed = HashSet::new();
        session_allowed.insert("mcp__pao__blog_publish".to_string());
        let ctx = policy_ctx(&session_allowed);

        // 1. Writer & Evaluator cannot touch browser, shell, files, or publish.
        for agent in [writer, evaluator] {
            assert!(matches!(
                evaluate_agent_action(agent, "mcp__pao__browser_goto", &json!({"url": "https://blog.naver.com"}), &ctx),
                Decision::Deny(_)
            ));
            assert!(matches!(
                evaluate_agent_action(agent, "mcp__pao__blog_publish", &json!({}), &ctx),
                Decision::Deny(_)
            ));
            assert!(matches!(
                evaluate_agent_action(agent, "Write", &json!({"file_path": "/Users/me/work/a.md"}), &ctx),
                Decision::Deny(_)
            ));
        }

        // 2. Blog PM can coordinate workflows, but cannot publish or drive the browser.
        assert!(matches!(
            evaluate_agent_action(blog_pm, "mcp__pao__blog_publish", &json!({}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_agent_action(blog_pm, "mcp__pao__browser_click", &json!({"target": "@1"}), &ctx),
            Decision::Deny(_)
        ));

        // 3. Channel editor cannot run Bash, missing origin, or arbitrary origin, and publish/resume
        //    ALWAYS require one-time approval even if session_allowed somehow contained them.
        assert!(matches!(evaluate_agent_action(editor, "Bash", &json!({"command": "ls"}), &ctx), Decision::Deny(_)));
        assert!(matches!(
            evaluate_agent_action(editor, "mcp__pao__blog_draft_save", &json!({}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_agent_action(
                editor,
                "mcp__pao__blog_draft_save",
                &json!({"origin": "https://evil-tistory.com"}),
                &ctx
            ),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_agent_action(editor, "mcp__pao__blog_draft_save", &json!({"origin": "https://evil.com"}), &ctx),
            Decision::Deny(_)
        ));
        assert_eq!(
            evaluate_agent_action(
                editor,
                "mcp__pao__blog_draft_save",
                &json!({"origin": "https://myblog.tistory.com", "revision_id": "rev-1"}),
                &ctx,
            ),
            Decision::Ask(Risk::Medium)
        );
        assert_eq!(
            evaluate_agent_action(
                editor,
                "mcp__pao__blog_publish",
                &json!({"origin": "https://blog.naver.com", "revision_id": "rev-1"}),
                &ctx,
            ),
            Decision::Ask(Risk::High)
        );
        let mut resume_allowed = session_allowed.clone();
        resume_allowed.insert("mcp__pao__browser_resume".to_string());
        assert_eq!(
            evaluate_agent_action(editor, "mcp__pao__browser_resume", &json!({}), &policy_ctx(&resume_allowed)),
            Decision::Ask(Risk::High)
        );

        // 4. Host hard-deny (~/.ssh) still blocks permitted Read tool.
        assert!(matches!(
            evaluate_agent_action(inspector, "Read", &json!({"file_path": "/Users/me/.ssh/id_rsa"}), &ctx),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_agent_action(inspector, "Read", &json!({"file_path": "/Users/me/work/shot.png"}), &ctx),
            Decision::Allow(_)
        ));
    }
}
