use crate::provider_trait::{ProviderContext, ProviderTrait, StreamSender};
use crate::types::{
    now_unix_ms, ChatFunctionCall, ChatMessage, ChatRequest, ChatToolCall, HealthStatus,
    OllamaStatusSnapshot, ProviderCallError, ProviderHealth, ProviderKind, ProviderModel,
    ProviderStreamChunk,
};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::StreamExt;
use image::{imageops::FilterType, ImageFormat};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Cursor;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_OLLAMA_CALL_ID: AtomicU64 = AtomicU64::new(1);

const TCP_PROBE_TIMEOUT_MS: u64 = 150;
const STATUS_HTTP_TIMEOUT_MS: u64 = 400;
pub const OLLAMA_VISION_MAX_EDGE: u32 = 768;
pub const OLLAMA_VISION_NUM_CTX: u32 = 4096;

#[derive(Debug, Default)]
pub struct OllamaProvider;

impl OllamaProvider {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagEntry>,
}

#[derive(Debug, Deserialize)]
struct OllamaTagEntry {
    name: String,
    #[serde(default)]
    details: Option<OllamaModelDetails>,
}

#[derive(Debug, Deserialize)]
struct OllamaModelDetails {
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    families: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct OllamaPsResponse {
    #[serde(default)]
    models: Vec<OllamaRunningEntry>,
}

#[derive(Debug, Deserialize)]
struct OllamaRunningEntry {
    name: String,
    #[serde(default)]
    size_vram: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct OllamaChatResponse {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    message: Option<OllamaAssistantMessage>,
    #[serde(default)]
    done: bool,
}

#[derive(Debug, Deserialize, Default)]
struct OllamaAssistantMessage {
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<OllamaRawToolCall>,
}

#[derive(Debug, Deserialize)]
struct OllamaRawToolCall {
    #[serde(default)]
    id: Option<String>,
    function: OllamaRawFunction,
}

#[derive(Debug, Deserialize)]
struct OllamaRawFunction {
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[async_trait]
impl ProviderTrait for OllamaProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::OllamaLocal
    }

    fn supports_vision(&self) -> bool {
        true
    }

    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth {
        let checked_at_ms = now_unix_ms();
        let base = ctx.clean_base_url();
        if base.is_empty() {
            return ProviderHealth {
                id: ProviderKind::OllamaLocal,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some("Ollama base URL is empty".to_string()),
                checked_at_ms,
            };
        }

        let url = format!("{base}/api/tags");
        let probe_timeout = ctx.timeout.min(Duration::from_secs(4));
        let started = Instant::now();

        match ctx.client.get(&url).timeout(probe_timeout).send().await {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if !status.is_success() {
                    let body = resp.text().await.unwrap_or_default();
                    return ProviderHealth {
                        id: ProviderKind::OllamaLocal,
                        status: HealthStatus::Red,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Ollama HTTP {status}: {body}")),
                        checked_at_ms,
                    };
                }
                let model_count = resp
                    .json::<OllamaTagsResponse>()
                    .await
                    .map(|t| t.models.len())
                    .unwrap_or(0);
                if model_count == 0 {
                    ProviderHealth {
                        id: ProviderKind::OllamaLocal,
                        status: HealthStatus::Yellow,
                        latency_ms: Some(latency_ms),
                        message: Some("Ollama reachable, but no models installed".to_string()),
                        checked_at_ms,
                    }
                } else {
                    ProviderHealth {
                        id: ProviderKind::OllamaLocal,
                        status: HealthStatus::Green,
                        latency_ms: Some(latency_ms),
                        message: Some(format!(
                            "Ollama connected ({model_count} models, {latency_ms} ms)"
                        )),
                        checked_at_ms,
                    }
                }
            }
            Err(e) => ProviderHealth {
                id: ProviderKind::OllamaLocal,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some(format!("Ollama unreachable at {base}: {e}")),
                checked_at_ms,
            },
        }
    }

    async fn list_models(&self, ctx: &ProviderContext) -> Result<Vec<ProviderModel>, String> {
        list_models_with_timeout(&ctx.client, ctx.clean_base_url(), ctx.timeout).await
    }

    async fn chat_completion(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        chat_completions_with_timeout(
            &ctx.client,
            ctx.clean_base_url(),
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
        chat_completions_stream(
            &ctx.client,
            ctx.clean_base_url(),
            model,
            request,
            ctx.timeout,
            on_chunk,
        )
        .await
    }
}

/// Fast non-blocking TCP socket probe so `ProviderRegistry::snapshot()` reflects
/// true live Ollama reachability without stalling synchronous status hydration.
pub fn is_endpoint_reachable(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let port = parsed.port_or_known_default().unwrap_or(11434);

    let addrs: Vec<SocketAddr> = match (host, port).to_socket_addrs() {
        Ok(iter) => iter.take(2).collect(),
        Err(_) => return false,
    };

    addrs.into_iter().any(|addr| {
        TcpStream::connect_timeout(&addr, Duration::from_millis(TCP_PROBE_TIMEOUT_MS)).is_ok()
    })
}

/// Queries `/api/tags` and `/api/ps` to report full live Ollama connection & VRAM telemetry.
pub async fn probe_status(
    base_url: &str,
    selected_model: &str,
    vision_model: &str,
    enabled: bool,
) -> OllamaStatusSnapshot {
    let clean_base = base_url.trim().trim_end_matches('/').to_string();
    let probe_client = match Client::builder()
        .timeout(Duration::from_millis(STATUS_HTTP_TIMEOUT_MS))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return OllamaStatusSnapshot {
                enabled,
                connected: false,
                base_url: clean_base,
                selected_model: selected_model.to_string(),
                vision_model: vision_model.to_string(),
                model_installed: false,
                loaded_in_vram: false,
                vram_bytes: None,
                installed_models: Vec::new(),
                error: Some(format!("HTTP client init failed: {e}")),
            };
        }
    };

    let tags_url = format!("{clean_base}/api/tags");
    let tags_resp = match probe_client.get(&tags_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            return OllamaStatusSnapshot {
                enabled,
                connected: false,
                base_url: clean_base,
                selected_model: selected_model.to_string(),
                vision_model: vision_model.to_string(),
                model_installed: false,
                loaded_in_vram: false,
                vram_bytes: None,
                installed_models: Vec::new(),
                error: Some(format!("Ollama returned HTTP {}", r.status())),
            };
        }
        Err(_) => {
            return OllamaStatusSnapshot {
                enabled,
                connected: false,
                base_url: clean_base,
                selected_model: selected_model.to_string(),
                vision_model: vision_model.to_string(),
                model_installed: false,
                loaded_in_vram: false,
                vram_bytes: None,
                installed_models: Vec::new(),
                error: Some("Ollama is not running on this URL".to_string()),
            };
        }
    };

    let installed_models: Vec<String> = tags_resp
        .json::<OllamaTagsResponse>()
        .await
        .map(|t| t.models.into_iter().map(|m| m.name).collect())
        .unwrap_or_default();

    let model_installed = installed_models
        .iter()
        .any(|m| model_tag_matches(m, selected_model) || model_tag_matches(m, vision_model));

    let ps_url = format!("{clean_base}/api/ps");
    let (loaded_in_vram, vram_bytes) = match probe_client.get(&ps_url).send().await {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(ps) = resp.json::<OllamaPsResponse>().await {
                if let Some(hit) = ps.models.into_iter().find(|m| {
                    model_tag_matches(&m.name, selected_model)
                        || model_tag_matches(&m.name, vision_model)
                }) {
                    (true, hit.size_vram)
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            }
        }
        _ => (false, None),
    };

    OllamaStatusSnapshot {
        enabled,
        connected: true,
        base_url: clean_base,
        selected_model: selected_model.to_string(),
        vision_model: vision_model.to_string(),
        model_installed,
        loaded_in_vram,
        vram_bytes,
        installed_models,
        error: if model_installed {
            None
        } else {
            Some(format!(
                "Connected, but model `{selected_model}` is not pulled yet (`ollama pull {selected_model}`)"
            ))
        },
    }
}

pub async fn list_models(client: &Client, base_url: &str) -> Result<Vec<ProviderModel>, String> {
    list_models_with_timeout(client, base_url, Duration::from_secs(4)).await
}

async fn list_models_with_timeout(
    client: &Client,
    base_url: &str,
    timeout: Duration,
) -> Result<Vec<ProviderModel>, String> {
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let resp = client
        .get(&url)
        .timeout(timeout.min(Duration::from_secs(6)))
        .send()
        .await
        .map_err(|e| format!("Could not reach Ollama at {base_url}: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Ollama /api/tags failed (HTTP {status}): {body}"));
    }

    let parsed = resp
        .json::<OllamaTagsResponse>()
        .await
        .map_err(|e| format!("Invalid Ollama /api/tags JSON: {e}"))?;

    let mut models: Vec<ProviderModel> = parsed
        .models
        .into_iter()
        .map(|entry| {
            let supports_vision = infer_ollama_vision_support(&entry);
            ProviderModel {
                name: entry.name.clone(),
                id: entry.name,
                provider: ProviderKind::OllamaLocal,
                supports_vision,
                is_free: true,
                context_length: None,
            }
        })
        .collect();

    models.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(models)
}

pub async fn chat_completions(
    client: &Client,
    base_url: &str,
    model: &str,
    chat_req: &ChatRequest,
) -> Result<(ChatMessage, String), ProviderCallError> {
    chat_completions_with_timeout(client, base_url, model, chat_req, Duration::from_secs(12)).await
}

pub async fn chat_completions_with_timeout(
    client: &Client,
    base_url: &str,
    model: &str,
    chat_req: &ChatRequest,
    timeout: Duration,
) -> Result<(ChatMessage, String), ProviderCallError> {
    let url = format!("{}/api/chat", base_url.trim_end_matches('/'));
    let payload = build_ollama_payload(model, chat_req, false);

    let resp = client
        .post(&url)
        .timeout(timeout)
        .json(&payload)
        .send()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 15,
            reason: format!("Ollama local server unreachable at {base_url}: {e}"),
        })?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let cooldown_secs = if is_context_length_400(status, &body) {
            0
        } else {
            20
        };
        return Err(ProviderCallError::RetryNext {
            cooldown_secs,
            reason: format!("Ollama HTTP {status}: {body}"),
        });
    }

    let parsed =
        resp.json::<OllamaChatResponse>()
            .await
            .map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 10,
                reason: format!("Invalid Ollama /api/chat JSON: {e}"),
            })?;

    let msg = parsed.message.unwrap_or_default();
    let tool_calls = convert_raw_tool_calls(msg.tool_calls);
    let trimmed_content = msg.content.trim();
    let content = if trimmed_content.is_empty() {
        None
    } else {
        Some(msg.content)
    };

    Ok((
        ChatMessage {
            content,
            tool_calls,
        },
        parsed.model.unwrap_or_else(|| model.to_string()),
    ))
}

pub async fn chat_completions_stream(
    client: &Client,
    base_url: &str,
    model: &str,
    chat_req: &ChatRequest,
    timeout: Duration,
    on_chunk: StreamSender,
) -> Result<(ChatMessage, String), ProviderCallError> {
    let url = format!("{}/api/chat", base_url.trim_end_matches('/'));
    let payload = build_ollama_payload(model, chat_req, true);

    let resp = client
        .post(&url)
        .timeout(timeout)
        .json(&payload)
        .send()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 15,
            reason: format!("Ollama local server unreachable at {base_url}: {e}"),
        })?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let cooldown_secs = if is_context_length_400(status, &body) {
            0
        } else {
            20
        };
        return Err(ProviderCallError::RetryNext {
            cooldown_secs,
            reason: format!("Ollama HTTP {status}: {body}"),
        });
    }

    let mut stream = resp.bytes_stream();
    let mut line_buf = String::new();
    let mut content_buf = String::new();
    let mut tool_calls = Vec::new();
    let mut model_used = model.to_string();

    let read_fut = async {
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| ProviderCallError::RetryNext {
                cooldown_secs: 15,
                reason: format!("Ollama stream error: {e}"),
            })?;
            line_buf.push_str(&String::from_utf8_lossy(&chunk));

            while let Some(pos) = line_buf.find('\n') {
                let raw_line = line_buf[..pos].trim_end_matches('\r').trim().to_string();
                line_buf.drain(..=pos);
                if raw_line.is_empty() {
                    continue;
                }
                if let Ok(parsed) = serde_json::from_str::<OllamaChatResponse>(&raw_line) {
                    if let Some(m) = parsed.model.filter(|s| !s.is_empty()) {
                        model_used = m;
                    }
                    if let Some(msg) = parsed.message {
                        if !msg.content.is_empty() {
                            content_buf.push_str(&msg.content);
                            on_chunk(ProviderStreamChunk {
                                provider: ProviderKind::OllamaLocal,
                                model: model_used.clone(),
                                delta_text: Some(msg.content),
                                done: false,
                            });
                        }
                        if !msg.tool_calls.is_empty() {
                            tool_calls.extend(convert_raw_tool_calls(msg.tool_calls));
                        }
                    }
                    if parsed.done {
                        on_chunk(ProviderStreamChunk {
                            provider: ProviderKind::OllamaLocal,
                            model: model_used.clone(),
                            delta_text: None,
                            done: true,
                        });
                        return Ok(());
                    }
                }
            }
        }
        on_chunk(ProviderStreamChunk {
            provider: ProviderKind::OllamaLocal,
            model: model_used.clone(),
            delta_text: None,
            done: true,
        });
        Ok(())
    };

    tokio::time::timeout(timeout, read_fut)
        .await
        .map_err(|_| ProviderCallError::RetryNext {
            cooldown_secs: 15,
            reason: "Ollama stream timeout".to_string(),
        })??;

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

fn is_context_length_400(status: reqwest::StatusCode, body: &str) -> bool {
    if status != reqwest::StatusCode::BAD_REQUEST {
        return false;
    }
    let lower = body.to_lowercase();
    lower.contains("longer than") || lower.contains("context length") || lower.contains("too long")
}

pub fn build_ollama_payload(model: &str, chat_req: &ChatRequest, stream: bool) -> Value {
    let ollama_messages = convert_messages_to_ollama(&chat_req.messages);
    let has_images = ollama_messages.iter().any(|m| {
        m.get("images")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    });
    let is_vision_req = chat_req.is_vision || has_images;

    // Vision requests MUST enforce num_ctx: 4096 (even when tools are present).
    let default_ctx = if is_vision_req || chat_req.tools.is_empty() {
        OLLAMA_VISION_NUM_CTX
    } else {
        8192u32
    };
    let num_ctx = if is_vision_req {
        OLLAMA_VISION_NUM_CTX
    } else {
        std::env::var("AIRNXY_OLLAMA_NUM_CTX")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .map(|v| {
                if chat_req.tools.is_empty() {
                    v
                } else {
                    v.max(6144)
                }
            })
            .unwrap_or(default_ctx)
    };

    let mut payload = json!({
        "model": model,
        "stream": stream,
        "think": false,
        "keep_alive": "10m",
        "options": {
            "num_ctx": num_ctx,
            "temperature": chat_req.temperature,
        },
        "messages": ollama_messages,
    });

    if !chat_req.tools.is_empty() {
        payload["tools"] = Value::Array(chat_req.tools.clone());
    } else if chat_req.is_vision {
        payload["format"] = json!("json");
    }

    payload
}

fn convert_raw_tool_calls(raw: Vec<OllamaRawToolCall>) -> Vec<ChatToolCall> {
    raw.into_iter()
        .map(|tc| {
            let id = tc.id.filter(|s| !s.is_empty()).unwrap_or_else(|| {
                format!(
                    "ollama_call_{}",
                    NEXT_OLLAMA_CALL_ID.fetch_add(1, Ordering::SeqCst)
                )
            });
            let arg_str = match tc.function.arguments {
                Value::String(s) => s,
                other => other.to_string(),
            };
            ChatToolCall {
                id,
                kind: "function".to_string(),
                function: ChatFunctionCall {
                    name: tc.function.name,
                    arguments: arg_str,
                },
            }
        })
        .collect()
}

pub fn convert_messages_to_ollama(messages: &[Value]) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        let mut text_parts: Vec<String> = Vec::new();
        let mut images: Vec<String> = Vec::new();

        if let Some(s) = msg.get("content").and_then(Value::as_str) {
            text_parts.push(s.to_string());
        } else if let Some(arr) = msg.get("content").and_then(Value::as_array) {
            for item in arr {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            text_parts.push(t.to_string());
                        }
                    }
                    Some("image_url") => {
                        if let Some(url) = item
                            .get("image_url")
                            .and_then(|u| u.get("url"))
                            .and_then(Value::as_str)
                        {
                            if let Some(b64) = strip_data_uri_base64(url) {
                                images.push(downscale_base64_image_if_needed(
                                    &b64,
                                    OLLAMA_VISION_MAX_EDGE,
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut entry = json!({
            "role": role,
            "content": text_parts.join("\n"),
        });

        if !images.is_empty() {
            entry["images"] = json!(images);
        }

        if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
            let converted_calls: Vec<Value> = tcs
                .iter()
                .filter_map(|tc| {
                    let func = tc.get("function")?;
                    let name = func.get("name")?.as_str()?;
                    let args_val = match func.get("arguments") {
                        Some(Value::String(raw_json)) => {
                            serde_json::from_str::<Value>(raw_json).unwrap_or_else(|_| json!({}))
                        }
                        Some(obj @ Value::Object(_)) => obj.clone(),
                        _ => json!({}),
                    };
                    Some(json!({
                        "function": {
                            "name": name,
                            "arguments": args_val,
                        }
                    }))
                })
                .collect();
            if !converted_calls.is_empty() {
                entry["tool_calls"] = Value::Array(converted_calls);
            }
        }

        out.push(entry);
    }

    out
}

pub fn downscale_base64_image_if_needed(raw_b64: &str, max_edge: u32) -> String {
    let Ok(bytes) = STANDARD.decode(raw_b64) else {
        return raw_b64.to_string();
    };
    let Ok(img) = image::load_from_memory(&bytes) else {
        return raw_b64.to_string();
    };
    if img.width() <= max_edge && img.height() <= max_edge {
        return raw_b64.to_string();
    }
    let resized = img.resize(max_edge, max_edge, FilterType::Triangle);
    let mut buf = Vec::with_capacity(64 * 1024);
    if resized
        .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .is_err()
    {
        return raw_b64.to_string();
    }
    STANDARD.encode(&buf)
}

fn strip_data_uri_base64(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let body = if let Some(rest) = trimmed.strip_prefix("data:") {
        rest.split_once(',')?.1
    } else {
        trimmed
    };
    let clean: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    (!clean.is_empty()).then_some(clean)
}

fn model_tag_matches(installed: &str, wanted: &str) -> bool {
    let w = wanted.trim();
    !w.is_empty() && (installed == w || installed.starts_with(&format!("{w}:")))
}

fn infer_ollama_vision_support(entry: &OllamaTagEntry) -> bool {
    let lower = entry.name.to_ascii_lowercase();
    if lower.contains("qwen3.5")
        || lower.contains("vl")
        || lower.contains("vision")
        || lower.contains("llava")
        || lower.contains("gemma3")
        || lower.contains("minicpm-v")
        || lower.contains("pixtral")
        || lower.contains("moondream")
    {
        return true;
    }
    if let Some(ref details) = entry.details {
        if details
            .family
            .as_deref()
            .is_some_and(|f| f.contains("qwen35") || f.contains("vl") || f.contains("mllama"))
        {
            return true;
        }
        if details
            .families
            .iter()
            .any(|f| f.contains("clip") || f.contains("qwen35") || f.contains("vl"))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{build_ollama_payload, convert_messages_to_ollama};
    use crate::types::ChatRequest;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn converts_openai_tool_calls_and_vision_data_urls_for_ollama() {
        let msgs = vec![
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "Click Save" },
                    { "type": "image_url", "image_url": { "url": "data:image/png;base64,QUJDRA==" } }
                ]
            }),
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "click", "arguments": "{\"norm_x\":500,\"norm_y\":300}" }
                }]
            }),
            json!({
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "{\"ok\":true}"
            }),
        ];

        let converted = convert_messages_to_ollama(&msgs);
        assert_eq!(converted.len(), 3);
        assert_eq!(converted[0]["images"][0], "QUJDRA==");
        assert_eq!(converted[1]["tool_calls"][0]["function"]["name"], "click");
        assert_eq!(
            converted[1]["tool_calls"][0]["function"]["arguments"]["norm_x"],
            500
        );
        assert_eq!(converted[2]["role"], "tool");
    }

    #[test]
    fn downscales_oversized_image_to_768px_and_enforces_num_ctx_4096_with_tools() {
        let large_img =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(1920, 1080, Rgba([10, 20, 30, 255])));
        let mut raw_png = Vec::new();
        large_img
            .write_to(&mut Cursor::new(&mut raw_png), ImageFormat::Png)
            .expect("encode png");
        let data_url = format!("data:image/png;base64,{}", STANDARD.encode(&raw_png));

        let req = ChatRequest {
            messages: vec![json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "Locate Save button" },
                    { "type": "image_url", "image_url": { "url": data_url } }
                ]
            })],
            tools: vec![json!({
                "type": "function",
                "function": {
                    "name": "click",
                    "parameters": { "type": "object", "properties": {} }
                }
            })],
            temperature: 0.0,
            is_vision: true,
            prefer_precision_model: false,
        };

        let payload = build_ollama_payload("qwen3.5:4b", &req, false);
        assert_eq!(payload["options"]["num_ctx"], 4096);

        let sent_b64 = payload["messages"][0]["images"][0]
            .as_str()
            .expect("image base64");
        let sent_bytes = STANDARD.decode(sent_b64).expect("decode sent png");
        let decoded = image::load_from_memory(&sent_bytes).expect("load sent png");
        assert_eq!(decoded.width(), 768);
        assert_eq!(decoded.height(), 432);
    }
}
