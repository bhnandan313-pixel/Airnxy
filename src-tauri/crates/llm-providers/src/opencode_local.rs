use crate::types::{
    ChatFunctionCall, ChatMessage, ChatToolCall, ProviderCallError, ProviderKind, ProviderModel,
};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CALL_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Deserialize)]
struct SessionCreateResponse {
    id: String,
}

#[derive(Deserialize)]
struct OpenCodeMessageResponse {
    #[serde(default)]
    parts: Vec<Value>,
}

fn apply_basic_auth(
    req: reqwest::RequestBuilder,
    username: Option<&str>,
    password: Option<&str>,
) -> reqwest::RequestBuilder {
    match password.filter(|p| !p.trim().is_empty()) {
        Some(pass) => req.basic_auth(username.unwrap_or("opencode"), Some(pass)),
        None => req,
    }
}

/// Discovers configured models from a running `opencode serve` instance
/// (including any Google AI Ultra / Claude / Copilot providers authenticated in OpenCode).
pub async fn list_models(
    client: &Client,
    base_url: &str,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<Vec<ProviderModel>, String> {
    let base = base_url.trim_end_matches('/');
    let endpoints = [
        format!("{base}/provider"),
        format!("{base}/config/providers"),
        format!("{base}/api/provider"),
    ];

    let mut last_err = String::new();
    for url in endpoints {
        let resp = match apply_basic_auth(client.get(&url), username, password)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("Could not reach OpenCode server at {base}: {e}");
                continue;
            }
        };

        if !resp.status().is_success() {
            last_err = format!("OpenCode {url} returned HTTP {}", resp.status());
            continue;
        }

        if let Ok(body) = resp.json::<Value>().await {
            let models = extract_models_from_provider_json(&body);
            if !models.is_empty() {
                return Ok(models);
            }
        }
    }

    if last_err.is_empty() {
        Err("OpenCode server responded, but returned no enabled models.".to_string())
    } else {
        Err(last_err)
    }
}

/// Sends an Airnxy planning or vision step to a local `opencode serve` instance.
/// Because OpenCode manages its own server-side tools, Airnxy bridges its desktop/browser
/// tools via a strict JSON response contract when `tools` is non-empty.
pub async fn chat_completions(
    client: &Client,
    base_url: &str,
    username: Option<&str>,
    password: Option<&str>,
    model_spec: &str,
    messages: &[Value],
    tools: &[Value],
) -> Result<(ChatMessage, String), ProviderCallError> {
    let base = base_url.trim_end_matches('/');

    // 1. Create a lightweight ephemeral session for this step.
    let session_url = format!("{base}/session");
    let create_resp = apply_basic_auth(client.post(&session_url), username, password)
        .json(&json!({ "title": "Airnxy Desktop Step" }))
        .send()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 20,
            reason: format!("OpenCode local server unreachable at {base}: {e}"),
        })?;

    if !create_resp.status().is_success() {
        let status = create_resp.status();
        let body = create_resp.text().await.unwrap_or_default();
        return match status.as_u16() {
            401 | 403 => Err(ProviderCallError::AuthError(format!(
                "OpenCode local Basic Auth rejected (HTTP {status}): {body}"
            ))),
            _ => Err(ProviderCallError::RetryNext {
                cooldown_secs: 20,
                reason: format!("OpenCode /session failed (HTTP {status}): {body}"),
            }),
        };
    }

    let session = create_resp
        .json::<SessionCreateResponse>()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 15,
            reason: format!("Invalid OpenCode session JSON: {e}"),
        })?;

    // 2. Build prompt parts (transcript + any image data URLs + Airnxy tool contract).
    let (parts, _has_images) = build_opencode_parts(messages, tools);
    let mut body = json!({
        "parts": parts,
        "tools": {}
    });

    if let Some((provider_id, model_id)) = model_spec.split_once('/') {
        body["model"] = json!({
            "providerID": provider_id,
            "modelID": model_id
        });
    }

    let msg_url = format!("{base}/session/{}/message", session.id);
    let msg_resp = apply_basic_auth(client.post(&msg_url), username, password)
        .json(&body)
        .send()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 25,
            reason: format!("OpenCode message request failed: {e}"),
        })?;

    if !msg_resp.status().is_success() {
        let status = msg_resp.status();
        let err_body = msg_resp.text().await.unwrap_or_default();
        return Err(ProviderCallError::RetryNext {
            cooldown_secs: 30,
            reason: format!("OpenCode /message failed (HTTP {status}): {err_body}"),
        });
    }

    let parsed = msg_resp
        .json::<OpenCodeMessageResponse>()
        .await
        .map_err(|e| ProviderCallError::RetryNext {
            cooldown_secs: 15,
            reason: format!("Invalid OpenCode message response: {e}"),
        })?;

    let raw_text = parsed
        .parts
        .iter()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();

    if raw_text.is_empty() {
        return Err(ProviderCallError::RetryNext {
            cooldown_secs: 15,
            reason: "OpenCode local server returned an empty reply".to_string(),
        });
    }

    let message = if !tools.is_empty() {
        parse_bridged_tool_response(&raw_text)
    } else {
        ChatMessage {
            content: Some(raw_text),
            tool_calls: vec![],
        }
    };

    Ok((message, format!("opencode:{model_spec}")))
}

fn build_opencode_parts(messages: &[Value], tools: &[Value]) -> (Vec<Value>, bool) {
    let mut transcript = String::new();
    let mut parts: Vec<Value> = Vec::new();
    let mut has_images = false;

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("user");
        transcript.push_str(&format!("\n[{role}]\n"));
        if let Some(text) = msg.get("content").and_then(Value::as_str) {
            transcript.push_str(text);
            transcript.push('\n');
        } else if let Some(items) = msg.get("content").and_then(Value::as_array) {
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            transcript.push_str(t);
                            transcript.push('\n');
                        }
                    }
                    Some("image_url") => {
                        if let Some(url) = item
                            .get("image_url")
                            .and_then(|u| u.get("url"))
                            .and_then(Value::as_str)
                        {
                            has_images = true;
                            let mime = if url.contains("image/png") {
                                "image/png"
                            } else {
                                "image/jpeg"
                            };
                            parts.push(json!({
                                "type": "file",
                                "mime": mime,
                                "url": url
                            }));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
            transcript.push_str(&format!(
                "Tool calls requested: {}\n",
                Value::Array(tcs.clone())
            ));
        }
    }

    if !tools.is_empty() {
        let tool_list: Vec<Value> = tools
            .iter()
            .filter_map(|t| t.get("function").cloned())
            .collect();
        transcript.push_str(&format!(
            "\n[AIRNXY TOOL CONTRACT]\n\
             Do NOT invoke OpenCode's own shell/file tools. Instead, choose the next Airnxy action from these schemas:\n{}\n\
             Respond with ONLY valid JSON in one of these two shapes:\n\
             1) To call a tool: {{\"tool_calls\":[{{\"name\":\"<tool_name>\",\"arguments\":{{...}}}}]}}\n\
             2) When done: {{\"final_answer\":\"<1-2 short sentences>\"}}\n",
            Value::Array(tool_list)
        ));
    }

    parts.insert(0, json!({ "type": "text", "text": transcript }));
    (parts, has_images)
}

pub fn parse_bridged_tool_response(raw: &str) -> ChatMessage {
    let cleaned = extract_json_object(raw).unwrap_or(raw);
    if let Ok(parsed) = serde_json::from_str::<Value>(cleaned) {
        if let Some(calls) = parsed.get("tool_calls").and_then(Value::as_array) {
            let mut out = Vec::new();
            for call in calls {
                if let Some(name) = call.get("name").and_then(Value::as_str) {
                    let args = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    let arg_str = match args {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    let id = format!("oc_call_{}", NEXT_CALL_ID.fetch_add(1, Ordering::SeqCst));
                    out.push(ChatToolCall {
                        id,
                        kind: "function".to_string(),
                        function: ChatFunctionCall {
                            name: name.to_string(),
                            arguments: arg_str,
                        },
                    });
                }
            }
            if !out.is_empty() {
                return ChatMessage {
                    content: None,
                    tool_calls: out,
                };
            }
        }

        if let Some(answer) = parsed.get("final_answer").and_then(Value::as_str) {
            return ChatMessage {
                content: Some(answer.to_string()),
                tool_calls: vec![],
            };
        }
    }

    ChatMessage {
        content: Some(raw.to_string()),
        tool_calls: vec![],
    }
}

fn extract_json_object(raw: &str) -> Option<&str> {
    if let Some(fence_start) = raw.find("```") {
        let after_ticks = &raw[fence_start + 3..];
        let body_offset = after_ticks.find('\n').map(|idx| idx + 1).unwrap_or(0);
        let after_header = &after_ticks[body_offset..];
        if let Some(fence_end) = after_header.find("```") {
            let fenced = &after_header[..fence_end];
            if let (Some(s), Some(e)) = (fenced.find('{'), fenced.rfind('}')) {
                if e >= s {
                    return Some(&fenced[s..=e]);
                }
            }
        }
    }
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    (end >= start).then_some(&raw[start..=end])
}

fn extract_models_from_provider_json(body: &Value) -> Vec<ProviderModel> {
    let mut out = Vec::new();
    let providers = body
        .get("all")
        .and_then(Value::as_array)
        .or_else(|| body.get("providers").and_then(Value::as_array))
        .or_else(|| body.as_array());

    if let Some(list) = providers {
        for provider in list {
            let pid = provider
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("opencode");
            if let Some(models_map) = provider.get("models").and_then(Value::as_object) {
                for (mid, info) in models_map {
                    let full_id = format!("{pid}/{mid}");
                    let name = info
                        .get("name")
                        .and_then(Value::as_str)
                        .map(|n| format!("{pid} — {n}"))
                        .unwrap_or_else(|| full_id.clone());
                    out.push(ProviderModel {
                        id: full_id,
                        name,
                        provider: ProviderKind::OpencodeLocal,
                        supports_vision: true,
                        is_free: true,
                        context_length: None,
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}
