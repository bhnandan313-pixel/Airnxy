use crate::provider_trait::{sanitize_error_text, ProviderContext, ProviderTrait, StreamSender};
use crate::types::{
    now_unix_ms, ChatFunctionCall, ChatMessage, ChatRequest, ChatToolCall, HealthStatus,
    ProviderCallError, ProviderHealth, ProviderKind, ProviderModel, ProviderStreamChunk,
    RedactedSecret,
};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Deserialize)]
struct OpenAiChatResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    message: ChatMessage,
}

#[derive(Deserialize)]
struct OpenAiStreamChunk {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<OpenAiStreamChoice>,
}

#[derive(Deserialize)]
struct OpenAiStreamChoice {
    #[serde(default)]
    delta: OpenAiDelta,
}

#[derive(Deserialize, Default)]
struct OpenAiDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<OpenAiStreamToolCallDelta>,
}

#[derive(Deserialize)]
struct OpenAiStreamToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<OpenAiStreamFunctionDelta>,
}

#[derive(Deserialize)]
struct OpenAiStreamFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ModelsListResponse {
    #[serde(default)]
    data: Vec<RawModelEntry>,
}

#[derive(Deserialize)]
struct RawModelEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    architecture: Option<ModelArchitecture>,
    #[serde(default)]
    pricing: Option<ModelPricing>,
}

#[derive(Deserialize)]
struct ModelArchitecture {
    #[serde(default)]
    input_modalities: Vec<String>,
}

#[derive(Deserialize)]
struct ModelPricing {
    prompt: Option<String>,
    completion: Option<String>,
}

pub struct OpenAiCompatProvider {
    kind: ProviderKind,
}

impl OpenAiCompatProvider {
    pub fn new(kind: ProviderKind) -> Self {
        Self { kind }
    }
}

#[async_trait]
impl ProviderTrait for OpenAiCompatProvider {
    fn kind(&self) -> ProviderKind {
        self.kind
    }

    fn supports_vision(&self) -> bool {
        true
    }

    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth {
        let checked_at_ms = now_unix_ms();
        let Some(ref key) = ctx.api_key else {
            return ProviderHealth {
                id: self.kind,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some(format!("Missing API key for {}", self.kind.display_label())),
                checked_at_ms,
            };
        };

        let base = ctx.clean_base_url();
        let url = match self.kind {
            ProviderKind::Openrouter => format!("{base}/key"),
            _ => format!("{base}/models"),
        };

        let started = Instant::now();
        let mut req = ctx
            .client
            .get(&url)
            .bearer_auth(key.expose())
            .timeout(ctx.timeout);
        if self.kind == ProviderKind::Openrouter {
            req = apply_openrouter_headers(req, ctx);
        }

        match req.send().await {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if status.is_success() {
                    ProviderHealth {
                        id: self.kind,
                        status: HealthStatus::Green,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Connected ({latency_ms} ms)")),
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
                        id: self.kind,
                        status: health_status,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("HTTP {status}: {safe_body}")),
                        checked_at_ms,
                    }
                }
            }
            Err(e) => ProviderHealth {
                id: self.kind,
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
            .ok_or_else(|| format!("No API key configured for {}.", self.kind.display_label()))?;
        list_models_with_ctx(ctx, self.kind, key).await
    }

    async fn chat_completion(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let key = ctx.api_key.as_ref().ok_or_else(|| {
            ProviderCallError::AuthError(format!(
                "Missing API key for {}",
                self.kind.display_label()
            ))
        })?;
        let url = format!("{}/chat/completions", ctx.clean_base_url());
        openai_chat_completions(ctx, self.kind, &url, Some(key), model, request, &[]).await
    }

    async fn chat_completion_stream(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
        on_chunk: StreamSender,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let key = ctx.api_key.as_ref().ok_or_else(|| {
            ProviderCallError::AuthError(format!(
                "Missing API key for {}",
                self.kind.display_label()
            ))
        })?;
        let url = format!("{}/chat/completions", ctx.clean_base_url());
        openai_chat_completions_stream(
            ctx,
            self.kind,
            &url,
            Some(key),
            model,
            request,
            &[],
            on_chunk,
        )
        .await
    }
}

fn apply_openrouter_headers(
    req: reqwest::RequestBuilder,
    ctx: &ProviderContext,
) -> reqwest::RequestBuilder {
    let referer = ctx
        .headers
        .get("HTTP-Referer")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("https://airnxy.local");
    let title = ctx
        .headers
        .get("X-Title")
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Airnxy Desktop Agent");
    req.header("HTTP-Referer", referer).header("X-Title", title)
}

/// Validates an API key against an authenticated endpoint before saving.
pub async fn verify_api_key(
    client: &Client,
    kind: ProviderKind,
    base_url: &str,
    api_key: &str,
) -> Result<(), String> {
    let base = base_url.trim_end_matches('/');
    let url = match kind {
        // OpenRouter's /models is public; /key requires a valid API key.
        ProviderKind::Openrouter => format!("{base}/key"),
        _ => format!("{base}/models"),
    };

    let resp = client
        .get(&url)
        .bearer_auth(api_key)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Failed verifying {} key: {e}", kind.display_label()))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "{} key validation failed (HTTP {status}): {}",
            kind.display_label(),
            body.replace(api_key, "[REDACTED]")
        ));
    }
    Ok(())
}

pub async fn list_models(
    client: &Client,
    kind: ProviderKind,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<ProviderModel>, String> {
    let ctx = ProviderContext::new(
        client.clone(),
        base_url,
        Some(RedactedSecret::new(api_key)),
        std::time::Duration::from_secs(12),
    );
    let key = ctx
        .api_key
        .as_ref()
        .ok_or_else(|| "Missing API key".to_string())?;
    list_models_with_ctx(&ctx, kind, key).await
}

pub async fn list_models_with_ctx(
    ctx: &ProviderContext,
    kind: ProviderKind,
    api_key: &RedactedSecret,
) -> Result<Vec<ProviderModel>, String> {
    let url = format!("{}/models", ctx.clean_base_url());
    list_models_endpoint(ctx, kind, &url, Some(api_key), &[]).await
}

pub async fn list_models_endpoint(
    ctx: &ProviderContext,
    kind: ProviderKind,
    url: &str,
    api_key: Option<&RedactedSecret>,
    extra_headers: &[(&str, &str)],
) -> Result<Vec<ProviderModel>, String> {
    let mut req = ctx.client.get(url).timeout(ctx.timeout);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key.expose());
    }
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    if kind == ProviderKind::Openrouter {
        req = apply_openrouter_headers(req, ctx);
    }

    let resp = req.send().await.map_err(|e| {
        format!(
            "Failed fetching models for {}: {}",
            kind.display_label(),
            sanitize_error_text(&e.to_string(), api_key)
        )
    })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "{} /models failed (HTTP {status}): {}",
            kind.display_label(),
            sanitize_error_text(&body, api_key)
        ));
    }

    let parsed = resp
        .json::<ModelsListResponse>()
        .await
        .map_err(|e| format!("Invalid /models JSON from {}: {e}", kind.display_label()))?;

    let mut models: Vec<ProviderModel> = parsed
        .data
        .into_iter()
        .map(|entry| {
            let supports_vision = match &entry.architecture {
                Some(arch) if !arch.input_modalities.is_empty() => {
                    arch.input_modalities.iter().any(|m| m == "image")
                }
                _ => {
                    let lower = entry.id.to_ascii_lowercase();
                    kind == ProviderKind::Gemini
                        || kind == ProviderKind::ColabTunnel
                        || lower.contains("gemini")
                        || lower.contains("claude")
                        || lower.contains("gpt-4o")
                        || lower.contains("gpt-5")
                        || lower.contains("vision")
                        || lower.contains("vl")
                        || lower.contains("qwen")
                }
            };
            let is_free = entry.id == "openrouter/free"
                || entry.id.ends_with(":free")
                || entry.id.ends_with("-free")
                || entry.pricing.as_ref().is_some_and(|p| {
                    is_zero_price(p.prompt.as_deref()) && is_zero_price(p.completion.as_deref())
                });

            let display = entry
                .name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| entry.id.clone());

            ProviderModel {
                id: entry.id,
                name: display,
                provider: kind,
                supports_vision,
                is_free,
                context_length: entry.context_length,
            }
        })
        .collect();

    models.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(models)
}

pub async fn chat_completions(
    client: &Client,
    kind: ProviderKind,
    base_url: &str,
    api_key: &str,
    model: &str,
    chat_req: &ChatRequest,
) -> Result<(ChatMessage, String), ProviderCallError> {
    let ctx = ProviderContext::new(
        client.clone(),
        base_url,
        Some(RedactedSecret::new(api_key)),
        std::time::Duration::from_secs(12),
    );
    let key = ctx.api_key.as_ref();
    let url = format!("{}/chat/completions", ctx.clean_base_url());
    openai_chat_completions(&ctx, kind, &url, key, model, chat_req, &[]).await
}

pub async fn openai_chat_completions(
    ctx: &ProviderContext,
    kind: ProviderKind,
    url: &str,
    api_key: Option<&RedactedSecret>,
    model: &str,
    chat_req: &ChatRequest,
    extra_headers: &[(&str, &str)],
) -> Result<(ChatMessage, String), ProviderCallError> {
    let payload = build_openai_payload(kind, model, chat_req, false);

    let mut req = ctx.client.post(url).timeout(ctx.timeout).json(&payload);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key.expose());
    }
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    if kind == ProviderKind::Openrouter {
        req = apply_openrouter_headers(req, ctx);
    }

    let resp = req.send().await.map_err(|e| ProviderCallError::RetryNext {
        cooldown_secs: 25,
        reason: format!(
            "{} {}: {}",
            kind.display_label(),
            if e.is_timeout() {
                "timeout"
            } else {
                "network error"
            },
            sanitize_error_text(&e.to_string(), api_key)
        ),
    })?;

    let status = resp.status();
    let retry_after = parse_retry_after(&resp);

    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(classify_http_status(
            kind,
            model,
            status.as_u16(),
            retry_after,
            &body,
            api_key,
        ));
    }

    let parsed =
        resp.json::<OpenAiChatResponse>()
            .await
            .map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 20,
                reason: format!("{} invalid completion JSON: {e}", kind.display_label()),
            })?;

    let choice = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| ProviderCallError::RetryNext {
            cooldown_secs: 20,
            reason: format!("{} returned zero choices", kind.display_label()),
        })?;

    Ok((
        choice.message,
        parsed.model.unwrap_or_else(|| model.to_string()),
    ))
}

#[allow(clippy::too_many_arguments)]
pub async fn openai_chat_completions_stream(
    ctx: &ProviderContext,
    kind: ProviderKind,
    url: &str,
    api_key: Option<&RedactedSecret>,
    model: &str,
    chat_req: &ChatRequest,
    extra_headers: &[(&str, &str)],
    on_chunk: StreamSender,
) -> Result<(ChatMessage, String), ProviderCallError> {
    let payload = build_openai_payload(kind, model, chat_req, true);

    let mut req = ctx.client.post(url).timeout(ctx.timeout).json(&payload);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(key.expose());
    }
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    if kind == ProviderKind::Openrouter {
        req = apply_openrouter_headers(req, ctx);
    }

    let resp = req.send().await.map_err(|e| ProviderCallError::RetryNext {
        cooldown_secs: 25,
        reason: format!(
            "{} {}: {}",
            kind.display_label(),
            if e.is_timeout() {
                "timeout"
            } else {
                "network error"
            },
            sanitize_error_text(&e.to_string(), api_key)
        ),
    })?;

    let status = resp.status();
    let retry_after = parse_retry_after(&resp);

    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(classify_http_status(
            kind,
            model,
            status.as_u16(),
            retry_after,
            &body,
            api_key,
        ));
    }

    let mut stream = resp.bytes_stream();
    let mut line_buf = String::new();
    let mut content_buf = String::new();
    let mut model_used = model.to_string();
    let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

    let read_fut = async {
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 20,
                reason: format!("{} stream error: {e}", kind.display_label()),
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
                    on_chunk(ProviderStreamChunk {
                        provider: kind,
                        model: model_used.clone(),
                        delta_text: None,
                        done: true,
                    });
                    return Ok(());
                }
                if let Ok(parsed) = serde_json::from_str::<OpenAiStreamChunk>(data) {
                    if let Some(m) = parsed.model.filter(|s| !s.is_empty()) {
                        model_used = m;
                    }
                    if let Some(choice) = parsed.choices.into_iter().next() {
                        if let Some(delta_text) = choice.delta.content {
                            if !delta_text.is_empty() {
                                content_buf.push_str(&delta_text);
                                on_chunk(ProviderStreamChunk {
                                    provider: kind,
                                    model: model_used.clone(),
                                    delta_text: Some(delta_text),
                                    done: false,
                                });
                            }
                        }
                        for tc in choice.delta.tool_calls {
                            let entry = tool_acc
                                .entry(tc.index)
                                .or_insert_with(|| (String::new(), String::new(), String::new()));
                            if let Some(id) = tc.id.filter(|s| !s.is_empty()) {
                                entry.0 = id;
                            }
                            if let Some(func) = tc.function {
                                if let Some(name) = func.name.filter(|s| !s.is_empty()) {
                                    entry.1.push_str(&name);
                                }
                                if let Some(args) = func.arguments {
                                    entry.2.push_str(&args);
                                }
                            }
                        }
                    }
                }
            }
        }
        on_chunk(ProviderStreamChunk {
            provider: kind,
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
            reason: format!("{} stream timeout", kind.display_label()),
        })??;

    let tool_calls = tool_acc
        .into_iter()
        .map(|(idx, (id, name, arguments))| ChatToolCall {
            id: if id.is_empty() {
                format!("stream_call_{idx}")
            } else {
                id
            },
            kind: "function".to_string(),
            function: ChatFunctionCall { name, arguments },
        })
        .collect();

    let content = if content_buf.trim().is_empty() {
        None
    } else {
        Some(content_buf)
    };

    Ok((
        ChatMessage {
            content,
            tool_calls,
        },
        model_used,
    ))
}

fn build_openai_payload(
    kind: ProviderKind,
    model: &str,
    chat_req: &ChatRequest,
    stream: bool,
) -> Value {
    let mut payload = json!({
        "model": model,
        "temperature": chat_req.temperature,
        "messages": chat_req.messages,
        "stream": stream,
    });
    if !chat_req.tools.is_empty() {
        payload["tools"] = Value::Array(chat_req.tools.clone());
        payload["tool_choice"] = Value::String("auto".to_string());
    }
    if kind == ProviderKind::Openrouter {
        payload["provider"] = json!({ "sort": "latency", "allow_fallbacks": true });
    }
    payload
}

pub fn parse_retry_after(resp: &reqwest::Response) -> u64 {
    resp.headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(60)
}

pub fn classify_http_status(
    kind: ProviderKind,
    model: &str,
    status_code: u16,
    retry_after: u64,
    body: &str,
    secret: Option<&RedactedSecret>,
) -> ProviderCallError {
    let safe_body = sanitize_error_text(body, secret);
    match status_code {
        401 | 403 => ProviderCallError::AuthError(format!(
            "{} authentication failed (HTTP {status_code}): {safe_body}",
            kind.display_label()
        )),
        402 => ProviderCallError::CreditsExhausted(format!(
            "{} credits exhausted (402): {safe_body}",
            kind.display_label()
        )),
        404 => ProviderCallError::RetryNext {
            cooldown_secs: 300,
            reason: format!(
                "{} model `{model}` not found (404): {safe_body}",
                kind.display_label()
            ),
        },
        429 => ProviderCallError::RetryNext {
            cooldown_secs: retry_after.clamp(15, 300),
            reason: format!("{} rate limited (429): {safe_body}", kind.display_label()),
        },
        500..=599 => ProviderCallError::RetryNext {
            cooldown_secs: 30,
            reason: format!(
                "{} server error (HTTP {status_code}): {safe_body}",
                kind.display_label()
            ),
        },
        _ => ProviderCallError::RetryNext {
            cooldown_secs: 45,
            reason: format!("{} HTTP {status_code}: {safe_body}", kind.display_label()),
        },
    }
}

fn is_zero_price(raw: Option<&str>) -> bool {
    raw.and_then(|s| s.parse::<f64>().ok())
        .is_some_and(|v| v == 0.0)
}
