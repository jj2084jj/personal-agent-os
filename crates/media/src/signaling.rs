//! Fail-closed WebRTC signaling messages, DTLS identity binding, and short-lived
//! TURN credential policy (`POL-MEDIA-03`, `POL-SEC-03`, `T28`, `T29`).

use crate::{MediaSessionBinding, TransportPath};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Default maximum TTL for short-lived TURN credentials (5 minutes).
pub const DEFAULT_MAX_TURN_TTL_MS: i64 = 5 * 60 * 1_000;

/// Control-plane signaling messages exchanged over the authenticated Noise channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalingMessage {
    StartBrowserView { media_session_id: String, browser_session_id: String, preferred_transport: TransportPath },
    StopBrowserView { media_session_id: String, reason: Option<String> },
    MediaOffer { media_session_id: String, sdp: String, dtls_fingerprint: String },
    MediaAnswer { media_session_id: String, sdp: String, dtls_fingerprint: String },
    IceCandidate { media_session_id: String, candidate: String, sdp_mid: Option<String>, sdp_mline_index: Option<u16> },
}

/// Errors returned by fail-closed signaling, DTLS binding, and TURN policy checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalingError {
    MissingIdentityField(&'static str),
    InvalidDtlsFingerprint,
    DtlsFingerprintMismatch,
    IdentityMismatch(&'static str),
    BindingExpired,
    InvalidTurnTtl { requested_ms: i64, max_ms: i64 },
    EmptyTurnServerList,
    InvalidIceServerUri(String),
    PublicTurnFallbackForbidden(String),
}

impl fmt::Display for SignalingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingIdentityField(field) => {
                write!(f, "missing required DTLS identity binding field: {field}")
            }
            Self::InvalidDtlsFingerprint => {
                write!(f, "invalid or missing SDP DTLS sha-256 fingerprint")
            }
            Self::DtlsFingerprintMismatch => {
                write!(f, "presented DTLS fingerprint does not match bound fingerprint")
            }
            Self::IdentityMismatch(field) => {
                write!(f, "DTLS identity binding mismatch on field: {field}")
            }
            Self::BindingExpired => write!(f, "DTLS identity binding expired"),
            Self::InvalidTurnTtl { requested_ms, max_ms } => {
                write!(f, "invalid TURN credential TTL {requested_ms}ms (allowed 1..={max_ms}ms)")
            }
            Self::EmptyTurnServerList => write!(f, "TURN server URI list must not be empty"),
            Self::InvalidIceServerUri(uri) => write!(f, "invalid ICE/TURN server URI: {uri}"),
            Self::PublicTurnFallbackForbidden(uri) => {
                write!(f, "public ICE/TURN fallback forbidden in private mode: {uri}")
            }
        }
    }
}

impl std::error::Error for SignalingError {}

/// Binds an SDP DTLS fingerprint to an authenticated `(device_id, author_id, task_id, expires_at_ms)`.
///
/// Bare DTLS connections without a valid, unexpired identity binding are always rejected (`POL-MEDIA-03`, `T28`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DtlsIdentityBinding {
    pub dtls_fingerprint: String,
    pub device_id: String,
    pub author_id: String,
    pub task_id: String,
    pub expires_at_ms: i64,
}

impl DtlsIdentityBinding {
    pub fn new(
        dtls_fingerprint: impl Into<String>,
        device_id: impl Into<String>,
        author_id: impl Into<String>,
        task_id: impl Into<String>,
        expires_at_ms: i64,
    ) -> Result<Self, SignalingError> {
        let normalized_fp =
            normalize_dtls_fingerprint(&dtls_fingerprint.into()).ok_or(SignalingError::InvalidDtlsFingerprint)?;
        let device_id = device_id.into();
        let author_id = author_id.into();
        let task_id = task_id.into();
        if device_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("device_id"));
        }
        if author_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("author_id"));
        }
        if task_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("task_id"));
        }
        Ok(Self { dtls_fingerprint: normalized_fp, device_id, author_id, task_id, expires_at_ms })
    }

    /// Verifies that the presented DTLS fingerprint matches this binding, all identity fields match,
    /// and the binding has not expired.
    pub fn verify(
        &self,
        presented_fingerprint: &str,
        expected_device_id: &str,
        expected_author_id: &str,
        expected_task_id: &str,
        now_ms: i64,
    ) -> Result<(), SignalingError> {
        if self.device_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("device_id"));
        }
        if self.author_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("author_id"));
        }
        if self.task_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("task_id"));
        }
        if now_ms >= self.expires_at_ms {
            return Err(SignalingError::BindingExpired);
        }
        let bound_fp =
            normalize_dtls_fingerprint(&self.dtls_fingerprint).ok_or(SignalingError::InvalidDtlsFingerprint)?;
        let presented_fp =
            normalize_dtls_fingerprint(presented_fingerprint).ok_or(SignalingError::InvalidDtlsFingerprint)?;
        if bound_fp != presented_fp {
            return Err(SignalingError::DtlsFingerprintMismatch);
        }
        if self.device_id != expected_device_id {
            return Err(SignalingError::IdentityMismatch("device_id"));
        }
        if self.author_id != expected_author_id {
            return Err(SignalingError::IdentityMismatch("author_id"));
        }
        if self.task_id != expected_task_id {
            return Err(SignalingError::IdentityMismatch("task_id"));
        }
        Ok(())
    }

    /// Verifies a presented DTLS fingerprint against both this binding and an active `MediaSessionBinding`.
    pub fn verify_against_session(
        &self,
        presented_fingerprint: &str,
        session: &MediaSessionBinding,
        now_ms: i64,
    ) -> Result<(), SignalingError> {
        if now_ms >= session.expires_at_ms {
            return Err(SignalingError::BindingExpired);
        }
        self.verify(presented_fingerprint, &session.device_id, &session.author_id, &session.task_id, now_ms)
    }

    /// Verifies an SDP payload by extracting its `a=fingerprint:sha-256 ...` line and checking it
    /// against this binding and the expected session.
    pub fn verify_sdp(&self, sdp: &str, session: &MediaSessionBinding, now_ms: i64) -> Result<(), SignalingError> {
        let sdp_fp = extract_sdp_dtls_fingerprint(sdp).ok_or(SignalingError::InvalidDtlsFingerprint)?;
        self.verify_against_session(&sdp_fp, session, now_ms)
    }
}

/// Extracts the first `a=fingerprint:sha-256 <hex>` value from an SDP body.
pub fn extract_sdp_dtls_fingerprint(sdp: &str) -> Option<String> {
    for line in sdp.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("a=fingerprint:") {
            return normalize_dtls_fingerprint(rest);
        }
    }
    None
}

/// Normalizes a `sha-256 AA:BB:...` DTLS fingerprint into uppercase canonical form.
pub fn normalize_dtls_fingerprint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (algo, hex_part) = trimmed.split_once(char::is_whitespace)?;
    if !algo.eq_ignore_ascii_case("sha-256") {
        return None;
    }
    let hex_trimmed = hex_part.trim();
    let octets: Vec<&str> = hex_trimmed.split(':').collect();
    if octets.len() != 32 {
        return None;
    }
    if !octets.iter().all(|o| o.len() == 2 && o.bytes().all(|b| b.is_ascii_hexdigit())) {
        return None;
    }
    Some(format!("sha-256 {}", hex_trimmed.to_ascii_uppercase()))
}

/// Short-lived TURN credential issued under `TurnCredentialPolicy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCredential {
    pub username: String,
    pub credential: String,
    pub uris: Vec<String>,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub private_only: bool,
}

impl TurnCredential {
    pub const fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
    }
}

/// Policy governing short-lived TURN credential issuance and Tailscale private-mode isolation
/// (`POL-SEC-03`, `POL-MEDIA-05`, `T29`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCredentialPolicy {
    pub max_ttl_ms: i64,
    pub private_mode: bool,
    pub allowed_private_turn_uris: Vec<String>,
    pub public_turn_uris: Vec<String>,
}

impl TurnCredentialPolicy {
    pub fn new(
        private_mode: bool,
        max_ttl_ms: i64,
        allowed_private_turn_uris: Vec<String>,
        public_turn_uris: Vec<String>,
    ) -> Self {
        Self { max_ttl_ms, private_mode, allowed_private_turn_uris, public_turn_uris }
    }

    /// Issues a short-lived TURN credential for `(device_id, media_session_id)`.
    ///
    /// In `private_mode == true`, only private/Tailscale ICE/TURN URIs are permitted;
    /// any attempt to request or fall back to public STUN/TURN URIs fails closed.
    pub fn issue_credential(
        &self,
        device_id: &str,
        media_session_id: &str,
        requested_uris: &[String],
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<TurnCredential, SignalingError> {
        if device_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("device_id"));
        }
        if media_session_id.trim().is_empty() {
            return Err(SignalingError::MissingIdentityField("media_session_id"));
        }
        if self.max_ttl_ms <= 0 || ttl_ms <= 0 || ttl_ms > self.max_ttl_ms {
            return Err(SignalingError::InvalidTurnTtl { requested_ms: ttl_ms, max_ms: self.max_ttl_ms });
        }

        let uris = if requested_uris.is_empty() {
            if self.private_mode || !self.allowed_private_turn_uris.is_empty() {
                self.allowed_private_turn_uris.clone()
            } else {
                self.public_turn_uris.clone()
            }
        } else {
            requested_uris.to_vec()
        };

        self.validate_ice_uris(&uris)?;

        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let username = format!("{expires_at_ms}:{device_id}");
        let credential = derive_short_lived_token(&username, media_session_id, expires_at_ms);

        Ok(TurnCredential {
            username,
            credential,
            uris,
            issued_at_ms: now_ms,
            expires_at_ms,
            private_only: self.private_mode,
        })
    }

    /// Validates a list of ICE/STUN/TURN URIs against `private_mode`.
    pub fn validate_ice_uris(&self, uris: &[String]) -> Result<(), SignalingError> {
        if uris.is_empty() {
            return Err(SignalingError::EmptyTurnServerList);
        }
        for uri in uris {
            let host = parse_ice_uri_host(uri).ok_or_else(|| SignalingError::InvalidIceServerUri(uri.clone()))?;
            if self.private_mode {
                let explicitly_public = self.public_turn_uris.iter().any(|p| p == uri);
                if explicitly_public || !is_private_or_tailscale_host(&host) {
                    return Err(SignalingError::PublicTurnFallbackForbidden(uri.clone()));
                }
            }
        }
        Ok(())
    }

    /// Validates an ICE candidate string; in `private_mode`, rejects public `srflx`/`relay`
    /// candidates pointing at non-private addresses.
    pub fn validate_ice_candidate(&self, candidate: &str) -> Result<(), SignalingError> {
        if !self.private_mode {
            return Ok(());
        }
        let tokens: Vec<&str> = candidate.split_whitespace().collect();
        // RFC 5245: candidate:<foundation> <component> <protocol> <priority> <ip> <port> typ <type> ...
        if tokens.len() >= 8 && tokens[6] == "typ" {
            let addr = tokens[4];
            let cand_type = tokens[7];
            if (cand_type == "relay" || cand_type == "srflx") && !is_private_or_tailscale_host(addr) {
                return Err(SignalingError::PublicTurnFallbackForbidden(candidate.to_string()));
            }
        }
        Ok(())
    }
}

fn parse_ice_uri_host(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let rest = trimmed
        .strip_prefix("turns:")
        .or_else(|| trimmed.strip_prefix("turn:"))
        .or_else(|| trimmed.strip_prefix("stuns:"))
        .or_else(|| trimmed.strip_prefix("stun:"))?;
    let host_port = rest.split('?').next().unwrap_or("");
    if host_port.is_empty() || host_port.contains(char::is_whitespace) {
        return None;
    }
    if let Some(after_open) = host_port.strip_prefix('[') {
        let end = after_open.find(']')?;
        let host = &after_open[..end];
        if host.is_empty() { None } else { Some(host.to_ascii_lowercase()) }
    } else {
        let host = host_port.split(':').next().unwrap_or("");
        if host.is_empty() { None } else { Some(host.to_ascii_lowercase()) }
    }
}

fn is_private_or_tailscale_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    if lower.ends_with(".ts.net") || lower.ends_with(".tailscale.internal") || lower.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = lower.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                // RFC 1918, loopback, link-local, or Tailscale CGNAT (100.64.0.0/10)
                v4.is_private() || v4.is_loopback() || v4.is_link_local() || (a == 100 && (64..=127).contains(&b))
            }
            std::net::IpAddr::V6(v6) => {
                let s0 = v6.segments()[0];
                // Loopback, ULA (fc00::/7, includes Tailscale fd7a:115c:a1e0::/48), link-local
                v6.is_loopback() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

fn derive_short_lived_token(username: &str, media_session_id: &str, expires_at_ms: i64) -> String {
    // Deterministic FNV-1a64 domain-separated token (pure, zero I/O; real Host swaps in HMAC-SHA1).
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in username
        .as_bytes()
        .iter()
        .chain(b"|")
        .chain(media_session_id.as_bytes())
        .chain(b"|")
        .chain(&expires_at_ms.to_be_bytes())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("pao-turn-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_FP: &str =
        "sha-256 01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF";
    const OTHER_FP: &str =
        "sha-256 FF:EE:DD:CC:BB:AA:99:88:77:66:55:44:33:22:11:00:FF:EE:DD:CC:BB:AA:99:88:77:66:55:44:33:22:11:00";

    fn sample_session() -> MediaSessionBinding {
        MediaSessionBinding {
            media_session_id: "ms-1".into(),
            browser_session_id: "bs-1".into(),
            device_id: "dev-iphone-1".into(),
            author_id: "author-a".into(),
            task_id: "task-42".into(),
            expires_at_ms: 100_000,
            single_tab_isolated: true,
        }
    }

    #[test]
    fn signaling_message_serde_round_trip() {
        let messages = vec![
            SignalingMessage::StartBrowserView {
                media_session_id: "ms-1".into(),
                browser_session_id: "bs-1".into(),
                preferred_transport: TransportPath::DirectIce,
            },
            SignalingMessage::MediaOffer {
                media_session_id: "ms-1".into(),
                sdp: format!("v=0\r\na=fingerprint:{SAMPLE_FP}\r\n"),
                dtls_fingerprint: SAMPLE_FP.into(),
            },
            SignalingMessage::MediaAnswer {
                media_session_id: "ms-1".into(),
                sdp: format!("v=0\r\na=fingerprint:{SAMPLE_FP}\r\n"),
                dtls_fingerprint: SAMPLE_FP.into(),
            },
            SignalingMessage::IceCandidate {
                media_session_id: "ms-1".into(),
                candidate: "candidate:1 1 udp 2130706431 100.64.0.10 54321 typ host".into(),
                sdp_mid: Some("0".into()),
                sdp_mline_index: Some(0),
            },
            SignalingMessage::StopBrowserView { media_session_id: "ms-1".into(), reason: Some("user_closed".into()) },
        ];

        for msg in messages {
            let encoded = serde_json::to_string(&msg).expect("serialize");
            let decoded: SignalingMessage = serde_json::from_str(&encoded).expect("deserialize");
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn dtls_identity_binding_rejects_bare_dtls_mismatch_and_expiry() {
        let session = sample_session();

        // Bare DTLS without device_id/author_id/task_id is forbidden.
        assert_eq!(
            DtlsIdentityBinding::new(SAMPLE_FP, "", "author-a", "task-42", 90_000),
            Err(SignalingError::MissingIdentityField("device_id"))
        );
        assert_eq!(
            DtlsIdentityBinding::new(SAMPLE_FP, "dev-iphone-1", "", "task-42", 90_000),
            Err(SignalingError::MissingIdentityField("author_id"))
        );
        assert_eq!(
            DtlsIdentityBinding::new(SAMPLE_FP, "dev-iphone-1", "author-a", "", 90_000),
            Err(SignalingError::MissingIdentityField("task_id"))
        );

        let binding =
            DtlsIdentityBinding::new(SAMPLE_FP, "dev-iphone-1", "author-a", "task-42", 90_000).expect("valid binding");

        // Valid verification succeeds (case-insensitive fingerprint match).
        assert!(binding.verify_against_session(&SAMPLE_FP.to_lowercase(), &session, 50_000).is_ok());

        // SDP fingerprint extraction & verification succeeds.
        let sdp = format!("v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=fingerprint:{SAMPLE_FP}\r\n");
        assert!(binding.verify_sdp(&sdp, &session, 50_000).is_ok());

        // Mismatched fingerprint fails closed.
        assert_eq!(
            binding.verify_against_session(OTHER_FP, &session, 50_000),
            Err(SignalingError::DtlsFingerprintMismatch)
        );

        // Wrong device/author/task fails closed.
        let mut wrong_author = session.clone();
        wrong_author.author_id = "author-b".into();
        assert_eq!(
            binding.verify_against_session(SAMPLE_FP, &wrong_author, 50_000),
            Err(SignalingError::IdentityMismatch("author_id"))
        );

        // Expired binding fails closed.
        assert_eq!(binding.verify_against_session(SAMPLE_FP, &session, 90_000), Err(SignalingError::BindingExpired));
    }

    #[test]
    fn turn_credential_policy_enforces_short_lived_ttl() {
        let policy = TurnCredentialPolicy::new(
            false,
            DEFAULT_MAX_TURN_TTL_MS,
            vec!["turns:turn.host.ts.net:5349".into()],
            vec!["turns:turn.public.example.com:5349".into()],
        );

        let cred = policy.issue_credential("dev-1", "ms-1", &[], 10_000, 60_000).expect("short-lived credential");
        assert_eq!(cred.expires_at_ms, 70_000);
        assert!(!cred.is_expired(69_999));
        assert!(cred.is_expired(70_000));

        // Exceeding max TTL or non-positive TTL fails closed.
        assert_eq!(
            policy.issue_credential("dev-1", "ms-1", &[], 10_000, DEFAULT_MAX_TURN_TTL_MS + 1),
            Err(SignalingError::InvalidTurnTtl {
                requested_ms: DEFAULT_MAX_TURN_TTL_MS + 1,
                max_ms: DEFAULT_MAX_TURN_TTL_MS,
            })
        );
        assert_eq!(
            policy.issue_credential("dev-1", "ms-1", &[], 10_000, 0),
            Err(SignalingError::InvalidTurnTtl { requested_ms: 0, max_ms: DEFAULT_MAX_TURN_TTL_MS })
        );
    }

    #[test]
    fn private_mode_forbids_public_turn_fallback() {
        let policy = TurnCredentialPolicy::new(
            true,
            DEFAULT_MAX_TURN_TTL_MS,
            vec!["turns:turn.host.ts.net:5349".into(), "turn:100.64.10.2:3478".into()],
            vec!["turns:turn.public.example.com:5349".into()],
        );

        // Private Tailscale TURN succeeds.
        let ok = policy.issue_credential("dev-1", "ms-1", &[], 1_000, 60_000).expect("private turn allowed");
        assert!(ok.private_only);

        // Explicitly requesting public TURN or STUN in private_mode fails closed.
        let public_turn = vec!["turns:turn.public.example.com:5349".to_string()];
        assert_eq!(
            policy.issue_credential("dev-1", "ms-1", &public_turn, 1_000, 60_000),
            Err(SignalingError::PublicTurnFallbackForbidden("turns:turn.public.example.com:5349".into()))
        );

        let public_stun = vec!["stun:stun.l.google.com:19302".to_string()];
        assert_eq!(
            policy.validate_ice_uris(&public_stun),
            Err(SignalingError::PublicTurnFallbackForbidden("stun:stun.l.google.com:19302".into()))
        );

        // Public relay/srflx ICE candidates are blocked in private_mode, while Tailscale CGNAT is allowed.
        assert!(policy.validate_ice_candidate("candidate:1 1 udp 16777215 100.64.10.2 50000 typ relay").is_ok());
        assert!(matches!(
            policy.validate_ice_candidate("candidate:2 1 udp 16777215 203.0.113.5 50000 typ relay"),
            Err(SignalingError::PublicTurnFallbackForbidden(_))
        ));
    }
}
