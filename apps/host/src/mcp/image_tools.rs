//! Host-mediated Gemini image generation MCP tool (`generate_image`).
//!
//! Reads the Gemini API key from PAO Vault (`google-api-key`, saved via Settings -> `google-direct`)
//! or host env (`GEMINI_API_KEY` / `GOOGLE_API_KEY`), calls the Gemini `generateContent` REST API
//! with `x-goog-api-key` passed strictly via `curl -K -` stdin (never in argv), decodes the
//! returned image, optionally resizes/converts via macOS `sips`, and writes it to a validated
//! workspace or `/tmp/clipflow-uploads` path.

use super::Server;
use base64::Engine as _;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const DEFAULT_IMAGE_MODELS: &[&str] = &[
    "gemini-2.5-flash-image",
    "gemini-3.1-flash-image",
    "gemini-nano-banana-2.1",
];

const ALLOWED_ASPECT_RATIOS: &[&str] = &["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3", "4:5", "5:4"];

const REQUEST_TIMEOUT_SECS: &str = "90";
const MAX_DOWNLOAD_BYTES: &str = "33554432"; // 32 MiB

impl Server {
    pub(super) async fn call_generate_image(&self, args: &Value) -> Result<String, String> {
        let prompt = args
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: prompt")?;

        let raw_output_path = args
            .get("output_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("missing argument: output_path")?;

        let output_path = resolve_safe_output_path(&self.cfg.workspace, &self.cfg.data_dir, raw_output_path)?;

        let width = parse_dimension(args.get("width"), "width")?;
        let height = parse_dimension(args.get("height"), "height")?;
        if width.is_some() != height.is_some() {
            return Err("width and height must both be provided together when resizing".into());
        }

        let aspect_ratio = match args.get("aspect_ratio").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        {
            Some(ratio) => {
                if !ALLOWED_ASPECT_RATIOS.contains(&ratio) {
                    return Err(format!(
                        "unsupported aspect_ratio `{ratio}` (allowed: {})",
                        ALLOWED_ASPECT_RATIOS.join(", ")
                    ));
                }
                ratio.to_string()
            }
            None => infer_aspect_ratio(width, height).to_string(),
        };

        let custom_model = args.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if let Some(m) = custom_model {
            validate_model_name(m)?;
        }

        let api_key = resolve_gemini_api_key(&self.cfg.data_dir).ok_or_else(|| {
            "Gemini API key is not configured. Open PAO Settings -> API Keys -> Google Gemini (google-direct) and save your AIza... key (or set GEMINI_API_KEY on the host)."
                .to_string()
        })?;

        let candidate_models: Vec<&str> = match custom_model {
            Some(m) => vec![m],
            None => DEFAULT_IMAGE_MODELS.to_vec(),
        };

        let mut last_not_found = String::new();
        let mut chosen_model = "";
        let mut raw_body = String::new();

        for model in candidate_models {
            let (status, body) = call_gemini_generate_image(&api_key, model, prompt, &aspect_ratio).await?;
            if status == 404 && custom_model.is_none() {
                last_not_found = format!("model `{model}` returned HTTP 404");
                continue;
            }
            if !(200..300).contains(&status) {
                let preview = truncate_error(&body, 600);
                return Err(format!("Gemini image API failed (model={model}, HTTP {status}): {preview}"));
            }
            chosen_model = model;
            raw_body = body;
            break;
        }

        if chosen_model.is_empty() {
            return Err(format!(
                "No available Gemini image model succeeded ({last_not_found}). Pass an explicit `model` argument if your account uses a different model."
            ));
        }

        let (mime_type, image_bytes) = extract_generated_image(&raw_body)?;

        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("failed to create output directory: {e}"))?;
        }

        write_and_postprocess_image(&output_path, &image_bytes, &mime_type, width, height).await?;

        let saved_bytes = std::fs::metadata(&output_path).map(|m| m.len()).unwrap_or(image_bytes.len() as u64);
        let result = json!({
            "ok": true,
            "path": output_path.to_string_lossy(),
            "model": chosen_model,
            "aspect_ratio": aspect_ratio,
            "mime_type": mime_type,
            "bytes": saved_bytes,
            "resized_to": width.zip(height).map(|(w, h)| format!("{w}x{h}")),
        });
        Ok(serde_json::to_string_pretty(&result).expect("serializable"))
    }
}

pub(super) fn resolve_gemini_api_key(data_dir: &Path) -> Option<String> {
    if let Ok(secret) = pao_vault::get_secret(data_dir, "google-api-key") {
        let trimmed = secret.trim();
        if !trimmed.is_empty() && !trimmed.contains('\r') && !trimmed.contains('\n') {
            return Some(trimmed.to_string());
        }
    }
    for env_name in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
        if let Ok(val) = std::env::var(env_name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.contains('\r') && !trimmed.contains('\n') {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub(super) fn validate_model_name(model: &str) -> Result<(), String> {
    if model.len() > 128
        || !model.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(format!("invalid Gemini model name `{model}`"));
    }
    Ok(())
}

fn parse_dimension(val: Option<&Value>, name: &str) -> Result<Option<u32>, String> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let n = v.as_u64().ok_or_else(|| format!("{name} must be a positive integer"))?;
    if !(64..=4096).contains(&n) {
        return Err(format!("{name} must be between 64 and 4096 pixels"));
    }
    Ok(Some(n as u32))
}

fn infer_aspect_ratio(width: Option<u32>, height: Option<u32>) -> &'static str {
    let (Some(w), Some(h)) = (width, height) else {
        return "1:1";
    };
    let ratio = w as f64 / h as f64;
    let candidates: &[(&str, f64)] = &[
        ("1:1", 1.0),
        ("4:3", 4.0 / 3.0),
        ("3:4", 3.0 / 4.0),
        ("16:9", 16.0 / 9.0),
        ("9:16", 9.0 / 16.0),
        ("3:2", 1.5),
        ("2:3", 2.0 / 3.0),
        ("4:5", 0.8),
        ("5:4", 1.25),
    ];
    candidates
        .iter()
        .min_by(|a, b| (a.1 - ratio).abs().total_cmp(&(b.1 - ratio).abs()))
        .map(|(label, _)| *label)
        .unwrap_or("1:1")
}

fn resolve_safe_output_path(workspace: &Path, data_dir: &Path, raw: &str) -> Result<PathBuf, String> {
    resolve_safe_path_with_exts(workspace, data_dir, raw, &["png", "jpg", "jpeg", "webp"])
}

pub(super) fn resolve_safe_path_with_exts(
    workspace: &Path,
    data_dir: &Path,
    raw: &str,
    allowed_exts: &[&str],
) -> Result<PathBuf, String> {
    let candidate = PathBuf::from(raw);
    if candidate.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("output_path must not contain `..` path traversal".into());
    }

    let ext = candidate
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !allowed_exts.iter().any(|allowed| ext == *allowed) {
        return Err(format!(
            "output_path must end with one of: {}",
            allowed_exts.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ")
        ));
    }

    let abs = if candidate.is_absolute() { candidate } else { workspace.join(&candidate) };

    // Resolve the nearest existing ancestor to catch symlink escapes cleanly.
    let mut check_dir = abs.parent().unwrap_or(workspace).to_path_buf();
    while !check_dir.exists() {
        let Some(p) = check_dir.parent() else {
            break;
        };
        check_dir = p.to_path_buf();
    }
    let resolved_dir = check_dir.canonicalize().unwrap_or(check_dir);

    let canonical_data = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    if resolved_dir.starts_with(&canonical_data) {
        return Err("output_path cannot point inside the PAO host data directory".into());
    }

    let canonical_ws = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
    let allowed_tmp = PathBuf::from("/tmp/clipflow-uploads");
    let canonical_tmp = allowed_tmp.canonicalize().unwrap_or(allowed_tmp);

    let in_workspace = resolved_dir.starts_with(&canonical_ws);
    let in_clipflow_tmp = resolved_dir.starts_with(&canonical_tmp)
        || abs.starts_with("/tmp/clipflow-uploads")
        || abs.starts_with("/private/tmp/clipflow-uploads");

    if !in_workspace && !in_clipflow_tmp {
        return Err(format!(
            "output_path `{}` must be inside the workspace or /tmp/clipflow-uploads",
            abs.display()
        ));
    }

    Ok(abs)
}

async fn call_gemini_generate_image(
    api_key: &str,
    model: &str,
    prompt: &str,
    aspect_ratio: &str,
) -> Result<(u16, String), String> {
    let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
    let payload = json!({
        "contents": [{
            "parts": [{ "text": prompt }]
        }],
        "generationConfig": {
            "responseModalities": ["TEXT", "IMAGE"],
            "imageConfig": {
                "aspectRatio": aspect_ratio
            }
        }
    });
    post_gemini_json(api_key, &url, &payload, REQUEST_TIMEOUT_SECS, MAX_DOWNLOAD_BYTES).await
}

pub(super) async fn post_gemini_json(
    api_key: &str,
    url: &str,
    payload: &Value,
    timeout_secs: &str,
    max_bytes: &str,
) -> Result<(u16, String), String> {
    let req_path = std::env::temp_dir().join(format!("pao-gemini-req-{}.json", uuid::Uuid::new_v4()));
    let payload_bytes = serde_json::to_vec(payload).map_err(|e| format!("failed to serialize request: {e}"))?;
    std::fs::write(&req_path, &payload_bytes).map_err(|e| format!("failed to stage request payload: {e}"))?;

    let mut cfg = format!("url = \"{}\"\n", escape_curl_config_value(url));
    cfg.push_str("request = \"POST\"\n");
    cfg.push_str(&format!("header = \"x-goog-api-key: {}\"\n", escape_curl_config_value(api_key)));
    cfg.push_str("header = \"Content-Type: application/json\"\n");
    cfg.push_str(&format!("data-binary = \"@{}\"\n", escape_curl_config_value(&req_path.to_string_lossy())));

    let spawn_result = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--max-time",
            timeout_secs,
            "--max-filesize",
            max_bytes,
            "--write-out",
            "\n%{http_code}",
            "-K",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawn_result {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&req_path);
            return Err(format!("failed to spawn curl: {e}"));
        }
    };

    if let Some(mut stdin) = child.stdin.take()
        && let Err(e) = stdin.write_all(cfg.as_bytes()).await
    {
        let _ = std::fs::remove_file(&req_path);
        return Err(format!("failed to write curl config: {e}"));
    }

    let out = child.wait_with_output().await;
    let _ = std::fs::remove_file(&req_path);

    let out = out.map_err(|e| format!("curl execution failed: {e}"))?;
    if !out.status.success() {
        let stderr = redact_secret(&String::from_utf8_lossy(&out.stderr), api_key);
        return Err(format!("Gemini API request failed: {}", stderr.trim()));
    }

    let full = String::from_utf8_lossy(&out.stdout);
    let (body, code_str) = full.rsplit_once('\n').unwrap_or(("", full.as_ref()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    Ok((status, redact_secret(body, api_key)))
}

pub(super) async fn download_gemini_file(
    api_key: &str,
    url: &str,
    output_path: &Path,
    timeout_secs: &str,
    max_bytes: &str,
) -> Result<u16, String> {
    if !url.starts_with("https://generativelanguage.googleapis.com/") {
        return Err("refusing to download media from non-Gemini origin".into());
    }
    let mut cfg = format!("url = \"{}\"\n", escape_curl_config_value(url));
    cfg.push_str(&format!("header = \"x-goog-api-key: {}\"\n", escape_curl_config_value(api_key)));
    cfg.push_str(&format!("output = \"{}\"\n", escape_curl_config_value(&output_path.to_string_lossy())));

    let mut child = Command::new("/usr/bin/curl")
        .args([
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            timeout_secs,
            "--max-filesize",
            max_bytes,
            "--write-out",
            "%{http_code}",
            "-K",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn curl: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(cfg.as_bytes()).await.map_err(|e| format!("failed to write curl config: {e}"))?;
    }
    let out = child.wait_with_output().await.map_err(|e| format!("curl download failed: {e}"))?;
    if !out.status.success() {
        let stderr = redact_secret(&String::from_utf8_lossy(&out.stderr), api_key);
        return Err(format!("Gemini media download failed: {}", stderr.trim()));
    }
    let code = String::from_utf8_lossy(&out.stdout).trim().parse::<u16>().unwrap_or(0);
    Ok(code)
}

fn extract_generated_image(body: &str) -> Result<(String, Vec<u8>), String> {
    let parsed: Value = serde_json::from_str(body).map_err(|e| format!("invalid Gemini JSON response: {e}"))?;
    let candidates = parsed
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or("Gemini response contained no candidates")?;

    for cand in candidates {
        let Some(parts) = cand.pointer("/content/parts").and_then(Value::as_array) else {
            continue;
        };
        for part in parts {
            let inline = part.get("inlineData").or_else(|| part.get("inline_data"));
            let Some(inline) = inline else {
                continue;
            };
            let Some(b64) = inline.get("data").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let mime = inline
                .get("mimeType")
                .or_else(|| inline.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or("image/png")
                .to_string();
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .map_err(|e| format!("failed to decode generated image base64: {e}"))?;
            if decoded.is_empty() {
                continue;
            }
            return Ok((mime, decoded));
        }
    }

    let block_reason = parsed
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
        .or_else(|| parsed.pointer("/candidates/0/finishReason").and_then(Value::as_str))
        .unwrap_or("unknown");
    Err(format!("Gemini response did not include an image (reason: {block_reason})"))
}

async fn write_and_postprocess_image(
    output_path: &Path,
    bytes: &[u8],
    mime_type: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<(), String> {
    let target_ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let target_sips_format = match target_ext.as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpeg"),
        _ => None,
    };
    let mime_matches_target = match target_ext.as_str() {
        "png" => mime_type.eq_ignore_ascii_case("image/png"),
        "jpg" | "jpeg" => mime_type.eq_ignore_ascii_case("image/jpeg"),
        "webp" => mime_type.eq_ignore_ascii_case("image/webp"),
        _ => true,
    };

    let needs_sips = cfg!(target_os = "macos")
        && (width.is_some() || (!mime_matches_target && target_sips_format.is_some()));

    if !needs_sips {
        std::fs::write(output_path, bytes).map_err(|e| format!("failed to write image file: {e}"))?;
        return Ok(());
    }

    let raw_ext = if mime_type.eq_ignore_ascii_case("image/jpeg") { "jpg" } else { "png" };
    let tmp_in = std::env::temp_dir().join(format!("pao-img-raw-{}.{raw_ext}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp_in, bytes).map_err(|e| format!("failed to write temp image: {e}"))?;

    let mut cmd = Command::new("/usr/bin/sips");
    if let Some(fmt) = target_sips_format {
        cmd.args(["-s", "format", fmt]);
    }
    if let (Some(w), Some(h)) = (width, height) {
        // macOS sips `-z` takes <height> <width>.
        cmd.args(["-z", &h.to_string(), &w.to_string()]);
    }
    cmd.arg(&tmp_in).arg("--out").arg(output_path);

    let out = cmd.output().await;
    let _ = std::fs::remove_file(&tmp_in);

    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "image resize/convert failed (sips): {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(format!("failed to run sips: {e}")),
    }
}

fn escape_curl_config_value(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(super) fn redact_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_string();
    }
    text.replace(secret, "[REDACTED]")
}

pub(super) fn truncate_error(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() { format!("{collected}...") } else { collected }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_nearest_aspect_ratio_from_dimensions() {
        assert_eq!(infer_aspect_ratio(None, None), "1:1");
        assert_eq!(infer_aspect_ratio(Some(800), Some(800)), "1:1");
        assert_eq!(infer_aspect_ratio(Some(800), Some(600)), "4:3");
        assert_eq!(infer_aspect_ratio(Some(1280), Some(720)), "16:9");
    }

    #[test]
    fn rejects_traversal_and_non_image_extensions() {
        let ws = std::env::temp_dir().join("pao-img-ws-test");
        let data = std::env::temp_dir().join("pao-img-data-test");
        let _ = std::fs::create_dir_all(&ws);
        let _ = std::fs::create_dir_all(&data);

        assert!(resolve_safe_output_path(&ws, &data, "../escape.png").is_err());
        assert!(resolve_safe_output_path(&ws, &data, "images/bad.sh").is_err());
        assert!(resolve_safe_output_path(&ws, &data, "/etc/passwd.png").is_err());

        let ok = resolve_safe_output_path(&ws, &data, "images/00_thumbnail_800x800.png").unwrap();
        assert!(ok.ends_with("images/00_thumbnail_800x800.png"));

        let ok_tmp = resolve_safe_output_path(&ws, &data, "/tmp/clipflow-uploads/job/card.png").unwrap();
        assert!(ok_tmp.ends_with("card.png"));

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn extracts_inline_image_from_gemini_response() {
        let payload = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "Here is your image" },
                        { "inlineData": { "mimeType": "image/png", "data": "iVBORw0KGgo=" } }
                    ]
                }
            }]
        })
        .to_string();
        let (mime, bytes) = extract_generated_image(&payload).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(&bytes[..4], b"\x89PNG");
    }
}
