//! Low-frequency encrypted `PreviewFallbackEnvelope` for JPEG/WebP preview frames
//! when WebRTC is unavailable (`POL-MEDIA-02`, `POL-MEDIA-05`, `POL-SEC-03`).
//!
//! Strictly enforces a maximum byte cap and completely blocks frame creation/return
//! whenever a session is in `MediaState::PausedSensitive`.

use crate::{MediaSession, MediaState, SensitiveBlockReason};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Default maximum encrypted preview frame size (256 KiB).
pub const DEFAULT_MAX_PREVIEW_BYTES: usize = 256 * 1024;

/// Default minimum interval between preview fallback frames (1,000 ms = 1 fps).
pub const DEFAULT_MIN_PREVIEW_INTERVAL_MS: i64 = 1_000;

/// Supported low-frequency preview image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewFormat {
    Jpeg,
    WebP,
}

/// Policy bounding preview frame size and cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewPolicy {
    pub max_frame_bytes: usize,
    pub min_interval_ms: i64,
}

impl Default for PreviewPolicy {
    fn default() -> Self {
        Self { max_frame_bytes: DEFAULT_MAX_PREVIEW_BYTES, min_interval_ms: DEFAULT_MIN_PREVIEW_INTERVAL_MS }
    }
}

/// Errors returned by fail-closed preview fallback frame creation/validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewError {
    SensitiveBlocked(SensitiveBlockReason),
    SessionRevoked,
    InvalidState(MediaState),
    FrameTooLarge { actual: usize, max: usize },
    EmptyCiphertext,
    EmptyNonce,
    RateLimited { elapsed_ms: i64, min_interval_ms: i64 },
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SensitiveBlocked(reason) => {
                write!(f, "preview fallback frame blocked in PausedSensitive: {reason:?}")
            }
            Self::SessionRevoked => write!(f, "preview fallback blocked: media session revoked"),
            Self::InvalidState(state) => {
                write!(f, "preview fallback not permitted in media state {state:?}")
            }
            Self::FrameTooLarge { actual, max } => {
                write!(f, "preview frame size {actual} bytes exceeds cap {max} bytes")
            }
            Self::EmptyCiphertext => write!(f, "preview frame ciphertext must not be empty"),
            Self::EmptyNonce => write!(f, "preview frame encryption nonce must not be empty"),
            Self::RateLimited { elapsed_ms, min_interval_ms } => {
                write!(f, "preview frame cadence exceeded: elapsed {elapsed_ms}ms < min {min_interval_ms}ms")
            }
        }
    }
}

impl std::error::Error for PreviewError {}

/// Encrypted low-frequency JPEG/WebP preview frame envelope (`POL-MEDIA-02`, `POL-MEDIA-05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewFallbackEnvelope {
    pub media_session_id: String,
    pub frame_id: u64,
    pub timestamp_ms: i64,
    pub width: u32,
    pub height: u32,
    pub format: PreviewFormat,
    pub nonce: Vec<u8>,
    pub ciphertext: Vec<u8>,
}

impl PreviewFallbackEnvelope {
    /// Creates a validated `PreviewFallbackEnvelope` for an active `MediaSession`.
    ///
    /// Fail-closed invariants:
    /// - Completely blocks frame creation/return when `session.state() == MediaState::PausedSensitive`.
    /// - Rejects `Revoked` and non-preview states.
    /// - Rejects empty ciphertext/nonce and payloads exceeding `policy.max_frame_bytes`.
    /// - Enforces low-frequency cadence via `last_emitted_ms` and `policy.min_interval_ms`.
    #[allow(clippy::too_many_arguments)]
    pub fn build_for_session(
        session: &MediaSession,
        policy: PreviewPolicy,
        last_emitted_ms: Option<i64>,
        frame_id: u64,
        timestamp_ms: i64,
        width: u32,
        height: u32,
        format: PreviewFormat,
        nonce: Vec<u8>,
        ciphertext: Vec<u8>,
    ) -> Result<Self, PreviewError> {
        match session.state() {
            MediaState::PausedSensitive => {
                let reason = session.last_block_reason().unwrap_or(SensitiveBlockReason::ManualHandoff);
                return Err(PreviewError::SensitiveBlocked(reason));
            }
            MediaState::Revoked => return Err(PreviewError::SessionRevoked),
            MediaState::PreviewFallback => {}
            other => return Err(PreviewError::InvalidState(other)),
        }

        if nonce.is_empty() {
            return Err(PreviewError::EmptyNonce);
        }
        if ciphertext.is_empty() {
            return Err(PreviewError::EmptyCiphertext);
        }
        if ciphertext.len() > policy.max_frame_bytes {
            return Err(PreviewError::FrameTooLarge { actual: ciphertext.len(), max: policy.max_frame_bytes });
        }
        if let Some(prev_ms) = last_emitted_ms {
            let elapsed_ms = timestamp_ms.saturating_sub(prev_ms);
            if elapsed_ms < policy.min_interval_ms {
                return Err(PreviewError::RateLimited { elapsed_ms, min_interval_ms: policy.min_interval_ms });
            }
        }

        Ok(Self {
            media_session_id: session.binding().media_session_id.clone(),
            frame_id,
            timestamp_ms,
            width,
            height,
            format,
            nonce,
            ciphertext,
        })
    }

    /// Explicit invariant (`POL-MEDIA-05`): preview fallback frames NEVER trigger an LLM call.
    pub const fn triggers_llm(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MediaQuota, MediaSessionBinding, TransportPath};

    fn preview_session() -> MediaSession {
        let binding = MediaSessionBinding {
            media_session_id: "ms-prev-1".into(),
            browser_session_id: "bs-prev-1".into(),
            device_id: "dev-1".into(),
            author_id: "author-a".into(),
            task_id: "task-1".into(),
            expires_at_ms: 100_000,
            single_tab_isolated: true,
        };
        let mut session = MediaSession::new(binding, MediaQuota::default());
        session.start_view(TransportPath::NoisePreview, 1_000).expect("enter preview fallback");
        session
    }

    #[test]
    fn preview_envelope_succeeds_for_jpeg_and_webp_within_bounds() {
        let session = preview_session();
        let policy = PreviewPolicy { max_frame_bytes: 1024, min_interval_ms: 1_000 };

        let jpeg = PreviewFallbackEnvelope::build_for_session(
            &session,
            policy,
            None,
            1,
            2_000,
            1280,
            720,
            PreviewFormat::Jpeg,
            vec![1; 12],
            vec![0xAB; 512],
        )
        .expect("jpeg preview allowed");
        assert_eq!(jpeg.format, PreviewFormat::Jpeg);
        assert!(!jpeg.triggers_llm());

        let webp = PreviewFallbackEnvelope::build_for_session(
            &session,
            policy,
            Some(2_000),
            2,
            3_000,
            1280,
            720,
            PreviewFormat::WebP,
            vec![2; 12],
            vec![0xCD; 1024],
        )
        .expect("webp preview allowed at exact cap and interval");
        assert_eq!(webp.format, PreviewFormat::WebP);

        let encoded = serde_json::to_string(&webp).expect("serialize");
        let decoded: PreviewFallbackEnvelope = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, webp);
    }

    #[test]
    fn preview_envelope_completely_blocked_when_paused_sensitive() {
        let mut session = preview_session();
        session.trigger_sensitive(SensitiveBlockReason::PasswordOrOtpField);
        assert_eq!(session.state(), MediaState::PausedSensitive);

        let err = PreviewFallbackEnvelope::build_for_session(
            &session,
            PreviewPolicy::default(),
            None,
            1,
            2_000,
            1280,
            720,
            PreviewFormat::WebP,
            vec![1; 12],
            vec![0xAA; 64],
        )
        .unwrap_err();
        assert_eq!(err, PreviewError::SensitiveBlocked(SensitiveBlockReason::PasswordOrOtpField));
    }

    #[test]
    fn preview_envelope_enforces_max_bytes_cadence_and_non_empty_crypto_fields() {
        let session = preview_session();
        let policy = PreviewPolicy { max_frame_bytes: 128, min_interval_ms: 1_000 };

        // Exceeding byte cap fails closed.
        assert_eq!(
            PreviewFallbackEnvelope::build_for_session(
                &session,
                policy,
                None,
                1,
                2_000,
                800,
                600,
                PreviewFormat::Jpeg,
                vec![1; 12],
                vec![0xFF; 129],
            ),
            Err(PreviewError::FrameTooLarge { actual: 129, max: 128 })
        );

        // Violating low-frequency cadence fails closed.
        assert_eq!(
            PreviewFallbackEnvelope::build_for_session(
                &session,
                policy,
                Some(2_000),
                2,
                2_500,
                800,
                600,
                PreviewFormat::Jpeg,
                vec![1; 12],
                vec![0xFF; 64],
            ),
            Err(PreviewError::RateLimited { elapsed_ms: 500, min_interval_ms: 1_000 })
        );

        // Empty nonce / ciphertext fails closed.
        assert_eq!(
            PreviewFallbackEnvelope::build_for_session(
                &session,
                policy,
                None,
                3,
                4_000,
                800,
                600,
                PreviewFormat::WebP,
                vec![],
                vec![0xFF; 64],
            ),
            Err(PreviewError::EmptyNonce)
        );
        assert_eq!(
            PreviewFallbackEnvelope::build_for_session(
                &session,
                policy,
                None,
                4,
                5_000,
                800,
                600,
                PreviewFormat::WebP,
                vec![1; 12],
                vec![],
            ),
            Err(PreviewError::EmptyCiphertext)
        );
    }
}
