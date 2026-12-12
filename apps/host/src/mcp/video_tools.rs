//! Host-mediated Gemini Omni video generation MCP tool (`generate_video`)
//! and safe media output path validation for `browser_download`.
//!
//! Uses the Gemini Interactions REST API (`POST /v1beta/interactions`) with
//! `gemini-omni-1.2-flash` (fallback `gemini-omni-flash-preview`), supporting
//! up to 6 local reference images for character/scene consistency and
//! `previous_interaction_id` for seamless clip continuation.

use super::Server;
use super::image_tools::{
    download_gemini_file, post_gemini_json, resolve_gemini_api_key, resolve_safe_path_with_exts, truncate_error,
    validate_model_name,
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const OMNI_INTERACTIONS_URL: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";
const DEFAULT_VIDEO_MODELS: &[&str] = &["gemini-omni-1.2-flash", "gemini-omni-flash-preview"];
const ALLOWED_VIDEO_ASPECT_RATIOS: &[&str] = &["16:9", "9:16", "1:1", "4:3", "3:4"];
const MAX_REFERENCE_IMAGES: usize = 6;
const MAX_REF_IMAGE_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB per reference image
const VIDEO_TIMEOUT_SECS: &str = "300";
const MAX_VIDEO_DOWNLOAD_BYTES: &str = "268435456"; // 256 MiB

pub(super) fn resolve_safe_media_output_path(
    workspace: &Path,
    data_dir: &Path,
    raw: &str,
    allowed_exts: &[&str],
) -> Result<PathBuf, String> {
    resolve_safe_path_with_exts(workspace, data_dir, raw, allowed_exts)
}

#[derive(Debug)]
struct EncodedReferenceImage {
    mime_type: &'static str,
    base64_data: String,
}

#[derive(Debug, PartialEq, Eq)]
enum GeneratedVideo {
    InlineBytes { mime_type: String, bytes: Vec<u8> },
    DownloadUri { mime_type: String, uri: String },
}

impl Server {
    pub(super) async fn call_generate_video(&self, args: &Value) -> Result<String, String> {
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

        let output_path = resolve_safe_media_output_path(
            &self.cfg.workspace,
            &self.cfg.data_dir,
            raw_output_path,
            &["mp4", "mov", "webm"],
        )?;

        let duration_secs = match args.get("duration_secs") {
            None | Some(Value::Null) => 8_u64,
            Some(v) => {
                let n = v.as_u64().ok_or("duration_secs must be an integer between 3 and 15")?;
                if !(3..=15).contains(&n) {
                    return Err("duration_secs must be between 3 and 15 seconds".into());
                }
                n
            }
        };

        let aspect_ratio = match args.get("aspect_ratio").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        {
            Some(ratio) => {
                if !ALLOWED_VIDEO_ASPECT_RATIOS.contains(&ratio) {
                    return Err(format!(
                        "unsupported aspect_ratio `{ratio}` (allowed: {})",
                        ALLOWED_VIDEO_ASPECT_RATIOS.join(", ")
                    ));
                }
                ratio.to_string()
            }
            None => "16:9".to_string(),
        };

        let previous_interaction_id = args
            .get("previous_interaction_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(prev) = previous_interaction_id {
            validate_model_name(prev).map_err(|_| format!("invalid previous_interaction_id `{prev}`"))?;
        }

        let custom_model = args.get("model").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        if let Some(m) = custom_model {
            validate_model_name(m)?;
        }

        let ref_images = load_reference_images(&self.cfg.workspace, &self.cfg.data_dir, args.get("reference_images"))?;

        let api_key = resolve_gemini_api_key(&self.cfg.data_dir).ok_or_else(|| {
            "Gemini API key is not configured. Open PAO Settings -> API Keys -> Google Gemini (google-direct) and save your API key, or set GEMINI_API_KEY on the host."
                .to_string()
        })?;

        let candidate_models: Vec<&str> = match custom_model {
            Some(m) => vec![m],
            None => DEFAULT_VIDEO_MODELS.to_vec(),
        };

        let mut last_not_found = String::new();
        let mut chosen_model = "";
        let mut raw_body = String::new();

        for model in candidate_models {
            let payload = build_omni_video_payload(
                model,
                prompt,
                &ref_images,
                &aspect_ratio,
                duration_secs,
                previous_interaction_id,
            );
            let (status, body) = post_gemini_json(
                &api_key,
                OMNI_INTERACTIONS_URL,
                &payload,
                VIDEO_TIMEOUT_SECS,
                MAX_VIDEO_DOWNLOAD_BYTES,
            )
            .await?;

            if status == 404 && custom_model.is_none() {
                last_not_found = format!("model `{model}` returned HTTP 404");
                continue;
            }
            if !(200..300).contains(&status) {
                let preview = truncate_error(&body, 600);
                return Err(format!("Gemini video API failed (model={model}, HTTP {status}): {preview}"));
            }
            chosen_model = model;
            raw_body = body;
            break;
        }

        if chosen_model.is_empty() {
            return Err(format!(
                "No available Gemini video model succeeded ({last_not_found}). Pass an explicit `model` argument or fall back to browser_download on gemini.google.com."
            ));
        }

        let (interaction_id, video) = extract_generated_video(&raw_body)?;

        if let Some(parent) = output_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("failed to create output directory: {e}"))?;
        }

        let mime_type = match video {
            GeneratedVideo::InlineBytes { mime_type, bytes } => {
                std::fs::write(&output_path, &bytes).map_err(|e| format!("failed to write video file: {e}"))?;
                mime_type
            }
            GeneratedVideo::DownloadUri { mime_type, uri } => {
                let status = download_gemini_file(
                    &api_key,
                    &uri,
                    &output_path,
                    VIDEO_TIMEOUT_SECS,
                    MAX_VIDEO_DOWNLOAD_BYTES,
                )
                .await?;
                if !(200..300).contains(&status) {
                    let _ = std::fs::remove_file(&output_path);
                    return Err(format!("Gemini video download failed with HTTP {status}"));
                }
                mime_type
            }
        };

        let saved_bytes = std::fs::metadata(&output_path).map(|m| m.len()).unwrap_or(0);
        if saved_bytes == 0 {
            let _ = std::fs::remove_file(&output_path);
            return Err("Gemini video output file was empty (0 bytes)".into());
        }

        let result = json!({
            "ok": true,
            "path": output_path.to_string_lossy(),
            "model": chosen_model,
            "aspect_ratio": aspect_ratio,
            "duration_secs": duration_secs,
            "reference_image_count": ref_images.len(),
            "interaction_id": interaction_id,
            "mime_type": mime_type,
            "bytes": saved_bytes,
        });
        Ok(serde_json::to_string_pretty(&result).expect("serializable"))
    }
}

fn load_reference_images(
    workspace: &Path,
    data_dir: &Path,
    raw: Option<&Value>,
) -> Result<Vec<EncodedReferenceImage>, String> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let arr = val.as_array().ok_or("reference_images must be an array of file paths")?;
    if arr.len() > MAX_REFERENCE_IMAGES {
        return Err(format!("reference_images supports at most {MAX_REFERENCE_IMAGES} images"));
    }

    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let raw_path = item
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("reference_images entries must be non-empty path strings")?;
        let path = resolve_safe_media_output_path(workspace, data_dir, raw_path, &["png", "jpg", "jpeg", "webp"])?;
        let meta = std::fs::metadata(&path)
            .map_err(|e| format!("reference image `{}` is not readable: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("reference image `{}` is not a regular file", path.display()));
        }
        if meta.len() == 0 || meta.len() > MAX_REF_IMAGE_BYTES {
            return Err(format!(
                "reference image `{}` size ({} bytes) must be between 1 byte and 10 MiB",
                path.display(),
                meta.len()
            ));
        }
        let bytes =
            std::fs::read(&path).map_err(|e| format!("failed to read reference image `{}`: {e}", path.display()))?;
        let mime_type = match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("webp") => "image/webp",
            _ => "image/png",
        };
        out.push(EncodedReferenceImage {
            mime_type,
            base64_data: base64::engine::general_purpose::STANDARD.encode(&bytes),
        });
    }
    Ok(out)
}

fn build_omni_video_payload(
    model: &str,
    prompt: &str,
    ref_images: &[EncodedReferenceImage],
    aspect_ratio: &str,
    duration_secs: u64,
    previous_interaction_id: Option<&str>,
) -> Value {
    let mut input = Vec::with_capacity(ref_images.len() + 1);
    for img in ref_images {
        input.push(json!({
            "type": "image",
            "data": img.base64_data,
            "mime_type": img.mime_type,
        }));
    }
    input.push(json!({
        "type": "text",
        "text": prompt,
    }));

    let mut payload = json!({
        "model": model,
        "input": input,
        "response_format": {
            "aspect_ratio": aspect_ratio,
            "duration": duration_secs,
        }
    });

    if let Some(prev_id) = previous_interaction_id {
        payload["previous_interaction_id"] = json!(prev_id);
    }

    payload
}

fn extract_generated_video(body: &str) -> Result<(Option<String>, GeneratedVideo), String> {
    let parsed: Value = serde_json::from_str(body).map_err(|e| format!("invalid Gemini video JSON response: {e}"))?;
    let interaction_id = parsed.get("id").and_then(Value::as_str).map(str::to_string);

    // Search `steps[*].content[*]` (model_output) and top-level `outputs[*]` for a video item.
    let mut candidate_items: Vec<&Value> = Vec::new();
    if let Some(steps) = parsed.get("steps").and_then(Value::as_array) {
        for step in steps {
            if let Some(content) = step.get("content").and_then(Value::as_array) {
                candidate_items.extend(content.iter());
            }
        }
    }
    if let Some(outputs) = parsed.get("outputs").and_then(Value::as_array) {
        candidate_items.extend(outputs.iter());
    }

    for item in candidate_items {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        let mime = item
            .get("mime_type")
            .or_else(|| item.get("mimeType"))
            .and_then(Value::as_str)
            .unwrap_or("video/mp4");
        let is_video = item_type.eq_ignore_ascii_case("video") || mime.starts_with("video/");
        if !is_video {
            continue;
        }

        if let Some(b64) = item.get("data").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .map_err(|e| format!("failed to decode generated video base64: {e}"))?;
            if !decoded.is_empty() {
                return Ok((
                    interaction_id,
                    GeneratedVideo::InlineBytes { mime_type: mime.to_string(), bytes: decoded },
                ));
            }
        }

        if let Some(uri) = item
            .get("uri")
            .or_else(|| item.get("file_uri"))
            .or_else(|| item.get("download_uri"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok((
                interaction_id,
                GeneratedVideo::DownloadUri { mime_type: mime.to_string(), uri: uri.to_string() },
            ));
        }
    }

    let status = parsed.get("status").and_then(Value::as_str).unwrap_or("unknown");
    Err(format!("Gemini response did not include a video output (status: {status})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_media_output_paths() {
        let ws = std::env::temp_dir().join("pao-vid-ws-test");
        let data = std::env::temp_dir().join("pao-vid-data-test");
        let _ = std::fs::create_dir_all(&ws);
        let _ = std::fs::create_dir_all(&data);

        assert!(resolve_safe_media_output_path(&ws, &data, "../escape.mp4", &["mp4"]).is_err());
        assert!(resolve_safe_media_output_path(&ws, &data, "clips/scene.sh", &["mp4"]).is_err());
        assert!(resolve_safe_media_output_path(&ws, &data, "/etc/video.mp4", &["mp4"]).is_err());

        let ok = resolve_safe_media_output_path(&ws, &data, "clips/scene_01.mp4", &["mp4", "mov"]).unwrap();
        assert!(ok.ends_with("clips/scene_01.mp4"));

        let ok_tmp =
            resolve_safe_media_output_path(&ws, &data, "/tmp/clipflow-uploads/job/scene_01.mp4", &["mp4"]).unwrap();
        assert!(ok_tmp.ends_with("scene_01.mp4"));

        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn builds_omni_payload_with_references_and_continuation() {
        let refs = vec![EncodedReferenceImage { mime_type: "image/png", base64_data: "AAAA".into() }];
        let payload = build_omni_video_payload(
            "gemini-omni-1.2-flash",
            "Slow dolly shot of a neon cafe",
            &refs,
            "9:16",
            10,
            Some("inter_123"),
        );
        assert_eq!(payload["model"], "gemini-omni-1.2-flash");
        assert_eq!(payload["previous_interaction_id"], "inter_123");
        assert_eq!(payload["response_format"]["aspect_ratio"], "9:16");
        assert_eq!(payload["response_format"]["duration"], 10);
        let inputs = payload["input"].as_array().unwrap();
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0]["type"], "image");
        assert_eq!(inputs[0]["mime_type"], "image/png");
        assert_eq!(inputs[1]["type"], "text");
    }

    #[test]
    fn extracts_inline_and_uri_video_outputs() {
        let inline_resp = json!({
            "id": "int_inline_1",
            "steps": [{
                "type": "model_output",
                "content": [
                    { "type": "text", "text": "Generated clip" },
                    { "type": "video", "mime_type": "video/mp4", "data": "AAAAIGZ0eXBtcDQy" }
                ]
            }]
        })
        .to_string();
        let (id, vid) = extract_generated_video(&inline_resp).unwrap();
        assert_eq!(id.as_deref(), Some("int_inline_1"));
        assert!(matches!(vid, GeneratedVideo::InlineBytes { mime_type, bytes } if mime_type == "video/mp4" && !bytes.is_empty()));

        let uri_resp = json!({
            "id": "int_uri_2",
            "outputs": [
                { "type": "video", "mime_type": "video/mp4", "uri": "https://generativelanguage.googleapis.com/v1beta/files/abc:download?alt=media" }
            ]
        })
        .to_string();
        let (id2, vid2) = extract_generated_video(&uri_resp).unwrap();
        assert_eq!(id2.as_deref(), Some("int_uri_2"));
        assert!(matches!(vid2, GeneratedVideo::DownloadUri { uri, .. } if uri.contains("files/abc")));
    }
}
