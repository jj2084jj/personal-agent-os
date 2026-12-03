//! Pure, deterministic, Fail-Closed WebRTC media & `BrowserLease` state machine,
//! Pre-Navigation Gate, and bounded latest-frame buffer (`POL-MEDIA-01..05`).
//!
//! No I/O, no AI/LLM triggers, and no full-desktop capture fallback.

pub mod preview;
pub mod signaling;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// WebRTC media & handoff lifecycle state (`POL-MEDIA-01..05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaState {
    Idle,
    Negotiating,
    Streaming,
    PreviewFallback,
    PausedSensitive,
    HandedOff,
    Revoked,
    Failed,
}

/// Transport path used for single-tab viewing (`POL-SEC-03`, `POL-MEDIA-05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransportPath {
    DirectIce,
    PrivateTurn,
    NoisePreview,
}

/// Reason a media stream or navigation was blocked or paused (`POL-MEDIA-01`, `POL-MEDIA-02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SensitiveBlockReason {
    AuthDomainRedirect,
    PaymentOrCheckout,
    PasswordOrOtpField,
    OriginOutsideAllowlist,
    TabIsolationUnavailable,
    ManualHandoff,
}

/// Authenticated signaling binding tying a media session to a single isolated tab (`POL-MEDIA-01`, `POL-MEDIA-03`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSessionBinding {
    pub media_session_id: String,
    pub browser_session_id: String,
    pub device_id: String,
    pub author_id: String,
    pub task_id: String,
    pub expires_at_ms: i64,
    pub single_tab_isolated: bool,
}

/// Exclusive holder of a `BrowserLease` (`POL-MEDIA-04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeaseHolder {
    None,
    Ai,
    User { device_id: String },
}

/// Host-authoritative exclusive browser input lease (`POL-MEDIA-04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserLease {
    pub browser_session_id: String,
    pub lease_id: String,
    pub holder: LeaseHolder,
    pub generation: u64,
    pub viewport_version: u64,
    pub expires_at_ms: i64,
}

/// Remote user input envelope validated by the Host Single Actor (`POL-MEDIA-04`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInputEnvelope {
    pub device_id: String,
    pub browser_session_id: String,
    pub lease_id: String,
    pub generation: u64,
    pub viewport_version: u64,
    pub frame_id: u64,
    pub action_id: String,
}

/// Escalation record for `RequestOwnerHostAuthHelp` / `CompleteOwnerHostAuthHelp` (`POL-MEDIA-02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerAuthHelpRequest {
    pub media_session_id: String,
    pub browser_session_id: String,
    pub author_id: String,
    pub device_id: String,
    pub reason: SensitiveBlockReason,
    pub requested_at_ms: i64,
    pub completed_by_owner: bool,
}

/// Single encoded video/preview frame stored in `LatestFrameBuffer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoFrame {
    pub frame_id: u64,
    pub timestamp_ms: i64,
    pub width: u32,
    pub height: u32,
    pub payload_bytes: Vec<u8>,
}

/// Bandwidth and transfer quota enforced on a media session (`POL-MEDIA-05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaQuota {
    pub max_bytes_budget: u64,
    pub max_bitrate_kbps: u32,
    pub max_concurrent_viewers: u8,
}

impl Default for MediaQuota {
    fn default() -> Self {
        Self { max_bytes_budget: 50 * 1024 * 1024, max_bitrate_kbps: 1_500, max_concurrent_viewers: 1 }
    }
}

/// Errors returned by fail-closed media and lease transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    TabIsolationUnavailable,
    SensitiveBlocked(SensitiveBlockReason),
    SessionRevoked,
    SessionExpired,
    OwnerRequired,
    QuotaExceeded,
    LeaseBusy,
    LeaseExpired,
    LeaseMismatch,
    DeviceMismatch,
    StaleGeneration { expected: u64, got: u64 },
    StaleViewport { expected: u64, got: u64 },
    DuplicateAction(String),
    EmptyActionId,
    AiResumeNotAuthorized,
    InvalidState(MediaState),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TabIsolationUnavailable => {
                write!(f, "single-tab isolation unavailable; full desktop fallback forbidden")
            }
            Self::SensitiveBlocked(reason) => {
                write!(f, "blocked by sensitive screen policy: {reason:?}")
            }
            Self::SessionRevoked => write!(f, "media session revoked"),
            Self::SessionExpired => write!(f, "media session binding expired"),
            Self::OwnerRequired => write!(f, "host owner confirmation required"),
            Self::QuotaExceeded => write!(f, "media bandwidth or byte budget exceeded"),
            Self::LeaseBusy => write!(f, "browser lease already held by another active holder"),
            Self::LeaseExpired => write!(f, "browser lease expired"),
            Self::LeaseMismatch => write!(f, "browser lease or session identifier mismatch"),
            Self::DeviceMismatch => write!(f, "device identity mismatch"),
            Self::StaleGeneration { expected, got } => {
                write!(f, "stale lease generation: expected {expected}, got {got}")
            }
            Self::StaleViewport { expected, got } => {
                write!(f, "stale viewport version: expected {expected}, got {got}")
            }
            Self::DuplicateAction(id) => write!(f, "duplicate browser action_id: {id}"),
            Self::EmptyActionId => write!(f, "browser action_id must not be empty"),
            Self::AiResumeNotAuthorized => {
                write!(f, "ai browser resume requires explicit user release or owner auth completion")
            }
            Self::InvalidState(state) => {
                write!(f, "operation not permitted in media state {state:?}")
            }
        }
    }
}

impl std::error::Error for MediaError {}

/// Bounded capacity-1 latest-frame buffer (`POL-MEDIA-05`).
///
/// Drops superseded frames instead of queueing latency and NEVER triggers any LLM call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestFrameBuffer {
    latest: Option<VideoFrame>,
    dropped_frames: u64,
    bytes_sent: u64,
    quota: MediaQuota,
}

impl LatestFrameBuffer {
    pub fn new(quota: MediaQuota) -> Self {
        Self { latest: None, dropped_frames: 0, bytes_sent: 0, quota }
    }

    /// Explicit invariant (`POL-MEDIA-05`): viewing frames NEVER triggers an LLM/vision call.
    pub const fn frame_triggers_llm(&self) -> bool {
        false
    }

    pub fn push(&mut self, frame: VideoFrame) -> Result<(), MediaError> {
        if self.quota.max_bitrate_kbps == 0 {
            return Err(MediaError::QuotaExceeded);
        }
        let frame_len = frame.payload_bytes.len() as u64;
        let next_bytes = self.bytes_sent.saturating_add(frame_len);
        if next_bytes > self.quota.max_bytes_budget {
            return Err(MediaError::QuotaExceeded);
        }
        if self.latest.is_some() {
            self.dropped_frames = self.dropped_frames.saturating_add(1);
        }
        self.bytes_sent = next_bytes;
        self.latest = Some(frame);
        Ok(())
    }

    pub fn latest(&self) -> Option<&VideoFrame> {
        self.latest.as_ref()
    }

    pub fn take_latest(&mut self) -> Option<VideoFrame> {
        self.latest.take()
    }

    pub fn clear(&mut self) {
        self.latest = None;
    }

    pub const fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    pub const fn bytes_sent(&self) -> u64 {
        self.bytes_sent
    }

    pub const fn quota(&self) -> MediaQuota {
        self.quota
    }
}

/// Pre-Navigation Gate (`POL-MEDIA-02`).
///
/// Inspects a target URL before navigation or rendering begins. Returns
/// `Some(SensitiveBlockReason)` for auth/payment/OTP/password destinations or
/// any origin outside `allowed_origins` (when non-empty). Unparseable or
/// non-`http(s)` URLs fail closed as `OriginOutsideAllowlist`.
pub fn check_navigation_sensitivity(url: &str, allowed_origins: &[String]) -> Option<SensitiveBlockReason> {
    let Some(parsed) = parse_http_url(url) else {
        return Some(SensitiveBlockReason::OriginOutsideAllowlist);
    };
    let host = parsed.host.as_str();
    let path = parsed.path.as_str();

    if is_auth_domain(host) {
        return Some(SensitiveBlockReason::AuthDomainRedirect);
    }
    if is_payment_domain(host) || is_payment_path(path) {
        return Some(SensitiveBlockReason::PaymentOrCheckout);
    }
    if is_password_or_otp_path(path) {
        return Some(SensitiveBlockReason::PasswordOrOtpField);
    }
    if is_auth_path(path) {
        return Some(SensitiveBlockReason::AuthDomainRedirect);
    }

    if !allowed_origins.is_empty() && !origin_allowed(&parsed, allowed_origins) {
        return Some(SensitiveBlockReason::OriginOutsideAllowlist);
    }

    None
}

struct ParsedUrl {
    scheme: String,
    host: String,
    origin: String,
    path: String,
}

fn parse_http_url(raw: &str) -> Option<ParsedUrl> {
    let trimmed = raw.trim();
    let (scheme_raw, rest) = trimmed.split_once("://")?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return None;
    }

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    let authority_lower = authority.to_ascii_lowercase();
    let host = extract_host(&authority_lower)?;
    let path_and_more = &rest[authority_end..];
    let path_end = path_and_more.find(['?', '#']).unwrap_or(path_and_more.len());
    let path = path_and_more[..path_end].to_ascii_lowercase();

    Some(ParsedUrl { origin: format!("{scheme}://{authority_lower}"), scheme, host, path })
}

fn extract_host(authority_lower: &str) -> Option<String> {
    if let Some(bracketed) = authority_lower.strip_prefix('[') {
        let end = bracketed.find(']')?;
        let host = &bracketed[..end];
        if host.is_empty() {
            return None;
        }
        Some(format!("[{host}]"))
    } else {
        let host = authority_lower.split(':').next().unwrap_or("");
        if host.is_empty() {
            return None;
        }
        Some(host.to_string())
    }
}

fn is_auth_domain(host: &str) -> bool {
    const AUTH_DOMAINS: &[&str] = &["nid.naver.com", "accounts.kakao.com", "accounts.google.com"];
    if AUTH_DOMAINS.iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) {
        return true;
    }
    host.starts_with("auth.") || host.starts_with("login.") || host.starts_with("oauth.") || host.starts_with("sso.")
}

fn is_payment_domain(host: &str) -> bool {
    host.starts_with("pay.") || host.contains(".pay.") || host.starts_with("checkout.") || host.starts_with("billing.")
}

fn is_payment_path(path: &str) -> bool {
    path.contains("/checkout") || path.contains("/payment") || path.contains("/billing")
}

fn is_password_or_otp_path(path: &str) -> bool {
    path.contains("/2fa") || path.contains("/otp") || path.contains("/password") || path.contains("/mfa")
}

fn is_auth_path(path: &str) -> bool {
    path.contains("/login") || path.contains("/signin") || path.contains("/oauth") || path.contains("/auth")
}

fn origin_allowed(parsed: &ParsedUrl, allowed_origins: &[String]) -> bool {
    allowed_origins.iter().any(|allowed| {
        let normalized = allowed.trim().trim_end_matches('/').to_ascii_lowercase();
        if normalized == parsed.origin {
            return true;
        }
        // Support wildcard subdomain patterns such as `https://*.tistory.com`.
        if let Some((allowed_scheme, allowed_rest)) = normalized.split_once("://*.")
            && allowed_scheme == parsed.scheme
        {
            let suffix = format!(".{allowed_rest}");
            return parsed.host.ends_with(&suffix) && parsed.host.len() > suffix.len();
        }
        false
    })
}

/// Fail-closed WebRTC media & exclusive `BrowserLease` session controller.
#[derive(Debug, Clone)]
pub struct MediaSession {
    binding: MediaSessionBinding,
    state: MediaState,
    transport: Option<TransportPath>,
    last_block_reason: Option<SensitiveBlockReason>,
    frame_buffer: LatestFrameBuffer,
    lease: BrowserLease,
    seen_action_ids: HashSet<String>,
    pending_owner_auth: Option<OwnerAuthHelpRequest>,
    owner_auth_completed: bool,
    ai_resume_authorized: bool,
}

impl MediaSession {
    pub fn new(binding: MediaSessionBinding, quota: MediaQuota) -> Self {
        let lease = BrowserLease {
            browser_session_id: binding.browser_session_id.clone(),
            lease_id: String::new(),
            holder: LeaseHolder::None,
            generation: 0,
            viewport_version: 1,
            expires_at_ms: 0,
        };
        Self {
            binding,
            state: MediaState::Idle,
            transport: None,
            last_block_reason: None,
            frame_buffer: LatestFrameBuffer::new(quota),
            lease,
            seen_action_ids: HashSet::new(),
            pending_owner_auth: None,
            owner_auth_completed: false,
            ai_resume_authorized: false,
        }
    }

    pub const fn state(&self) -> MediaState {
        self.state
    }

    pub const fn transport(&self) -> Option<TransportPath> {
        self.transport
    }

    pub const fn last_block_reason(&self) -> Option<SensitiveBlockReason> {
        self.last_block_reason
    }

    pub fn binding(&self) -> &MediaSessionBinding {
        &self.binding
    }

    pub fn lease(&self) -> &BrowserLease {
        &self.lease
    }

    pub fn frame_buffer(&self) -> &LatestFrameBuffer {
        &self.frame_buffer
    }

    pub fn pending_owner_auth(&self) -> Option<&OwnerAuthHelpRequest> {
        self.pending_owner_auth.as_ref()
    }

    /// Explicit invariant (`POL-MEDIA-05`): viewing frames NEVER triggers an LLM call.
    pub const fn frame_triggers_llm(&self) -> bool {
        self.frame_buffer.frame_triggers_llm()
    }

    /// Starts viewing the bound isolated tab (`POL-MEDIA-01`, `POL-MEDIA-03`).
    ///
    /// If `single_tab_isolated == false`, immediately transitions to `MediaState::Failed`
    /// and never falls back to full desktop capture.
    pub fn start_view(&mut self, transport: TransportPath, now_ms: i64) -> Result<MediaState, MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if !self.binding.single_tab_isolated {
            self.fail_closed_isolation();
            return Err(MediaError::TabIsolationUnavailable);
        }
        if now_ms >= self.binding.expires_at_ms {
            self.frame_buffer.clear();
            self.clear_lease_holder();
            self.state = MediaState::Failed;
            return Err(MediaError::SessionExpired);
        }
        if self.state == MediaState::PausedSensitive {
            return Err(MediaError::SensitiveBlocked(self.current_block_reason()));
        }

        self.transport = Some(transport);
        self.state = match transport {
            TransportPath::NoisePreview => MediaState::PreviewFallback,
            TransportPath::DirectIce | TransportPath::PrivateTurn => MediaState::Negotiating,
        };
        Ok(self.state)
    }

    /// Marks a negotiating WebRTC session as actively streaming (`Streaming`).
    pub fn mark_streaming(&mut self, now_ms: i64) -> Result<MediaState, MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if !self.binding.single_tab_isolated {
            self.fail_closed_isolation();
            return Err(MediaError::TabIsolationUnavailable);
        }
        if now_ms >= self.binding.expires_at_ms {
            self.frame_buffer.clear();
            self.clear_lease_holder();
            self.state = MediaState::Failed;
            return Err(MediaError::SessionExpired);
        }
        if self.state == MediaState::PausedSensitive {
            return Err(MediaError::SensitiveBlocked(self.current_block_reason()));
        }
        if !matches!(self.state, MediaState::Negotiating | MediaState::PreviewFallback) {
            return Err(MediaError::InvalidState(self.state));
        }

        self.state = match self.transport {
            Some(TransportPath::NoisePreview) => MediaState::PreviewFallback,
            Some(TransportPath::DirectIce | TransportPath::PrivateTurn) => MediaState::Streaming,
            None => return Err(MediaError::InvalidState(self.state)),
        };
        Ok(self.state)
    }

    /// Degrades an active session to `NoisePreview` (`PreviewFallback`).
    pub fn fallback_to_preview(&mut self) -> Result<MediaState, MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if self.state == MediaState::PausedSensitive {
            return Err(MediaError::SensitiveBlocked(self.current_block_reason()));
        }
        if !matches!(self.state, MediaState::Negotiating | MediaState::Streaming) {
            return Err(MediaError::InvalidState(self.state));
        }
        self.transport = Some(TransportPath::NoisePreview);
        self.state = MediaState::PreviewFallback;
        Ok(self.state)
    }

    /// Stops viewing and drops buffered frames while keeping terminal/sensitive locks intact.
    pub fn stop_view(&mut self) {
        self.frame_buffer.clear();
        if !matches!(self.state, MediaState::Revoked | MediaState::PausedSensitive | MediaState::Failed) {
            self.state = MediaState::Idle;
        }
    }

    /// Pre-Navigation Gate (`POL-MEDIA-02`): checks target URL before navigation begins.
    ///
    /// On sensitive match, immediately clears the frame buffer, suspends any active
    /// `BrowserLease`, and forces `MediaState::PausedSensitive` with strict precedence.
    pub fn on_pre_navigation(&mut self, url: &str, allowed_origins: &[String]) -> Result<(), SensitiveBlockReason> {
        if let Some(reason) = check_navigation_sensitivity(url, allowed_origins) {
            self.trigger_sensitive(reason);
            return Err(reason);
        }
        Ok(())
    }

    /// Forces `MediaState::PausedSensitive` with strict precedence over `Streaming`,
    /// `PreviewFallback`, and `HandedOff` (`POL-MEDIA-02`).
    pub fn trigger_sensitive(&mut self, reason: SensitiveBlockReason) {
        self.frame_buffer.clear();
        self.clear_lease_holder();
        self.ai_resume_authorized = false;
        self.owner_auth_completed = false;
        self.last_block_reason = Some(reason);
        if self.state != MediaState::Revoked {
            self.state = MediaState::PausedSensitive;
        }
    }

    /// Remote Author escalation (`RequestOwnerHostAuthHelp`, `POL-MEDIA-02`).
    ///
    /// Stays in `PausedSensitive` and exposes no credentials or frames.
    pub fn request_owner_host_auth_help(
        &mut self,
        reason: SensitiveBlockReason,
        now_ms: i64,
    ) -> Result<OwnerAuthHelpRequest, MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        self.trigger_sensitive(reason);
        let request = OwnerAuthHelpRequest {
            media_session_id: self.binding.media_session_id.clone(),
            browser_session_id: self.binding.browser_session_id.clone(),
            author_id: self.binding.author_id.clone(),
            device_id: self.binding.device_id.clone(),
            reason,
            requested_at_ms: now_ms,
            completed_by_owner: false,
        };
        self.pending_owner_auth = Some(request.clone());
        Ok(request)
    }

    /// Host Owner confirmation (`CompleteOwnerHostAuthHelp`, `POL-MEDIA-02`).
    ///
    /// Rejects non-owner callers with `Err(MediaError::OwnerRequired)`.
    /// Resuming the stream still requires non-sensitive URL verification via
    /// `resume_after_sensitive`.
    pub fn complete_owner_host_auth_help(&mut self, is_owner: bool) -> Result<(), MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if !is_owner {
            return Err(MediaError::OwnerRequired);
        }
        if self.state != MediaState::PausedSensitive {
            return Err(MediaError::InvalidState(self.state));
        }
        if let Some(req) = &mut self.pending_owner_auth {
            req.completed_by_owner = true;
        }
        self.owner_auth_completed = true;
        self.ai_resume_authorized = true;
        Ok(())
    }

    /// Resumes viewing after `PausedSensitive` only when Owner auth completion has been
    /// recorded AND `current_url` passes `check_navigation_sensitivity` (`POL-MEDIA-02`).
    pub fn resume_after_sensitive(
        &mut self,
        current_url: &str,
        allowed_origins: &[String],
        transport: TransportPath,
        now_ms: i64,
    ) -> Result<MediaState, MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if !self.binding.single_tab_isolated {
            self.fail_closed_isolation();
            return Err(MediaError::TabIsolationUnavailable);
        }
        if now_ms >= self.binding.expires_at_ms {
            self.frame_buffer.clear();
            self.clear_lease_holder();
            self.state = MediaState::Failed;
            return Err(MediaError::SessionExpired);
        }
        if self.state != MediaState::PausedSensitive {
            return Err(MediaError::InvalidState(self.state));
        }
        if !self.owner_auth_completed {
            return Err(MediaError::OwnerRequired);
        }
        if let Some(reason) = check_navigation_sensitivity(current_url, allowed_origins) {
            self.last_block_reason = Some(reason);
            return Err(MediaError::SensitiveBlocked(reason));
        }

        self.pending_owner_auth = None;
        self.last_block_reason = None;
        self.transport = Some(transport);
        self.state = match transport {
            TransportPath::NoisePreview => MediaState::PreviewFallback,
            TransportPath::DirectIce | TransportPath::PrivateTurn => MediaState::Streaming,
        };
        Ok(self.state)
    }

    /// Pushes a frame into the bounded latest-frame buffer (`POL-MEDIA-05`).
    ///
    /// Rejects in `PausedSensitive` and `Revoked`, drops older buffered frames rather than
    /// queueing latency, and never triggers any LLM call.
    pub fn push_frame(&mut self, frame: VideoFrame) -> Result<(), MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if self.state == MediaState::PausedSensitive {
            return Err(MediaError::SensitiveBlocked(self.current_block_reason()));
        }
        if !matches!(self.state, MediaState::Streaming | MediaState::PreviewFallback | MediaState::HandedOff) {
            return Err(MediaError::InvalidState(self.state));
        }

        if let Err(err) = self.frame_buffer.push(frame) {
            if err == MediaError::QuotaExceeded {
                if self.state == MediaState::Streaming {
                    self.transport = Some(TransportPath::NoisePreview);
                    self.state = MediaState::PreviewFallback;
                } else if self.state == MediaState::PreviewFallback {
                    self.state = MediaState::Idle;
                }
            }
            return Err(err);
        }
        Ok(())
    }

    /// Acquires an exclusive Phase 2 user `BrowserLease` (`POL-MEDIA-04`).
    pub fn request_user_lease(
        &mut self,
        device_id: &str,
        lease_id: impl Into<String>,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<BrowserLease, MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if self.state == MediaState::PausedSensitive {
            return Err(MediaError::SensitiveBlocked(self.current_block_reason()));
        }
        if self.state == MediaState::Failed {
            return Err(MediaError::InvalidState(self.state));
        }
        if device_id != self.binding.device_id {
            return Err(MediaError::DeviceMismatch);
        }
        if ttl_ms <= 0 {
            return Err(MediaError::LeaseExpired);
        }
        if self.lease.holder != LeaseHolder::None && now_ms < self.lease.expires_at_ms {
            return Err(MediaError::LeaseBusy);
        }

        self.lease.generation = self.lease.generation.saturating_add(1);
        self.lease.lease_id = lease_id.into();
        self.lease.holder = LeaseHolder::User { device_id: device_id.to_string() };
        self.lease.expires_at_ms = now_ms.saturating_add(ttl_ms);
        self.ai_resume_authorized = false;
        self.state = MediaState::HandedOff;
        Ok(self.lease.clone())
    }

    /// Explicitly releases a user `BrowserLease`, recording authorization for AI resume (`POL-MEDIA-04`).
    pub fn release_user_lease(&mut self, device_id: &str) -> Result<(), MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        match &self.lease.holder {
            LeaseHolder::User { device_id: holder } if holder == device_id => {}
            _ => return Err(MediaError::LeaseMismatch),
        }

        self.clear_lease_holder();
        self.ai_resume_authorized = true;
        if self.state == MediaState::HandedOff {
            self.state = match self.transport {
                Some(TransportPath::NoisePreview) => MediaState::PreviewFallback,
                Some(TransportPath::DirectIce | TransportPath::PrivateTurn) => MediaState::Streaming,
                None => MediaState::Idle,
            };
        }
        Ok(())
    }

    /// Advances `viewport_version` on resize, rotation, or tab change so stale inputs fail closed.
    pub fn bump_viewport_version(&mut self) -> u64 {
        self.lease.viewport_version = self.lease.viewport_version.saturating_add(1);
        self.lease.viewport_version
    }

    /// Validates an incoming remote `BrowserInputEnvelope` (`POL-MEDIA-04`).
    ///
    /// Rejects on `PausedSensitive` (strict precedence), `Revoked`, wrong device/lease,
    /// expired TTL, stale `generation`, stale `viewport_version`, or duplicate `action_id`.
    pub fn validate_browser_input(&mut self, input: &BrowserInputEnvelope, now_ms: i64) -> Result<(), MediaError> {
        if self.state == MediaState::Revoked {
            return Err(MediaError::SessionRevoked);
        }
        if self.state == MediaState::PausedSensitive {
            return Err(MediaError::SensitiveBlocked(self.current_block_reason()));
        }
        if self.state != MediaState::HandedOff {
            return Err(MediaError::InvalidState(self.state));
        }
        match &self.lease.holder {
            LeaseHolder::User { device_id }
                if device_id == &input.device_id && device_id == &self.binding.device_id => {}
            _ => return Err(MediaError::DeviceMismatch),
        }
        if input.browser_session_id != self.lease.browser_session_id || input.lease_id != self.lease.lease_id {
            return Err(MediaError::LeaseMismatch);
        }
        if now_ms >= self.lease.expires_at_ms {
            return Err(MediaError::LeaseExpired);
        }
        if input.generation != self.lease.generation {
            return Err(MediaError::StaleGeneration { expected: self.lease.generation, got: input.generation });
        }
        if input.viewport_version != self.lease.viewport_version {
            return Err(MediaError::StaleViewport {
                expected: self.lease.viewport_version,
                got: input.viewport_version,
            });
        }
        if input.action_id.trim().is_empty() {
            return Err(MediaError::EmptyActionId);
        }
        if !self.seen_action_ids.insert(input.action_id.clone()) {
            return Err(MediaError::DuplicateAction(input.action_id.clone()));
        }
        Ok(())
    }

    /// Returns `true` only when explicit user lease release or Owner auth completion has been
    /// recorded and the session is neither paused on a sensitive screen nor revoked (`POL-MEDIA-04`).
    pub fn can_ai_resume_browser(&self) -> bool {
        if matches!(self.state, MediaState::PausedSensitive | MediaState::Revoked | MediaState::Failed) {
            return false;
        }
        if matches!(self.lease.holder, LeaseHolder::User { .. }) {
            return false;
        }
        self.ai_resume_authorized || self.owner_auth_completed
    }

    /// Immediately revokes a device's media session, lease, and frame buffer (`POL-SEC-04`, `T28`).
    pub fn revoke_device(&mut self, device_id: &str) -> bool {
        let holder_matches = matches!(
            &self.lease.holder,
            LeaseHolder::User { device_id: h } if h == device_id
        );
        if self.binding.device_id != device_id && !holder_matches {
            return false;
        }
        self.state = MediaState::Revoked;
        self.frame_buffer.clear();
        self.clear_lease_holder();
        self.pending_owner_auth = None;
        self.ai_resume_authorized = false;
        self.owner_auth_completed = false;
        true
    }

    fn fail_closed_isolation(&mut self) {
        self.frame_buffer.clear();
        self.clear_lease_holder();
        self.last_block_reason = Some(SensitiveBlockReason::TabIsolationUnavailable);
        self.state = MediaState::Failed;
    }

    fn clear_lease_holder(&mut self) {
        if self.lease.holder != LeaseHolder::None {
            self.lease.generation = self.lease.generation.saturating_add(1);
        }
        self.lease.holder = LeaseHolder::None;
        self.lease.lease_id.clear();
        self.lease.expires_at_ms = 0;
    }

    fn current_block_reason(&self) -> SensitiveBlockReason {
        self.last_block_reason.unwrap_or(SensitiveBlockReason::AuthDomainRedirect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_binding(single_tab_isolated: bool) -> MediaSessionBinding {
        MediaSessionBinding {
            media_session_id: "media-001".to_string(),
            browser_session_id: "browser-001".to_string(),
            device_id: "device-author-1".to_string(),
            author_id: "author-1".to_string(),
            task_id: "task-001".to_string(),
            expires_at_ms: 100_000,
            single_tab_isolated,
        }
    }

    fn sample_frame(frame_id: u64, size: usize) -> VideoFrame {
        VideoFrame {
            frame_id,
            timestamp_ms: 1_000 + frame_id as i64,
            width: 1280,
            height: 720,
            payload_bytes: vec![0xAA; size],
        }
    }

    #[test]
    fn single_tab_isolation_failure_transitions_to_failed_without_desktop_fallback() {
        let mut session = MediaSession::new(sample_binding(false), MediaQuota::default());

        let err =
            session.start_view(TransportPath::DirectIce, 1_000).expect_err("non-isolated capture must fail closed");
        assert_eq!(err, MediaError::TabIsolationUnavailable);
        assert_eq!(session.state(), MediaState::Failed);
        assert_eq!(session.last_block_reason(), Some(SensitiveBlockReason::TabIsolationUnavailable));
        assert_eq!(session.transport(), None);
        assert_eq!(session.push_frame(sample_frame(1, 64)), Err(MediaError::InvalidState(MediaState::Failed)));
    }

    #[test]
    fn pre_navigation_gate_pauses_before_auth_redirect() {
        let allowed = vec![
            "https://blog.naver.com".to_string(),
            "https://editor.blog.naver.com".to_string(),
            "https://*.tistory.com".to_string(),
        ];

        assert_eq!(check_navigation_sensitivity("https://editor.blog.naver.com/write", &allowed), None);
        assert_eq!(check_navigation_sensitivity("https://myblog.tistory.com/manage/newpost", &allowed), None);
        assert_eq!(
            check_navigation_sensitivity("https://nid.naver.com/nidlogin.login", &allowed),
            Some(SensitiveBlockReason::AuthDomainRedirect)
        );
        assert_eq!(
            check_navigation_sensitivity("https://accounts.kakao.com/login", &allowed),
            Some(SensitiveBlockReason::AuthDomainRedirect)
        );
        assert_eq!(
            check_navigation_sensitivity("https://accounts.google.com/o/oauth2/auth", &allowed),
            Some(SensitiveBlockReason::AuthDomainRedirect)
        );
        assert_eq!(
            check_navigation_sensitivity("https://pay.naver.com/order", &allowed),
            Some(SensitiveBlockReason::PaymentOrCheckout)
        );
        assert_eq!(
            check_navigation_sensitivity("https://blog.naver.com/security/2fa/verify", &allowed),
            Some(SensitiveBlockReason::PasswordOrOtpField)
        );
        assert_eq!(
            check_navigation_sensitivity("https://evil.example.com/blog", &allowed),
            Some(SensitiveBlockReason::OriginOutsideAllowlist)
        );
        assert_eq!(
            check_navigation_sensitivity("javascript:alert(1)", &allowed),
            Some(SensitiveBlockReason::OriginOutsideAllowlist)
        );

        let mut session = MediaSession::new(sample_binding(true), MediaQuota::default());
        session.start_view(TransportPath::DirectIce, 1_000).unwrap();
        session.mark_streaming(1_100).unwrap();
        session.push_frame(sample_frame(1, 128)).unwrap();
        assert!(session.frame_buffer().latest().is_some());

        let blocked = session
            .on_pre_navigation("https://nid.naver.com/nidlogin.login", &allowed)
            .expect_err("auth redirect must pause before navigation");
        assert_eq!(blocked, SensitiveBlockReason::AuthDomainRedirect);
        assert_eq!(session.state(), MediaState::PausedSensitive);
        assert!(session.frame_buffer().latest().is_none());
    }

    #[test]
    fn sensitive_screen_stops_stream_and_input_with_strict_precedence() {
        let mut session = MediaSession::new(sample_binding(true), MediaQuota::default());
        session.start_view(TransportPath::DirectIce, 1_000).unwrap();
        session.mark_streaming(1_100).unwrap();
        session.push_frame(sample_frame(1, 100)).unwrap();

        let lease = session.request_user_lease("device-author-1", "lease-1", 1_200, 30_000).unwrap();
        assert_eq!(session.state(), MediaState::HandedOff);

        // Triggering sensitive state overrides HandedOff, clears frames, and revokes active lease.
        session.trigger_sensitive(SensitiveBlockReason::PasswordOrOtpField);
        assert_eq!(session.state(), MediaState::PausedSensitive);
        assert!(session.frame_buffer().latest().is_none());
        assert_eq!(session.lease().holder, LeaseHolder::None);
        assert!(!session.can_ai_resume_browser());

        assert_eq!(
            session.push_frame(sample_frame(2, 100)),
            Err(MediaError::SensitiveBlocked(SensitiveBlockReason::PasswordOrOtpField))
        );

        let input = BrowserInputEnvelope {
            device_id: "device-author-1".to_string(),
            browser_session_id: "browser-001".to_string(),
            lease_id: lease.lease_id,
            generation: lease.generation,
            viewport_version: lease.viewport_version,
            frame_id: 1,
            action_id: "act-1".to_string(),
        };
        assert_eq!(
            session.validate_browser_input(&input, 1_500),
            Err(MediaError::SensitiveBlocked(SensitiveBlockReason::PasswordOrOtpField))
        );
        assert_eq!(
            session.request_user_lease("device-author-1", "lease-2", 1_600, 30_000),
            Err(MediaError::SensitiveBlocked(SensitiveBlockReason::PasswordOrOtpField))
        );
    }

    #[test]
    fn owner_host_auth_help_escalation_requires_owner_to_resume() {
        let allowed = vec!["https://blog.naver.com".to_string()];
        let mut session = MediaSession::new(sample_binding(true), MediaQuota::default());
        session.start_view(TransportPath::PrivateTurn, 1_000).unwrap();
        session.mark_streaming(1_100).unwrap();

        let req = session.request_owner_host_auth_help(SensitiveBlockReason::AuthDomainRedirect, 1_200).unwrap();
        assert_eq!(session.state(), MediaState::PausedSensitive);
        assert!(!req.completed_by_owner);
        assert!(!session.can_ai_resume_browser());

        // Non-owner cannot complete escalation or resume.
        assert_eq!(session.complete_owner_host_auth_help(false), Err(MediaError::OwnerRequired));
        assert_eq!(
            session.resume_after_sensitive("https://blog.naver.com/post", &allowed, TransportPath::PrivateTurn, 1_300),
            Err(MediaError::OwnerRequired)
        );

        // Owner completes local auth on Mac Host.
        session.complete_owner_host_auth_help(true).unwrap();
        assert!(session.pending_owner_auth().unwrap().completed_by_owner);

        // Still cannot resume while URL remains on a sensitive auth domain.
        assert_eq!(
            session.resume_after_sensitive(
                "https://nid.naver.com/nidlogin.login",
                &allowed,
                TransportPath::PrivateTurn,
                1_400
            ),
            Err(MediaError::SensitiveBlocked(SensitiveBlockReason::AuthDomainRedirect))
        );
        assert_eq!(session.state(), MediaState::PausedSensitive);

        // Once back on an allowed non-sensitive origin, resuming succeeds.
        let resumed = session
            .resume_after_sensitive("https://blog.naver.com/post", &allowed, TransportPath::PrivateTurn, 1_500)
            .unwrap();
        assert_eq!(resumed, MediaState::Streaming);
        assert!(session.can_ai_resume_browser());
    }

    #[test]
    fn stale_lease_generation_and_duplicate_action_rejected() {
        let mut session = MediaSession::new(sample_binding(true), MediaQuota::default());
        session.start_view(TransportPath::DirectIce, 1_000).unwrap();
        session.mark_streaming(1_100).unwrap();
        assert!(!session.can_ai_resume_browser());

        let lease1 = session.request_user_lease("device-author-1", "lease-1", 1_200, 10_000).unwrap();
        assert_eq!(lease1.generation, 1);

        // Concurrent lease attempt while active fails.
        assert_eq!(session.request_user_lease("device-author-1", "lease-2", 1_250, 10_000), Err(MediaError::LeaseBusy));

        let valid_input = BrowserInputEnvelope {
            device_id: "device-author-1".to_string(),
            browser_session_id: "browser-001".to_string(),
            lease_id: "lease-1".to_string(),
            generation: 1,
            viewport_version: 1,
            frame_id: 10,
            action_id: "action-unique-1".to_string(),
        };
        session.validate_browser_input(&valid_input, 1_300).unwrap();

        // Duplicate action_id is rejected.
        assert_eq!(
            session.validate_browser_input(&valid_input, 1_310),
            Err(MediaError::DuplicateAction("action-unique-1".to_string()))
        );

        // Stale viewport version is rejected after viewport change.
        let new_vp = session.bump_viewport_version();
        assert_eq!(new_vp, 2);
        let stale_vp_input = BrowserInputEnvelope { action_id: "action-unique-2".to_string(), ..valid_input.clone() };
        assert_eq!(
            session.validate_browser_input(&stale_vp_input, 1_320),
            Err(MediaError::StaleViewport { expected: 2, got: 1 })
        );

        // Release and acquire a new lease -> generation advances, old generation rejected.
        session.release_user_lease("device-author-1").unwrap();
        assert!(session.can_ai_resume_browser());

        let lease2 = session.request_user_lease("device-author-1", "lease-2", 1_400, 10_000).unwrap();
        assert!(lease2.generation > lease1.generation);

        let stale_gen_input = BrowserInputEnvelope {
            lease_id: "lease-2".to_string(),
            generation: lease1.generation,
            viewport_version: new_vp,
            action_id: "action-unique-3".to_string(),
            ..valid_input
        };
        assert_eq!(
            session.validate_browser_input(&stale_gen_input, 1_450),
            Err(MediaError::StaleGeneration { expected: lease2.generation, got: lease1.generation })
        );

        // Expired lease TTL is rejected.
        let expired_input = BrowserInputEnvelope {
            lease_id: "lease-2".to_string(),
            generation: lease2.generation,
            viewport_version: new_vp,
            action_id: "action-unique-4".to_string(),
            ..stale_gen_input
        };
        assert_eq!(session.validate_browser_input(&expired_input, 20_000), Err(MediaError::LeaseExpired));
    }

    #[test]
    fn revoke_terminates_peer_lease_and_frame_buffer() {
        let mut session = MediaSession::new(sample_binding(true), MediaQuota::default());
        session.start_view(TransportPath::DirectIce, 1_000).unwrap();
        session.mark_streaming(1_100).unwrap();
        session.push_frame(sample_frame(1, 256)).unwrap();
        let lease = session.request_user_lease("device-author-1", "lease-1", 1_200, 10_000).unwrap();

        // Unrelated device id does not revoke this session.
        assert!(!session.revoke_device("device-other"));
        assert_eq!(session.state(), MediaState::HandedOff);

        // Revoking the bound device terminates everything immediately.
        assert!(session.revoke_device("device-author-1"));
        assert_eq!(session.state(), MediaState::Revoked);
        assert_eq!(session.lease().holder, LeaseHolder::None);
        assert!(session.frame_buffer().latest().is_none());
        assert!(!session.can_ai_resume_browser());

        assert_eq!(session.push_frame(sample_frame(2, 64)), Err(MediaError::SessionRevoked));
        let input = BrowserInputEnvelope {
            device_id: "device-author-1".to_string(),
            browser_session_id: "browser-001".to_string(),
            lease_id: lease.lease_id,
            generation: lease.generation,
            viewport_version: lease.viewport_version,
            frame_id: 1,
            action_id: "act-revoked".to_string(),
        };
        assert_eq!(session.validate_browser_input(&input, 1_300), Err(MediaError::SessionRevoked));
        assert_eq!(session.start_view(TransportPath::DirectIce, 1_400), Err(MediaError::SessionRevoked));
    }

    #[test]
    fn bounded_frame_buffer_drops_old_frames_and_never_triggers_llm() {
        let quota = MediaQuota { max_bytes_budget: 300, max_bitrate_kbps: 1_000, max_concurrent_viewers: 1 };
        let mut session = MediaSession::new(sample_binding(true), quota);
        assert!(!session.frame_triggers_llm());
        assert!(!session.frame_buffer().frame_triggers_llm());

        session.start_view(TransportPath::DirectIce, 1_000).unwrap();
        session.mark_streaming(1_100).unwrap();

        session.push_frame(sample_frame(1, 100)).unwrap();
        session.push_frame(sample_frame(2, 100)).unwrap();
        session.push_frame(sample_frame(3, 100)).unwrap();

        assert_eq!(session.frame_buffer().dropped_frames(), 2);
        assert_eq!(session.frame_buffer().bytes_sent(), 300);
        assert_eq!(session.frame_buffer().latest().unwrap().frame_id, 3);
        assert!(!session.frame_triggers_llm());

        // Exceeding max_bytes_budget fails closed and degrades to PreviewFallback.
        assert_eq!(session.push_frame(sample_frame(4, 1)), Err(MediaError::QuotaExceeded));
        assert_eq!(session.state(), MediaState::PreviewFallback);
        assert_eq!(session.frame_buffer().latest().unwrap().frame_id, 3);
    }
}
