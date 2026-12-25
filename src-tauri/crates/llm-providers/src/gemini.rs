use crate::openai_compat::{classify_http_status, parse_retry_after};
use crate::provider_trait::{sanitize_error_text, ProviderContext, ProviderTrait, StreamSender};
use crate::storage::normalize_gemini_base_url;
use crate::types::{
    now_unix_ms, ChatFunctionCall, ChatMessage, ChatRequest, ChatToolCall, HealthStatus,
    ProviderCallError, ProviderHealth, ProviderKind, ProviderModel, ProviderStreamChunk,
};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_GEMINI_CALL_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Default)]
pub struct GeminiProvider;

impl GeminiProvider {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Deserialize)]
struct GeminiModelsResponse {
    #[serde(default)]
    models: Vec<GeminiModelEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelEntry {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    input_token_limit: Option<u64>,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
}

#[derive(Deserialize)]
struct GeminiGenerateResponse {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
    #[serde(default)]
    model_version: Option<String>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    #[serde(default)]
    content: Option<GeminiContent>,
    #[serde(default, rename = "finishReason")]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiPart {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    function_call: Option<GeminiFunctionCall>,
}

#[derive(Deserialize)]
struct GeminiFunctionCall {
    name: String,
    #[serde(default)]
    args: Value,
}

#[async_trait]
impl ProviderTrait for GeminiProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn supports_vision(&self) -> bool {
        true
    }

    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth {
        let checked_at_ms = now_unix_ms();
        let Some(ref key) = ctx.api_key else {
            return ProviderHealth {
                id: ProviderKind::Gemini,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some("Missing Gemini API key".to_string()),
                checked_at_ms,
            };
        };

        let base = normalize_gemini_base_url(&ctx.base_url);
        let url = format!("{base}/models");
        let probe_timeout = ctx.timeout.min(Duration::from_secs(6));
        let started = Instant::now();

        match ctx
            .client
            .get(&url)
            .header("x-goog-api-key", key.expose())
            .timeout(probe_timeout)
            .send()
            .await
        {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if status.is_success() {
                    ProviderHealth {
                        id: ProviderKind::Gemini,
                        status: HealthStatus::Green,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Gemini API connected ({latency_ms} ms)")),
                        checked_at_ms,
                    }
                } else {
                    let body = resp.text().await.unwrap_or_default();
                    let safe_body = sanitize_error_text(&body, Some(key));
                    let health_status = if matches!(status.as_u16(), 401 | 403) {
                        HealthStatus::Red
                    } else {
                        HealthStatus::Yellow
                    };
                    ProviderHealth {
                        id: ProviderKind::Gemini,
                        status: health_status,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Gemini HTTP {status}: {safe_body}")),
                        checked_at_ms,
                    }
                }
            }
            Err(e) => ProviderHealth {
                id: ProviderKind::Gemini,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some(sanitize_error_text(&e.to_string(), Some(key))),
                checked_at_ms,
            },
        }
    }

    async fn list_models(&self, ctx: &ProviderContext) -> Result<Vec<ProviderModel>, String> {
        let key = ctx
            .api_key
            .as_ref()
            .ok_or_else(|| "No API key configured for Google Gemini API.".to_string())?;
        let base = normalize_gemini_base_url(&ctx.base_url);
        let url = format!("{base}/models");

        let resp = ctx
            .client
            .get(&url)
            .header("x-goog-api-key", key.expose())
            .timeout(ctx.timeout)
            .send()
            .await
            .map_err(|e| {
                format!(
                    "Failed fetching Gemini models: {}",
                    sanitize_error_text(&e.to_string(), Some(key))
                )
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(format!(
                "Gemini /models failed (HTTP {status}): {}",
                sanitize_error_text(&body, Some(key))
            ));
        }

        let parsed = resp
            .json::<GeminiModelsResponse>()
            .await
            .map_err(|e| format!("Invalid Gemini /models JSON: {e}"))?;

        let mut models: Vec<ProviderModel> = parsed
            .models
            .into_iter()
            .filter(|m| {
                m.supported_generation_methods.is_empty()
                    || m.supported_generation_methods
                        .iter()
                        .any(|method| method == "generateContent")
            })
            .map(|m| {
                let id = m
                    .name
                    .strip_prefix("models/")
                    .unwrap_or(&m.name)
                    .to_string();
                let name = m
                    .display_name
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| id.clone());
                ProviderModel {
                    id,
                    name,
                    provider: ProviderKind::Gemini,
                    supports_vision: true,
                    is_free: false,
                    context_length: m.input_token_limit,
                }
            })
            .collect();

        models.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        Ok(models)
    }

    async fn chat_completion(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let key = ctx
            .api_key
            .as_ref()
            .ok_or_else(|| ProviderCallError::AuthError("Missing Gemini API key".to_string()))?;

        let base = normalize_gemini_base_url(&ctx.base_url);
        let clean_model = model.trim().strip_prefix("models/").unwrap_or(model.trim());
        let url = format!("{base}/models/{clean_model}:generateContent");
        let payload = build_gemini_payload(request);

        let resp = ctx
            .client
            .post(&url)
            .header("x-goog-api-key", key.expose())
            .timeout(ctx.timeout)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 25,
                reason: format!(
                    "Gemini {}: {}",
                    if e.is_timeout() {
                        "timeout"
                    } else {
                        "network error"
                    },
                    sanitize_error_text(&e.to_string(), Some(key))
                ),
            })?;

        let status = resp.status();
        let retry_after = parse_retry_after(&resp);
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(classify_http_status(
                ProviderKind::Gemini,
                clean_model,
                status.as_u16(),
                retry_after,
                &body,
                Some(key),
            ));
        }

        let parsed = resp.json::<GeminiGenerateResponse>().await.map_err(|e| {
            ProviderCallError::RetryNext {
                cooldown_secs: 15,
                reason: format!("Invalid Gemini response JSON: {e}"),
            }
        })?;

        let candidate =
            parsed
                .candidates
                .into_iter()
                .next()
                .ok_or_else(|| ProviderCallError::RetryNext {
                    cooldown_secs: 15,
                    reason: "Gemini returned zero candidates".to_string(),
                })?;

        let (text_parts, tool_calls) = extract_parts(candidate.content);
        if text_parts.is_empty() && tool_calls.is_empty() {
            let finish = candidate
                .finish_reason
                .unwrap_or_else(|| "UNKNOWN".to_string());
            return Err(ProviderCallError::RetryNext {
                cooldown_secs: 15,
                reason: format!("Gemini returned empty content (finishReason: {finish})"),
            });
        }

        let content = if text_parts.is_empty() {
            None
        } else {
            Some(text_parts.join("\n"))
        };

        Ok((
            ChatMessage {
                content,
                tool_calls,
            },
            parsed
                .model_version
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| clean_model.to_string()),
        ))
    }

    async fn chat_completion_stream(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
        on_chunk: StreamSender,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let key = ctx
            .api_key
            .as_ref()
            .ok_or_else(|| ProviderCallError::AuthError("Missing Gemini API key".to_string()))?;

        let base = normalize_gemini_base_url(&ctx.base_url);
        let clean_model = model.trim().strip_prefix("models/").unwrap_or(model.trim());
        let url = format!("{base}/models/{clean_model}:streamGenerateContent?alt=sse");
        let payload = build_gemini_payload(request);

        let resp = ctx
            .client
            .post(&url)
            .header("x-goog-api-key", key.expose())
            .timeout(ctx.timeout)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 25,
                reason: format!(
                    "Gemini {}: {}",
                    if e.is_timeout() {
                        "timeout"
                    } else {
                        "network error"
                    },
                    sanitize_error_text(&e.to_string(), Some(key))
                ),
            })?;

        let status = resp.status();
        let retry_after = parse_retry_after(&resp);
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(classify_http_status(
                ProviderKind::Gemini,
                clean_model,
                status.as_u16(),
                retry_after,
                &body,
                Some(key),
            ));
        }

        let mut stream = resp.bytes_stream();
        let mut line_buf = String::new();
        let mut content_buf = String::new();
        let mut tool_calls = Vec::new();
        let mut model_used = clean_model.to_string();

        let read_fut = async {
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res.map_err(|e| ProviderCallError::RetryNext {
                    cooldown_secs: 20,
                    reason: format!("Gemini stream error: {e}"),
                })?;
                line_buf.push_str(&String::from_utf8_lossy(&chunk));

                while let Some(pos) = line_buf.find('\n') {
                    let raw_line = line_buf[..pos].trim_end_matches('\r').trim().to_string();
                    line_buf.drain(..=pos);

                    if raw_line.is_empty() || raw_line.starts_with(':') {
                        continue;
                    }
                    let Some(data) = raw_line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if data == "[DONE]" {
                        break;
                    }

                    if let Ok(parsed) = serde_json::from_str::<GeminiGenerateResponse>(data) {
                        if let Some(mv) = parsed.model_version.filter(|s| !s.trim().is_empty()) {
                            model_used = mv;
                        }
                        if let Some(candidate) = parsed.candidates.into_iter().next() {
                            let (texts, mut calls) = extract_parts(candidate.content);
                            for t in texts {
                                if !t.is_empty() {
                                    content_buf.push_str(&t);
                                    on_chunk(ProviderStreamChunk {
                                        provider: ProviderKind::Gemini,
                                        model: model_used.clone(),
                                        delta_text: Some(t),
                                        done: false,
                                    });
                                }
                            }
                            tool_calls.append(&mut calls);
                        }
                    }
                }
            }
            on_chunk(ProviderStreamChunk {
                provider: ProviderKind::Gemini,
                model: model_used.clone(),
                delta_text: None,
                done: true,
            });
            Ok(())
        };

        tokio::time::timeout(ctx.timeout, read_fut)
            .await
            .map_err(|_| ProviderCallError::RetryNext {
                cooldown_secs: 25,
                reason: "Gemini stream timeout".to_string(),
            })??;

        let content = if content_buf.trim().is_empty() {
            None
        } else {
            Some(content_buf)
        };

        if content.is_none() && tool_calls.is_empty() {
            return Err(ProviderCallError::RetryNext {
                cooldown_secs: 15,
                reason: "Gemini stream returned empty output".to_string(),
            });
        }

        Ok((
            ChatMessage {
                content,
                tool_calls,
            },
            model_used,
        ))
    }
}

fn extract_parts(content: Option<GeminiContent>) -> (Vec<String>, Vec<ChatToolCall>) {
    let mut texts = Vec::new();
    let mut tool_calls = Vec::new();
    let Some(c) = content else {
        return (texts, tool_calls);
    };
    for part in c.parts {
        if let Some(t) = part.text {
            if !t.is_empty() {
                texts.push(t);
            }
        }
        if let Some(fc) = part.function_call {
            let id = format!(
                "gemini_call_{}",
                NEXT_GEMINI_CALL_ID.fetch_add(1, Ordering::SeqCst)
            );
            tool_calls.push(ChatToolCall {
                id,
                kind: "function".to_string(),
                function: ChatFunctionCall {
                    name: fc.name,
                    arguments: fc.args.to_string(),
                },
            });
        }
    }
    (texts, tool_calls)
}

pub fn build_gemini_payload(request: &ChatRequest) -> Value {
    let (system_prompt, contents) = convert_messages_to_gemini(&request.messages);
    let mut payload = json!({
        "contents": contents,
        "generationConfig": {
            "temperature": request.temperature,
        }
    });

    if !system_prompt.is_empty() {
        payload["systemInstruction"] = json!({
            "parts": [{ "text": system_prompt }]
        });
    }

    let declarations = convert_tools_to_gemini(&request.tools);
    if !declarations.is_empty() {
        payload["tools"] = json!([{
            "functionDeclarations": declarations
        }]);
    }

    payload
}

pub fn convert_tools_to_gemini(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|tool| {
            let func = tool.get("function")?;
            let name = func.get("name")?.as_str()?;
            let description = func
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let parameters = func
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            Some(json!({
                "name": name,
                "description": description,
                "parameters": parameters
            }))
        })
        .collect()
}

pub fn convert_messages_to_gemini(messages: &[Value]) -> (String, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut contents: Vec<Value> = Vec::new();
    let mut call_id_to_name: HashMap<String, String> = HashMap::new();

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        if role == "system" {
            if let Some(text) = msg.get("content").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    system_parts.push(text.to_string());
                }
            }
            continue;
        }

        if role == "tool" {
            let call_id = msg
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let func_name = msg
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| call_id_to_name.get(call_id).cloned())
                .unwrap_or_else(|| "tool_response".to_string());

            let raw_content = msg.get("content").and_then(Value::as_str).unwrap_or("");
            let response_obj = match serde_json::from_str::<Value>(raw_content) {
                Ok(v @ Value::Object(_)) => v,
                Ok(other) => json!({ "result": other }),
                Err(_) => json!({ "result": raw_content }),
            };

            push_or_merge_turn(
                &mut contents,
                "user",
                vec![json!({
                    "functionResponse": {
                        "name": func_name,
                        "response": response_obj
                    }
                })],
            );
            continue;
        }

        let mut parts = Vec::new();
        if let Some(text) = msg.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                parts.push(json!({ "text": text }));
            }
        } else if let Some(items) = msg.get("content").and_then(Value::as_array) {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            if !t.is_empty() {
                                parts.push(json!({ "text": t }));
                            }
                        }
                    }
                    Some("image_url") => {
                        if let Some(url) = item
                            .get("image_url")
                            .and_then(|u| u.get("url"))
                            .and_then(Value::as_str)
                        {
                            if let Some((mime_type, data)) = parse_inline_image(url) {
                                parts.push(json!({
                                    "inlineData": {
                                        "mimeType": mime_type,
                                        "data": data
                                    }
                                }));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
            for tc in tcs {
                let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
                if let Some(func) = tc.get("function") {
                    let name = func.get("name").and_then(Value::as_str).unwrap_or("");
                    if !id.is_empty() && !name.is_empty() {
                        call_id_to_name.insert(id.to_string(), name.to_string());
                    }
                    let args: Value = match func.get("arguments") {
                        Some(Value::String(s)) => {
                            serde_json::from_str(s).unwrap_or_else(|_| json!({}))
                        }
                        Some(obj @ Value::Object(_)) => obj.clone(),
                        _ => json!({}),
                    };
                    parts.push(json!({
                        "functionCall": {
                            "name": name,
                            "args": args
                        }
                    }));
                }
            }
        }

        if !parts.is_empty() {
            let gemini_role = if role == "assistant" { "model" } else { "user" };
            push_or_merge_turn(&mut contents, gemini_role, parts);
        }
    }

    (system_parts.join("\n\n"), contents)
}

fn push_or_merge_turn(contents: &mut Vec<Value>, role: &str, mut parts: Vec<Value>) {
    if let Some(last) = contents.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some(role) {
            if let Some(existing) = last.get_mut("parts").and_then(Value::as_array_mut) {
                existing.append(&mut parts);
                return;
            }
        }
    }
    contents.push(json!({ "role": role, "parts": parts }));
}

fn parse_inline_image(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        let (meta, body) = rest.split_once(',')?;
        let mime = meta.split(';').next()?.trim();
        let clean: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        if clean.is_empty() {
            return None;
        }
        return Some((
            if mime.is_empty() {
                "image/png".to_string()
            } else {
                mime.to_string()
            },
            clean,
        ));
    }
    None
}
