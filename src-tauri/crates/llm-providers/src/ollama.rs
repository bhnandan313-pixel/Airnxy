use crate::types::{
    ChatFunctionCall, ChatMessage, ChatRequest, ChatToolCall, OllamaStatusSnapshot,
    ProviderCallError, ProviderKind, ProviderModel,
};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static NEXT_OLLAMA_CALL_ID: AtomicU64 = AtomicU64::new(1);

const TCP_PROBE_TIMEOUT_MS: u64 = 150;
const STATUS_HTTP_TIMEOUT_MS: u64 = 400;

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
    message: OllamaAssistantMessage,
}

#[derive(Debug, Deserialize)]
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

    addrs
        .into_iter()
        .any(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(TCP_PROBE_TIMEOUT_MS)).is_ok())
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
    let url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(4))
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
    let url = format!("{}/api/chat", base_url.trim_end_matches('/'));
    let ollama_messages = convert_messages_to_ollama(&chat_req.messages);

    let default_ctx = if chat_req.tools.is_empty() {
        4096u32
    } else {
        6144u32
    };
    let num_ctx = std::env::var("AIRNXY_OLLAMA_NUM_CTX")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .map(|v| {
            if chat_req.tools.is_empty() {
                v
            } else {
                v.max(6144)
            }
        })
        .unwrap_or(default_ctx);

    let mut payload = json!({
        "model": model,
        "stream": false,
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

    let resp = client
        .post(&url)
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
        return Err(ProviderCallError::RetryNext {
            cooldown_secs: 20,
            reason: format!("Ollama HTTP {status}: {body}"),
        });
    }

    let parsed = resp
        .json::<OllamaChatResponse>()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 10,
            reason: format!("Invalid Ollama /api/chat JSON: {e}"),
        })?;

    let tool_calls: Vec<ChatToolCall> = parsed
        .message
        .tool_calls
        .into_iter()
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
        .collect();

    let trimmed_content = parsed.message.content.trim();
    let content = if trimmed_content.is_empty() {
        None
    } else {
        Some(parsed.message.content)
    };

    Ok((
        ChatMessage {
            content,
            tool_calls,
        },
        parsed.model.unwrap_or_else(|| model.to_string()),
    ))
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
                                images.push(b64);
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
    use super::convert_messages_to_ollama;
    use serde_json::json;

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
}
