pub mod anthropic;
pub mod copilot;
pub mod ollama;
pub mod openai_compat;
pub mod opencode_local;
pub mod storage;
pub mod types;

use crate::copilot::CopilotClient;
use crate::storage::{
    delete_secret, env_fallback_secret, load_config_file, load_secret, save_config_file,
    save_secret, PersistedProvidersFile,
};
use reqwest::Client;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub use types::{
    ChatFunctionCall, ChatMessage, ChatRequest, ChatResponse, ChatToolCall, DeviceCodeResponse,
    OllamaStatusSnapshot, ProviderCallError, ProviderConfig, ProviderKind, ProviderModel,
    ProviderUpdateInput, ProvidersSnapshot,
};

pub struct ProviderRegistry {
    client: Client,
    copilot: CopilotClient,
    state: RwLock<PersistedProvidersFile>,
    cooldowns: Arc<Mutex<HashMap<String, Instant>>>,
}

impl ProviderRegistry {
    pub fn from_env() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| format!("Failed building shared LLM HTTP client: {e}"))?;

        let copilot = CopilotClient::new(client.clone());
        let mut persisted = load_config_file();

        // Hydrate live secret / connection status flags without persisting secrets to JSON.
        for cfg in &mut persisted.providers {
            hydrate_status_flags(cfg, &copilot);
        }

        Ok(Self {
            client,
            copilot,
            state: RwLock::new(persisted),
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn snapshot(&self) -> Result<ProvidersSnapshot, String> {
        let mut data = self
            .state
            .read()
            .map_err(|_| "Provider registry lock poisoned".to_string())?
            .clone();
        for cfg in &mut data.providers {
            hydrate_status_flags(cfg, &self.copilot);
        }
        data.providers.sort_by_key(|p| p.priority);
        Ok(ProvidersSnapshot {
            providers: data.providers,
            allow_paid_fallback: data.allow_paid_fallback,
            auto_failover: data.auto_failover,
        })
    }

    pub fn set_routing_flags(
        &self,
        allow_paid_fallback: bool,
        auto_failover: bool,
    ) -> Result<ProvidersSnapshot, String> {
        {
            let mut data = self
                .state
                .write()
                .map_err(|_| "Provider registry lock poisoned".to_string())?;
            data.allow_paid_fallback = allow_paid_fallback;
            data.auto_failover = auto_failover;
            save_config_file(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub async fn update_provider(
        &self,
        input: ProviderUpdateInput,
    ) -> Result<ProvidersSnapshot, String> {
        // Validate non-empty API keys before saving them to keyring.
        if let Some(ref raw_key) = input.api_key {
            let trimmed = raw_key.trim();
            if !trimmed.is_empty() {
                let base_url = input
                    .base_url
                    .as_deref()
                    .filter(|u| !u.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| self.current_base_url(input.id));

                match input.id {
                    ProviderKind::Openrouter | ProviderKind::Gemini | ProviderKind::OpencodeZen => {
                        openai_compat::verify_api_key(&self.client, input.id, &base_url, trimmed)
                            .await?;
                    }
                    ProviderKind::Anthropic => {
                        let _ = anthropic::list_models(&self.client, &base_url, trimmed).await?;
                    }
                    ProviderKind::OllamaLocal
                    | ProviderKind::OpencodeLocal
                    | ProviderKind::GithubCopilot => {}
                }
                save_secret(input.id.key_name(), trimmed)?;
            }
        }

        {
            let mut data = self
                .state
                .write()
                .map_err(|_| "Provider registry lock poisoned".to_string())?;
            if let Some(cfg) = data.providers.iter_mut().find(|p| p.id == input.id) {
                if let Some(enabled) = input.enabled {
                    cfg.enabled = enabled;
                }
                if let Some(priority) = input.priority {
                    cfg.priority = priority;
                }
                if let Some(model) = input.selected_model.filter(|s| !s.trim().is_empty()) {
                    cfg.selected_model = model.trim().to_string();
                }
                if let Some(vmodel) = input.vision_model.filter(|s| !s.trim().is_empty()) {
                    cfg.vision_model = vmodel.trim().to_string();
                }
                if let Some(url) = input.base_url.filter(|s| !s.trim().is_empty()) {
                    cfg.base_url = url.trim().trim_end_matches('/').to_string();
                }
                if let Some(user) = input.username {
                    let trimmed = user.trim();
                    cfg.username = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                cfg.last_error = None;
                hydrate_status_flags(cfg, &self.copilot);
            }
            data.providers.sort_by_key(|p| p.priority);
            save_config_file(&data)?;
        }

        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub fn remove_provider_secret(&self, kind: ProviderKind) -> Result<ProvidersSnapshot, String> {
        if kind == ProviderKind::GithubCopilot {
            self.copilot.logout()?;
        } else {
            delete_secret(kind.key_name())?;
        }
        {
            let mut data = self
                .state
                .write()
                .map_err(|_| "Provider registry lock poisoned".to_string())?;
            if let Some(cfg) = data.providers.iter_mut().find(|p| p.id == kind) {
                hydrate_status_flags(cfg, &self.copilot);
                cfg.last_error = None;
            }
            save_config_file(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub async fn start_copilot_login(&self) -> Result<DeviceCodeResponse, String> {
        self.copilot.start_device_flow().await
    }

    pub async fn complete_copilot_login(
        &self,
        device_code: &str,
        interval: u64,
        expires_in: u64,
    ) -> Result<ProvidersSnapshot, String> {
        let plan = self
            .copilot
            .poll_until_authorized(device_code, interval, expires_in)
            .await?;
        {
            let mut data = self
                .state
                .write()
                .map_err(|_| "Provider registry lock poisoned".to_string())?;
            if let Some(cfg) = data
                .providers
                .iter_mut()
                .find(|p| p.id == ProviderKind::GithubCopilot)
            {
                cfg.enabled = true;
                cfg.connected = true;
                cfg.has_secret = true;
                cfg.plan = Some(plan);
                cfg.last_error = None;
            }
            save_config_file(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub async fn list_models(&self, kind: ProviderKind) -> Result<Vec<ProviderModel>, String> {
        let cfg = self.provider_config(kind)?;
        let secret = resolve_secret(kind);

        match kind {
            ProviderKind::OllamaLocal => ollama::list_models(&self.client, &cfg.base_url).await,
            ProviderKind::GithubCopilot => self.copilot.list_models().await,
            ProviderKind::Openrouter | ProviderKind::Gemini | ProviderKind::OpencodeZen => {
                let key = secret.ok_or_else(|| {
                    format!("No API key configured for {}.", kind.display_label())
                })?;
                openai_compat::list_models(&self.client, kind, &cfg.base_url, &key).await
            }
            ProviderKind::Anthropic => {
                let key = secret
                    .ok_or_else(|| "No API key configured for Anthropic Claude.".to_string())?;
                anthropic::list_models(&self.client, &cfg.base_url, &key).await
            }
            ProviderKind::OpencodeLocal => {
                opencode_local::list_models(
                    &self.client,
                    &cfg.base_url,
                    cfg.username.as_deref(),
                    secret.as_deref(),
                )
                .await
            }
        }
    }

    /// Executes a chat or vision request walking enabled providers in priority order
    /// with automatic cooldowns and failover.
    pub async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, String> {
        let snapshot = self.snapshot()?;
        let mut candidates: Vec<ProviderConfig> = snapshot
            .providers
            .into_iter()
            .filter(|p| p.enabled && p.connected)
            .collect();
        candidates.sort_by_key(|p| p.priority);

        if candidates.is_empty() {
            return Err(
                "No AI provider is enabled and connected. Open Settings → Providers to sign in to GitHub Copilot, connect OpenCode, or add a Gemini / Anthropic / OpenRouter key."
                    .to_string(),
            );
        }

        let mut errors: Vec<String> = Vec::new();
        let primary_label = candidates[0].label.clone();

        for (index, cfg) in candidates.iter().enumerate() {
            if !snapshot.auto_failover && index > 0 {
                break;
            }
            let model = if request.is_vision {
                cfg.vision_model.clone()
            } else {
                cfg.selected_model.clone()
            };

            if !snapshot.allow_paid_fallback
                && cfg.id == ProviderKind::Openrouter
                && !is_free_slug(&model)
            {
                errors.push(format!(
                    "{}: paid model skipped (free-only mode)",
                    cfg.label
                ));
                continue;
            }

            let cooldown_key = format!("{}:{model}", cfg.id.key_name());
            if self.is_in_cooldown(&cooldown_key) {
                errors.push(format!("{} ({model}): on cooldown", cfg.label));
                continue;
            }

            let result = self.invoke_single(cfg, &model, &request).await;
            match result {
                Ok((message, model_used)) => {
                    self.record_provider_error(cfg.id, None);
                    let fallback_notice = if index > 0 {
                        Some(format!(
                            "{primary_label} unavailable; routed via {} ({model_used}).",
                            cfg.label
                        ))
                    } else {
                        None
                    };
                    return Ok(ChatResponse {
                        message,
                        provider_used: cfg.id,
                        model_used,
                        fallback_notice,
                    });
                }
                Err(err) => {
                    let reason = err.reason().to_string();
                    self.record_provider_error(cfg.id, Some(reason.clone()));
                    match &err {
                        ProviderCallError::RetryNext { cooldown_secs, .. } => {
                            self.set_cooldown(&cooldown_key, *cooldown_secs);
                        }
                        ProviderCallError::CreditsExhausted(_) => {
                            self.set_cooldown(&cooldown_key, 300);
                            if cfg.id == ProviderKind::Openrouter && !is_free_slug(&model) {
                                let free_key = format!("{}:openrouter/free", cfg.id.key_name());
                                if !self.is_in_cooldown(&free_key) {
                                    if let Ok((message, model_used)) =
                                        self.invoke_single(cfg, "openrouter/free", &request).await
                                    {
                                        self.record_provider_error(cfg.id, None);
                                        return Ok(ChatResponse {
                                            message,
                                            provider_used: cfg.id,
                                            model_used,
                                            fallback_notice: Some(
                                                "Paid OpenRouter credits exhausted; switched to openrouter/free."
                                                    .to_string(),
                                            ),
                                        });
                                    }
                                }
                            }
                        }
                        ProviderCallError::AuthError(_) => {}
                    }
                    errors.push(format!("{}: {reason}", cfg.label));
                }
            }
        }

        Err(format!(
            "All enabled AI providers failed: {}",
            errors.join(" | ")
        ))
    }

    async fn invoke_single(
        &self,
        cfg: &ProviderConfig,
        model: &str,
        req: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let secret = resolve_secret(cfg.id);
        match cfg.id {
            ProviderKind::OllamaLocal => {
                ollama::chat_completions(&self.client, &cfg.base_url, model, req).await
            }
            ProviderKind::GithubCopilot => {
                self.copilot
                    .chat_completions(model, &req.messages, &req.tools, req.temperature)
                    .await
            }
            ProviderKind::Openrouter | ProviderKind::Gemini | ProviderKind::OpencodeZen => {
                let key = secret.ok_or_else(|| {
                    ProviderCallError::AuthError(format!(
                        "Missing API key for {}",
                        cfg.id.display_label()
                    ))
                })?;
                openai_compat::chat_completions(
                    &self.client,
                    cfg.id,
                    &cfg.base_url,
                    &key,
                    model,
                    req,
                )
                .await
            }
            ProviderKind::Anthropic => {
                let key = secret.ok_or_else(|| {
                    ProviderCallError::AuthError("Missing Anthropic API key".to_string())
                })?;
                anthropic::chat_completions(&self.client, &cfg.base_url, &key, model, req).await
            }
            ProviderKind::OpencodeLocal => {
                opencode_local::chat_completions(
                    &self.client,
                    &cfg.base_url,
                    cfg.username.as_deref(),
                    secret.as_deref(),
                    model,
                    &req.messages,
                    &req.tools,
                )
                .await
            }
        }
    }

    pub fn clear_cooldowns(&self) -> Result<(), String> {
        self.cooldowns
            .lock()
            .map_err(|_| "Provider cooldown lock poisoned".to_string())?
            .clear();
        Ok(())
    }

    fn is_in_cooldown(&self, key: &str) -> bool {
        let Ok(mut map) = self.cooldowns.lock() else {
            return false;
        };
        if let Some(&until) = map.get(key) {
            if Instant::now() < until {
                return true;
            }
            map.remove(key);
        }
        false
    }

    fn set_cooldown(&self, key: &str, secs: u64) {
        if let Ok(mut map) = self.cooldowns.lock() {
            map.insert(key.to_string(), Instant::now() + Duration::from_secs(secs));
        }
    }

    fn record_provider_error(&self, kind: ProviderKind, err: Option<String>) {
        if let Ok(mut data) = self.state.write() {
            if let Some(cfg) = data.providers.iter_mut().find(|p| p.id == kind) {
                cfg.last_error = err;
            }
        }
    }

    fn provider_config(&self, kind: ProviderKind) -> Result<ProviderConfig, String> {
        self.state
            .read()
            .map_err(|_| "Provider registry lock poisoned".to_string())?
            .providers
            .iter()
            .find(|p| p.id == kind)
            .cloned()
            .ok_or_else(|| format!("Unknown provider: {}", kind.key_name()))
    }

    pub fn ollama_config(&self) -> Option<ProviderConfig> {
        self.provider_config(ProviderKind::OllamaLocal).ok()
    }

    pub async fn ollama_status(&self) -> Result<OllamaStatusSnapshot, String> {
        let cfg = self.provider_config(ProviderKind::OllamaLocal)?;
        Ok(ollama::probe_status(
            &cfg.base_url,
            &cfg.selected_model,
            &cfg.vision_model,
            cfg.enabled,
        )
        .await)
    }

    fn current_base_url(&self, kind: ProviderKind) -> String {
        self.provider_config(kind)
            .map(|c| c.base_url)
            .unwrap_or_else(|_| kind.default_base_url().to_string())
    }
}

fn resolve_secret(kind: ProviderKind) -> Option<String> {
    load_secret(kind.key_name())
        .ok()
        .flatten()
        .or_else(|| env_fallback_secret(kind))
}

fn hydrate_status_flags(cfg: &mut ProviderConfig, copilot: &CopilotClient) {
    match cfg.id {
        ProviderKind::OllamaLocal => {
            cfg.has_secret = false;
            cfg.connected = ollama::is_endpoint_reachable(&cfg.base_url);
            cfg.plan = if cfg.connected {
                Some("Local GPU".to_string())
            } else {
                None
            };
        }
        ProviderKind::GithubCopilot => {
            cfg.connected = copilot.is_connected();
            cfg.has_secret = cfg.connected;
            if let Some(plan) = copilot.cached_plan() {
                cfg.plan = Some(plan);
            }
        }
        ProviderKind::OpencodeLocal => {
            cfg.has_secret = resolve_secret(cfg.id).is_some();
            cfg.connected = ollama::is_endpoint_reachable(&cfg.base_url);
        }
        _ => {
            cfg.has_secret = resolve_secret(cfg.id).is_some();
            cfg.connected = cfg.has_secret;
        }
    }
}

fn is_free_slug(model_id: &str) -> bool {
    model_id == "openrouter/free" || model_id.ends_with(":free") || model_id.ends_with("-free")
}

#[cfg(test)]
mod tests {
    use super::anthropic::{convert_messages_to_anthropic, convert_tools_to_anthropic};
    use super::opencode_local::parse_bridged_tool_response;
    use serde_json::json;

    #[test]
    fn converts_openai_messages_and_tools_to_anthropic() {
        let messages = vec![
            json!({ "role": "system", "content": "Be concise." }),
            json!({
                "role": "user",
                "content": [
                    { "type": "text", "text": "Find Save" },
                    { "type": "image_url", "image_url": { "url": "data:image/jpeg;base64,AAAA" } }
                ]
            }),
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "click", "arguments": "{\"x\":100,\"y\":200}" }
                }]
            }),
            json!({
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "{\"ok\":true}"
            }),
        ];
        let tools = vec![json!({
            "type": "function",
            "function": {
                "name": "click",
                "description": "Click screen coordinates",
                "parameters": { "type": "object", "properties": { "x": { "type": "number" } } }
            }
        })];

        let (sys, out) = convert_messages_to_anthropic(&messages);
        assert_eq!(sys, "Be concise.");
        assert_eq!(out.len(), 3);
        assert_eq!(out[0]["content"][1]["type"], "image");
        assert_eq!(out[1]["content"][0]["type"], "tool_use");
        assert_eq!(out[2]["content"][0]["type"], "tool_result");

        let converted_tools = convert_tools_to_anthropic(&tools);
        assert_eq!(converted_tools[0]["name"], "click");
        assert!(converted_tools[0]["input_schema"].is_object());
    }

    #[test]
    fn parses_opencode_bridged_tool_calls_and_final_answers() {
        let tool_reply = parse_bridged_tool_response(
            "```json\n{\"tool_calls\":[{\"name\":\"browser_open\",\"arguments\":{\"url\":\"https://example.com\"}}]}\n```",
        );
        assert_eq!(tool_reply.tool_calls.len(), 1);
        assert_eq!(tool_reply.tool_calls[0].function.name, "browser_open");

        let final_reply = parse_bridged_tool_response("{\"final_answer\":\"Opened example.com.\"}");
        assert!(final_reply.tool_calls.is_empty());
        assert_eq!(final_reply.content.as_deref(), Some("Opened example.com."));
    }
}
