use crate::openai_compat::{classify_http_status, parse_retry_after};
use crate::provider_trait::{sanitize_error_text, ProviderContext, ProviderTrait, StreamSender};
use crate::types::{
    now_unix_ms, ChatFunctionCall, ChatMessage, ChatRequest, ChatToolCall, HealthStatus,
    ProviderCallError, ProviderHealth, ProviderKind, ProviderModel, ProviderStreamChunk,
    RedactedSecret,
};
use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const ANTHROPIC_VERSION: &str = "2023-06-01";

#[derive(Debug, Default)]
pub struct AnthropicProvider;

impl AnthropicProvider {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Deserialize)]
struct AnthropicResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    content: Vec<AnthropicBlock>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct AnthropicModelsList {
    #[serde(default)]
    data: Vec<AnthropicModelEntry>,
}

#[derive(Deserialize)]
struct AnthropicModelEntry {
    id: String,
    #[serde(default)]
    display_name: Option<String>,
}

#[async_trait]
impl ProviderTrait for AnthropicProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    fn supports_vision(&self) -> bool {
        true
    }

    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth {
        let checked_at_ms = now_unix_ms();
        let Some(ref key) = ctx.api_key else {
            return ProviderHealth {
                id: ProviderKind::Anthropic,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some("Missing Anthropic API key".to_string()),
                checked_at_ms,
            };
        };

        let url = format!("{}/v1/models", ctx.clean_base_url());
        let started = Instant::now();
        match ctx
            .client
            .get(&url)
            .header("x-api-key", key.expose())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .timeout(ctx.timeout.min(Duration::from_secs(6)))
            .send()
            .await
        {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if status.is_success() {
                    ProviderHealth {
                        id: ProviderKind::Anthropic,
                        status: HealthStatus::Green,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Anthropic connected ({latency_ms} ms)")),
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
                        id: ProviderKind::Anthropic,
                        status: health_status,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Anthropic HTTP {status}: {safe_body}")),
                        checked_at_ms,
                    }
                }
            }
            Err(e) => ProviderHealth {
                id: ProviderKind::Anthropic,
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
            .ok_or_else(|| "No API key configured for Anthropic Claude.".to_string())?;
        list_models_with_timeout(&ctx.client, ctx.clean_base_url(), key, ctx.timeout).await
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
            .ok_or_else(|| ProviderCallError::AuthError("Missing Anthropic API key".to_string()))?;
        chat_completions_with_timeout(
            &ctx.client,
            ctx.clean_base_url(),
            key,
            model,
            request,
            ctx.timeout,
        )
        .await
    }

    async fn chat_completion_stream(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
        on_chunk: StreamSender,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let (msg, used_model) = self.chat_completion(ctx, model, request).await?;
        if let Some(ref text) = msg.content {
            if !text.is_empty() {
                on_chunk(ProviderStreamChunk {
                    provider: ProviderKind::Anthropic,
                    model: used_model.clone(),
                    delta_text: Some(text.clone()),
                    done: false,
                });
            }
        }
        on_chunk(ProviderStreamChunk {
            provider: ProviderKind::Anthropic,
            model: used_model.clone(),
            delta_text: None,
            done: true,
        });
        Ok((msg, used_model))
    }
}

pub async fn list_models(
    client: &Client,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<ProviderModel>, String> {
    list_models_with_timeout(
        client,
        base_url,
        &RedactedSecret::new(api_key),
        Duration::from_secs(12),
    )
    .await
}

async fn list_models_with_timeout(
    client: &Client,
    base_url: &str,
    api_key: &RedactedSecret,
    timeout: Duration,
) -> Result<Vec<ProviderModel>, String> {
    let url = format!("{}/v1/models", base_url.trim_end_matches('/'));
    let resp = client
        .get(&url)
        .header("x-api-key", api_key.expose())
        .header("anthropic-version", ANTHROPIC_VERSION)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| {
            format!(
                "Failed listing Anthropic models: {}",
                sanitize_error_text(&e.to_string(), Some(api_key))
            )
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "Anthropic /v1/models failed (HTTP {status}): {}",
            sanitize_error_text(&body, Some(api_key))
        ));
    }

    let parsed = resp
        .json::<AnthropicModelsList>()
        .await
        .map_err(|e| format!("Invalid Anthropic models JSON: {e}"))?;

    Ok(parsed
        .data
        .into_iter()
        .map(|m| ProviderModel {
            name: m.display_name.unwrap_or_else(|| m.id.clone()),
            id: m.id,
            provider: ProviderKind::Anthropic,
            supports_vision: true,
            is_free: false,
            context_length: Some(200_000),
        })
        .collect())
}

pub async fn chat_completions(
    client: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    chat_req: &ChatRequest,
) -> Result<(ChatMessage, String), ProviderCallError> {
    chat_completions_with_timeout(
        client,
        base_url,
        &RedactedSecret::new(api_key),
        model,
        chat_req,
        Duration::from_secs(12),
    )
    .await
}

async fn chat_completions_with_timeout(
    client: &Client,
    base_url: &str,
    api_key: &RedactedSecret,
    model: &str,
    chat_req: &ChatRequest,
    timeout: Duration,
) -> Result<(ChatMessage, String), ProviderCallError> {
    let (system_prompt, anthropic_messages) = convert_messages_to_anthropic(&chat_req.messages);
    let anthropic_tools = convert_tools_to_anthropic(&chat_req.tools);

    let mut payload = json!({
        "model": model,
        "max_tokens": 2048,
        "temperature": chat_req.temperature,
        "messages": anthropic_messages,
    });
    if !system_prompt.is_empty() {
        payload["system"] = Value::String(system_prompt);
    }
    if !anthropic_tools.is_empty() {
        payload["tools"] = Value::Array(anthropic_tools);
    }

    let url = format!("{}/v1/messages", base_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .header("x-api-key", api_key.expose())
        .header("anthropic-version", ANTHROPIC_VERSION)
        .timeout(timeout)
        .json(&payload)
        .send()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 25,
            reason: format!(
                "Anthropic network error: {}",
                sanitize_error_text(&e.to_string(), Some(api_key))
            ),
        })?;

    let status = resp.status();
    let retry_after = parse_retry_after(&resp);
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(classify_http_status(
            ProviderKind::Anthropic,
            model,
            status.as_u16(),
            retry_after,
            &body,
            Some(api_key),
        ));
    }

    let parsed =
        resp.json::<AnthropicResponse>()
            .await
            .map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 15,
                reason: format!("Invalid Anthropic response JSON: {e}"),
            })?;

    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();
    for block in parsed.content {
        match block {
            AnthropicBlock::Text { text } => text_parts.push(text),
            AnthropicBlock::ToolUse { id, name, input } => {
                tool_calls.push(ChatToolCall {
                    id,
                    kind: "function".to_string(),
                    function: ChatFunctionCall {
                        name,
                        arguments: input.to_string(),
                    },
                });
            }
            AnthropicBlock::Other => {}
        }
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
        parsed.model.unwrap_or_else(|| model.to_string()),
    ))
}

pub fn convert_tools_to_anthropic(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|tool| {
            let func = tool.get("function")?;
            let name = func.get("name")?.as_str()?;
            let description = func
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let input_schema = func
                .get("parameters")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            Some(json!({
                "name": name,
                "description": description,
                "input_schema": input_schema
            }))
        })
        .collect()
}

pub fn convert_messages_to_anthropic(messages: &[Value]) -> (String, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut out: Vec<Value> = Vec::new();

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        if role == "system" {
            if let Some(text) = msg.get("content").and_then(Value::as_str) {
                system_parts.push(text.to_string());
            }
            continue;
        }

        if role == "tool" {
            let tool_use_id = msg
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("tool_call");
            let content = msg.get("content").and_then(Value::as_str).unwrap_or("");
            let block = json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id,
                "content": content
            });
            push_or_merge_message(&mut out, "user", vec![block]);
            continue;
        }

        let mut blocks = Vec::new();
        if let Some(text) = msg.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                blocks.push(json!({ "type": "text", "text": text }));
            }
        } else if let Some(items) = msg.get("content").and_then(Value::as_array) {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            blocks.push(json!({ "type": "text", "text": t }));
                        }
                    }
                    Some("image_url") => {
                        if let Some(url) = item
                            .get("image_url")
                            .and_then(|u| u.get("url"))
                            .and_then(Value::as_str)
                        {
                            if let Some((media_type, data)) = parse_data_uri(url) {
                                blocks.push(json!({
                                    "type": "image",
                                    "source": {
                                        "type": "base64",
                                        "media_type": media_type,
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
                let id = tc.get("id").and_then(Value::as_str).unwrap_or("call_1");
                if let Some(func) = tc.get("function") {
                    let name = func.get("name").and_then(Value::as_str).unwrap_or("");
                    let raw_args = func
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let input: Value = serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": id,
                        "name": name,
                        "input": input
                    }));
                }
            }
        }

        if !blocks.is_empty() {
            let target_role = if role == "assistant" {
                "assistant"
            } else {
                "user"
            };
            push_or_merge_message(&mut out, target_role, blocks);
        }
    }

    (system_parts.join("\n\n"), out)
}

fn push_or_merge_message(out: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>) {
    if let Some(last) = out.last_mut() {
        if last.get("role").and_then(Value::as_str) == Some(role) {
            if let Some(existing) = last.get_mut("content").and_then(Value::as_array_mut) {
                existing.append(&mut blocks);
                return;
            }
        }
    }
    out.push(json!({ "role": role, "content": blocks }));
}

fn parse_data_uri(uri: &str) -> Option<(String, String)> {
    let rest = uri.trim().strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let media_type = meta.split(';').next()?.trim();
    if media_type.is_empty() {
        return None;
    }
    Some((
        media_type.to_string(),
        data.chars().filter(|c| !c.is_whitespace()).collect(),
    ))
}
