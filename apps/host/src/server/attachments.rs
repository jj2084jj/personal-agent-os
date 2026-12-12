//! Authenticated HTTP attachment upload for browser clients (`village-web`, `UX-14`).
//!
//! Saves uploaded bytes under the OS temp staging folder (`pao-web-attachments/`) — never inside
//! `~/.pao` — and returns the staged host path so `engine/attachments.rs` can copy it into the
//! active session's `<workspace>/attachments/` directory.

use super::Ctx;
use super::auth::{Role, ct_eq, lookup_device_session};
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

const MAX_UPLOAD_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Deserialize)]
pub(super) struct UploadAttachmentRequest {
    pub name: String,
    pub base64: String,
}

#[derive(Debug, Serialize)]
pub(super) struct UploadAttachmentResponse {
    pub path: String,
    pub name: String,
    pub size: usize,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
}

fn with_cors(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("POST, OPTIONS"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type"));
    resp
}

pub(super) async fn preflight() -> Response {
    with_cors(StatusCode::NO_CONTENT.into_response())
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")).map(str::trim).filter(|s| !s.is_empty())
}

fn authenticate_token(ctx: &Ctx, token: &str) -> Option<Role> {
    if ct_eq(token.as_bytes(), ctx.gateway.owner_token.as_bytes()) {
        return Some(Role::Owner);
    }
    if let Some(identity) = lookup_device_session(&ctx.device_sessions, token) {
        return Some(Role::Device(Some(identity)));
    }
    if ctx.gateway.device_token.as_ref().is_some_and(|d| ct_eq(token.as_bytes(), d.as_bytes())) {
        return Some(Role::Device(None));
    }
    None
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String =
        base.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0')).take(120).collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() { "attachment.bin".to_string() } else { trimmed.to_string() }
}

fn staging_root() -> PathBuf {
    std::env::temp_dir().join("pao-web-attachments")
}

pub(super) async fn upload_attachment(
    State(ctx): State<Arc<Ctx>>,
    headers: HeaderMap,
    Json(req): Json<UploadAttachmentRequest>,
) -> Response {
    let Some(token) = extract_bearer(&headers) else {
        return with_cors(
            (StatusCode::UNAUTHORIZED, Json(ErrorBody { error: "missing bearer token".into() })).into_response(),
        );
    };
    if authenticate_token(&ctx, token).is_none() {
        return with_cors(
            (StatusCode::UNAUTHORIZED, Json(ErrorBody { error: "invalid token".into() })).into_response(),
        );
    }

    let payload = req.base64.split_once(',').map(|(_, b64)| b64).unwrap_or(&req.base64).trim();
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload) else {
        return with_cors(
            (StatusCode::BAD_REQUEST, Json(ErrorBody { error: "invalid base64 payload".into() })).into_response(),
        );
    };
    if bytes.is_empty() || bytes.len() > MAX_UPLOAD_BYTES {
        return with_cors(
            (StatusCode::PAYLOAD_TOO_LARGE, Json(ErrorBody { error: "attachment must be 1B..10MiB".into() }))
                .into_response(),
        );
    }

    let safe_name = sanitize_filename(&req.name);
    let dir = staging_root();
    if let Err(err) = tokio::fs::create_dir_all(&dir).await {
        tracing::warn!(%err, "failed to create web attachment staging dir");
        return with_cors(
            (StatusCode::INTERNAL_SERVER_ERROR, Json(ErrorBody { error: "staging directory unavailable".into() }))
                .into_response(),
        );
    }

    let file_path = dir.join(format!("{}_{}", Uuid::now_v7(), safe_name));
    if let Err(err) = tokio::fs::write(&file_path, &bytes).await {
        tracing::warn!(%err, "failed to write uploaded web attachment");
        return with_cors(
            (StatusCode::INTERNAL_SERVER_ERROR, Json(ErrorBody { error: "failed to store attachment".into() }))
                .into_response(),
        );
    }

    with_cors(
        (
            StatusCode::OK,
            Json(UploadAttachmentResponse {
                path: file_path.to_string_lossy().into_owned(),
                name: safe_name,
                size: bytes.len(),
            }),
        )
            .into_response(),
    )
}

#[cfg(test)]
mod tests {
    use super::sanitize_filename;

    #[test]
    fn sanitize_filename_strips_traversal_and_control_chars() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\Users\\foo\\photo.png"), "photo.png");
        assert_eq!(sanitize_filename("..."), "attachment.bin");
        assert_eq!(sanitize_filename("경제_초안_v2.md"), "경제_초안_v2.md");
    }
}
