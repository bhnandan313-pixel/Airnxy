use crate::types::{ChatMessage, ChatRequest, ProviderCallError, ProviderKind, ProviderModel};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct OpenAiChatResponse {
    #[serde(default)]
    model: Option<String>,
    choices: Vec<OpenAiChoice>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    message: ChatMessage,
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
        .send()
        .await
        .map_err(|e| format!("Failed verifying {} key: {e}", kind.display_label()))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "{} key validation failed (HTTP {status}): {body}",
            kind.display_label()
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
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let resp = client
        .get(&url)
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|e| format!("Failed fetching models for {}: {e}", kind.display_label()))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "{} /models failed (HTTP {status}): {body}",
            kind.display_label()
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
                        || lower.contains("gemini")
                        || lower.contains("claude")
                        || lower.contains("gpt-4o")
                        || lower.contains("gpt-5")
                        || lower.contains("vision")
                        || lower.contains("vl")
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
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let mut payload = json!({
        "model": model,
        "temperature": chat_req.temperature,
        "messages": chat_req.messages,
    });
    if !chat_req.tools.is_empty() {
        payload["tools"] = Value::Array(chat_req.tools.clone());
        payload["tool_choice"] = Value::String("auto".to_string());
    }
    if kind == ProviderKind::Openrouter {
        payload["provider"] = json!({ "sort": "latency", "allow_fallbacks": true });
    }

    let mut req = client.post(&url).bearer_auth(api_key).json(&payload);
    if kind == ProviderKind::Openrouter {
        req = req
            .header("HTTP-Referer", "https://airnxy.local")
            .header("X-Title", "Airnxy Desktop Agent");
    }

    let resp = req.send().await.map_err(|e| ProviderCallError::RetryNext {
        cooldown_secs: 25,
        reason: format!("{} network/timeout: {e}", kind.display_label()),
    })?;

    let status = resp.status();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(60);

    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return match status.as_u16() {
            401 | 403 => Err(ProviderCallError::AuthError(format!(
                "{} authentication failed (HTTP {status}): {body}",
                kind.display_label()
            ))),
            402 => Err(ProviderCallError::CreditsExhausted(format!(
                "{} credits exhausted (402): {body}",
                kind.display_label()
            ))),
            404 => Err(ProviderCallError::RetryNext {
                cooldown_secs: 300,
                reason: format!(
                    "{} model `{model}` not found (404): {body}",
                    kind.display_label()
                ),
            }),
            429 => Err(ProviderCallError::RetryNext {
                cooldown_secs: retry_after.clamp(15, 300),
                reason: format!("{} rate limited (429): {body}", kind.display_label()),
            }),
            _ => Err(ProviderCallError::RetryNext {
                cooldown_secs: 45,
                reason: format!("{} HTTP {status}: {body}", kind.display_label()),
            }),
        };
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

fn is_zero_price(raw: Option<&str>) -> bool {
    raw.and_then(|s| s.parse::<f64>().ok())
        .is_some_and(|v| v == 0.0)
}
