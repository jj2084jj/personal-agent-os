//! Host-mediated HTTP API adapter for `RuntimeKind::DirectApi` and `RuntimeKind::LocalApi` (`ADR-028`).
//!
//! Supports Anthropic Messages, OpenAI Chat Completions (and OpenAI-compatible Local APIs
//! such as Ollama), and Google Gemini `generateContent`.
//!
//! Security invariant (`POL-SEC-01`): API credentials are NEVER passed as CLI arguments;
//! `curl -K -` receives headers via stdin so secrets do not appear in process listings.

use crate::{AgentControl, AgentEvent, ChatMessage, DirectApiConfig, ProviderKind, StartSpec};
use serde_json::{Value, json};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub(crate) fn spawn(
    spec: StartSpec,
    mut control: UnboundedReceiver<AgentControl>,
    events: UnboundedSender<AgentEvent>,
) -> std::io::Result<()> {
    let api =
        spec.api.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing DirectApiConfig"))?;
    let model = spec.model.unwrap_or_else(|| default_model_for(api.provider).to_string());
    let system_prompt = spec.append_system_prompt;
    let mut history: Vec<ChatMessage> = spec.handoff_messages;

    tokio::spawn(async move {
        let _ = events.send(AgentEvent::Attached { resume_token: None });

        while let Some(ctrl) = control.recv().await {
            let prompt = match ctrl {
                AgentControl::Send(text) => text,
                AgentControl::Respond { .. } => continue,
            };

            history.push(ChatMessage { role: "user".into(), content: prompt });

            match invoke_http(&api, &model, system_prompt.as_deref(), &history).await {
                Ok(parsed) => {
                    if !parsed.text.is_empty() {
                        let _ = events.send(AgentEvent::TextDelta(parsed.text.clone()));
                        let _ = events.send(AgentEvent::Message(parsed.text.clone()));
                        history.push(ChatMessage { role: "assistant".into(), content: parsed.text });
                    }
                    if parsed.input_tokens > 0 || parsed.output_tokens > 0 {
                        let _ = events.send(AgentEvent::Usage {
                            input_tokens: parsed.input_tokens,
                            output_tokens: parsed.output_tokens,
                            cost_usd: estimate_usd(api.provider, parsed.input_tokens, parsed.output_tokens),
                        });
                    }
                    let _ = events.send(AgentEvent::TurnEnded { ok: true, error: None });
                }
                Err(err) => {
                    // Roll back the failed user turn so retries do not duplicate it.
                    history.pop();
                    let _ = events.send(AgentEvent::TurnEnded { ok: false, error: Some(err) });
                }
            }
        }

        let _ = events.send(AgentEvent::Exited { code: Some(0) });
    });

    Ok(())
}

pub(crate) struct ParsedApiResponse {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

fn default_model_for(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::Anthropic => "claude-sonnet-4-5",
        ProviderKind::OpenAI => "gpt-4.1",
        ProviderKind::Google => "gemini-2.5-pro",
        ProviderKind::Local => "qwen2.5-coder:14b",
    }
}

pub(crate) fn build_request_spec(
    api: &DirectApiConfig,
    model: &str,
    system_prompt: Option<&str>,
    history: &[ChatMessage],
) -> (String, Vec<(String, String)>, Value) {
    let base = api.endpoint.trim_end_matches('/');
    match api.provider {
        ProviderKind::Anthropic => {
            let url = format!("{base}/v1/messages");
            let mut headers = vec![
                ("content-type".into(), "application/json".into()),
                ("anthropic-version".into(), "2023-06-01".into()),
            ];
            if let Some(key) = api.api_key.as_deref().filter(|k| !k.is_empty()) {
                headers.push(("x-api-key".into(), key.to_string()));
            }
            let messages: Vec<Value> =
                history.iter().map(|m| json!({ "role": m.role, "content": m.content })).collect();
            let mut body = json!({
                "model": model,
                "max_tokens": 4096,
                "messages": messages,
            });
            if let Some(sys) = system_prompt.filter(|s| !s.trim().is_empty()) {
                body["system"] = json!(sys);
            }
            (url, headers, body)
        }
        ProviderKind::OpenAI | ProviderKind::Local => {
            let url = format!("{base}/v1/chat/completions");
            let mut headers = vec![("content-type".into(), "application/json".into())];
            if let Some(key) = api.api_key.as_deref().filter(|k| !k.is_empty()) {
                headers.push(("authorization".into(), format!("Bearer {key}")));
            }
            let mut messages: Vec<Value> = Vec::with_capacity(history.len() + 1);
            if let Some(sys) = system_prompt.filter(|s| !s.trim().is_empty()) {
                messages.push(json!({ "role": "system", "content": sys }));
            }
            for m in history {
                messages.push(json!({ "role": m.role, "content": m.content }));
            }
            let body = json!({
                "model": model,
                "messages": messages,
            });
            (url, headers, body)
        }
        ProviderKind::Google => {
            let url = format!("{base}/v1beta/models/{model}:generateContent");
            let mut headers = vec![("content-type".into(), "application/json".into())];
            if let Some(key) = api.api_key.as_deref().filter(|k| !k.is_empty()) {
                headers.push(("x-goog-api-key".into(), key.to_string()));
            }
            let contents: Vec<Value> = history
                .iter()
                .map(|m| {
                    let role = if m.role == "assistant" { "model" } else { "user" };
                    json!({ "role": role, "parts": [{ "text": m.content }] })
                })
                .collect();
            let mut body = json!({ "contents": contents });
            if let Some(sys) = system_prompt.filter(|s| !s.trim().is_empty()) {
                body["systemInstruction"] = json!({ "parts": [{ "text": sys }] });
            }
            (url, headers, body)
        }
    }
}

pub(crate) fn parse_response(provider: ProviderKind, body: &Value) -> Result<ParsedApiResponse, String> {
    if let Some(err_msg) = body.pointer("/error/message").or_else(|| body.pointer("/error")).and_then(Value::as_str) {
        return Err(err_msg.to_string());
    }
    match provider {
        ProviderKind::Anthropic => {
            let text = body
                .pointer("/content")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|b| (b["type"] == "text").then(|| b["text"].as_str()).flatten())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            let input_tokens = body.pointer("/usage/input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens = body.pointer("/usage/output_tokens").and_then(Value::as_u64).unwrap_or(0);
            Ok(ParsedApiResponse { text, input_tokens, output_tokens })
        }
        ProviderKind::OpenAI | ProviderKind::Local => {
            let text =
                body.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or_default().to_string();
            let input_tokens = body.pointer("/usage/prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens = body.pointer("/usage/completion_tokens").and_then(Value::as_u64).unwrap_or(0);
            Ok(ParsedApiResponse { text, input_tokens, output_tokens })
        }
        ProviderKind::Google => {
            let text = body
                .pointer("/candidates/0/content/parts")
                .and_then(Value::as_array)
                .map(|parts| parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default();
            let input_tokens = body.pointer("/usageMetadata/promptTokenCount").and_then(Value::as_u64).unwrap_or(0);
            let output_tokens =
                body.pointer("/usageMetadata/candidatesTokenCount").and_then(Value::as_u64).unwrap_or(0);
            Ok(ParsedApiResponse { text, input_tokens, output_tokens })
        }
    }
}

fn estimate_usd(provider: ProviderKind, input_tokens: u64, output_tokens: u64) -> Option<f64> {
    if provider == ProviderKind::Local {
        return Some(0.0);
    }
    let (in_per_m, out_per_m) = match provider {
        ProviderKind::Anthropic => (3.0, 15.0),
        ProviderKind::OpenAI => (2.5, 10.0),
        ProviderKind::Google => (1.25, 5.0),
        ProviderKind::Local => (0.0, 0.0),
    };
    Some((input_tokens as f64 / 1_000_000.0) * in_per_m + (output_tokens as f64 / 1_000_000.0) * out_per_m)
}

fn escape_curl_config_value(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " ")
}

async fn invoke_http(
    api: &DirectApiConfig,
    model: &str,
    system_prompt: Option<&str>,
    history: &[ChatMessage],
) -> Result<ParsedApiResponse, String> {
    let (url, headers, body) = build_request_spec(api, model, system_prompt, history);
    let body_str = serde_json::to_string(&body).map_err(|e| format!("serialize api body: {e}"))?;

    // Feed headers & payload via stdin (`curl -K -`) so credentials never appear in argv.
    let mut cfg = String::new();
    cfg.push_str(&format!("url = \"{}\"\n", escape_curl_config_value(&url)));
    cfg.push_str("request = \"POST\"\n");
    for (k, v) in &headers {
        cfg.push_str(&format!("header = \"{}: {}\"\n", escape_curl_config_value(k), escape_curl_config_value(v)));
    }
    cfg.push_str(&format!("data-raw = \"{}\"\n", escape_curl_config_value(&body_str)));

    let mut child = Command::new("curl")
        .args(["-sS", "--max-time", "120", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("failed to spawn curl for direct api: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(cfg.as_bytes()).await.map_err(|e| format!("write curl config: {e}"))?;
        let _ = stdin.shutdown().await;
    }

    let out = child.wait_with_output().await.map_err(|e| format!("curl wait failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("api request failed ({}): {stderr}", out.status));
    }
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid api json response: {e}"))?;
    parse_response(api.provider, &val)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_history() -> Vec<ChatMessage> {
        vec![
            ChatMessage { role: "user".into(), content: "안녕".into() },
            ChatMessage { role: "assistant".into(), content: "안녕하세요!".into() },
            ChatMessage { role: "user".into(), content: "요약해줘".into() },
        ]
    }

    #[test]
    fn builds_provider_specific_requests_for_anthropic_openai_google_and_local() {
        let hist = sample_history();

        let (url, headers, body) = build_request_spec(
            &DirectApiConfig {
                provider: ProviderKind::Anthropic,
                endpoint: "https://api.anthropic.com".into(),
                api_key: Some("test-anth-key".into()),
            },
            "claude-sonnet-4-5",
            Some("be concise"),
            &hist,
        );
        assert_eq!(url, "https://api.anthropic.com/v1/messages");
        assert!(headers.iter().any(|(k, v)| k == "x-api-key" && v == "test-anth-key"));
        assert_eq!(body["model"], "claude-sonnet-4-5");
        assert_eq!(body["system"], "be concise");
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);

        let (url, headers, body) = build_request_spec(
            &DirectApiConfig {
                provider: ProviderKind::OpenAI,
                endpoint: "https://api.openai.com".into(),
                api_key: Some("test-oai-key".into()),
            },
            "gpt-4.1",
            Some("sys"),
            &hist,
        );
        assert_eq!(url, "https://api.openai.com/v1/chat/completions");
        assert!(headers.iter().any(|(k, v)| k == "authorization" && v == "Bearer test-oai-key"));
        assert_eq!(body["messages"].as_array().unwrap().len(), 4);
        assert_eq!(body["messages"][0]["role"], "system");

        let (url, headers, body) = build_request_spec(
            &DirectApiConfig {
                provider: ProviderKind::Google,
                endpoint: "https://generativelanguage.googleapis.com".into(),
                api_key: Some("test-google-key".into()),
            },
            "gemini-2.5-pro",
            Some("sys"),
            &hist,
        );
        assert_eq!(url, "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent");
        assert!(headers.iter().any(|(k, v)| k == "x-goog-api-key" && v == "test-google-key"));
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "sys");
    }

    #[test]
    fn parses_responses_and_usage_across_all_providers() {
        let anth = json!({
            "content": [{"type": "text", "text": "hello from claude"}],
            "usage": {"input_tokens": 100, "output_tokens": 50}
        });
        let p = parse_response(ProviderKind::Anthropic, &anth).unwrap();
        assert_eq!(p.text, "hello from claude");
        assert_eq!((p.input_tokens, p.output_tokens), (100, 50));

        let oai = json!({
            "choices": [{"message": {"content": "hello from gpt"}}],
            "usage": {"prompt_tokens": 80, "completion_tokens": 20}
        });
        let p = parse_response(ProviderKind::OpenAI, &oai).unwrap();
        assert_eq!(p.text, "hello from gpt");
        assert_eq!((p.input_tokens, p.output_tokens), (80, 20));

        let gem = json!({
            "candidates": [{"content": {"parts": [{"text": "hello from gemini"}]}}],
            "usageMetadata": {"promptTokenCount": 60, "candidatesTokenCount": 30}
        });
        let p = parse_response(ProviderKind::Google, &gem).unwrap();
        assert_eq!(p.text, "hello from gemini");
        assert_eq!((p.input_tokens, p.output_tokens), (60, 30));

        let err_json = json!({"error": {"message": "model_not_in_accessible_catalog"}});
        assert_eq!(
            parse_response(ProviderKind::OpenAI, &err_json).err().as_deref(),
            Some("model_not_in_accessible_catalog")
        );
    }
}
