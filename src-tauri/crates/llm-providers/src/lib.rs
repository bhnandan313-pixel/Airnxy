pub mod anthropic;
pub mod colab_tunnel;
pub mod copilot;
pub mod gemini;
pub mod ollama;
pub mod openai_compat;
pub mod opencode_local;
pub mod provider_trait;
pub mod storage;
pub mod types;

use crate::anthropic::AnthropicProvider;
use crate::colab_tunnel::ColabTunnelProvider;
use crate::copilot::{is_custom_proxy_url, CopilotClient};
use crate::gemini::GeminiProvider;
use crate::ollama::OllamaProvider;
use crate::openai_compat::OpenAiCompatProvider;
use crate::opencode_local::OpencodeLocalProvider;
use crate::storage::{
    default_secret_store, env_fallback_secret, load_config_file, normalize_gemini_base_url,
    save_config_file, PersistedProvidersFile,
};
use reqwest::Client;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub use provider_trait::{ProviderContext, ProviderTrait, StreamSender};
pub use storage::{
    EncryptedFileSecretStore, FallbackSecretStore, InMemorySecretStore, KeyringSecretStore,
    SecretStore,
};
pub use types::{
    ChatFunctionCall, ChatMessage, ChatRequest, ChatResponse, ChatToolCall, DeviceCodeResponse,
    FailoverNotice, HealthStatus, OllamaStatusSnapshot, ProviderCallError, ProviderConfig,
    ProviderHealth, ProviderKind, ProviderMetrics, ProviderModel, ProviderStreamChunk,
    ProviderUpdateInput, ProvidersSnapshot, RedactedSecret,
};

pub struct ProviderRegistry {
    client: Client,
    copilot: Arc<CopilotClient>,
    providers: HashMap<ProviderKind, Arc<dyn ProviderTrait>>,
    secret_store: Arc<dyn SecretStore>,
    state: RwLock<PersistedProvidersFile>,
    cooldowns: Arc<Mutex<HashMap<String, Instant>>>,
    metrics: Arc<Mutex<HashMap<ProviderKind, ProviderMetrics>>>,
    persist_to_disk: bool,
}

impl ProviderRegistry {
    pub fn from_env() -> Result<Self, String> {
        let persisted = load_config_file();
        let secret_store = default_secret_store();
        let mut reg = Self::build_internal(persisted, secret_store, true)?;
        reg.persist_to_disk = true;
        Ok(reg)
    }

    pub fn with_config_and_store(
        persisted: PersistedProvidersFile,
        secret_store: Arc<dyn SecretStore>,
    ) -> Result<Self, String> {
        Self::build_internal(persisted, secret_store, false)
    }

    fn build_internal(
        mut persisted: PersistedProvidersFile,
        secret_store: Arc<dyn SecretStore>,
        persist_to_disk: bool,
    ) -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| format!("Failed building shared LLM HTTP client: {e}"))?;

        let copilot = Arc::new(CopilotClient::with_secret_store(
            client.clone(),
            Arc::clone(&secret_store),
        ));

        for cfg in &mut persisted.providers {
            if cfg.id == ProviderKind::Gemini {
                cfg.base_url = normalize_gemini_base_url(&cfg.base_url);
            }
            hydrate_status_flags(cfg, &copilot, secret_store.as_ref());
        }

        let mut providers: HashMap<ProviderKind, Arc<dyn ProviderTrait>> = HashMap::new();
        providers.insert(
            ProviderKind::ColabTunnel,
            Arc::new(ColabTunnelProvider::new()),
        );
        providers.insert(ProviderKind::OllamaLocal, Arc::new(OllamaProvider::new()));
        providers.insert(
            ProviderKind::GithubCopilot,
            Arc::clone(&copilot) as Arc<dyn ProviderTrait>,
        );
        providers.insert(
            ProviderKind::Openrouter,
            Arc::new(OpenAiCompatProvider::new(ProviderKind::Openrouter)),
        );
        providers.insert(ProviderKind::Gemini, Arc::new(GeminiProvider::new()));
        providers.insert(ProviderKind::Anthropic, Arc::new(AnthropicProvider::new()));
        providers.insert(
            ProviderKind::OpencodeZen,
            Arc::new(OpenAiCompatProvider::new(ProviderKind::OpencodeZen)),
        );
        providers.insert(
            ProviderKind::OpencodeLocal,
            Arc::new(OpencodeLocalProvider::new()),
        );

        Ok(Self {
            client,
            copilot,
            providers,
            secret_store,
            state: RwLock::new(persisted),
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
            metrics: Arc::new(Mutex::new(HashMap::new())),
            persist_to_disk,
        })
    }

    pub fn secret_store(&self) -> Arc<dyn SecretStore> {
        Arc::clone(&self.secret_store)
    }

    pub fn snapshot(&self) -> Result<ProvidersSnapshot, String> {
        let mut data = self
            .state
            .read()
            .map_err(|_| "Provider registry lock poisoned".to_string())?
            .clone();
        for cfg in &mut data.providers {
            hydrate_status_flags(cfg, &self.copilot, self.secret_store.as_ref());
        }
        data.providers.sort_by_key(|p| p.priority);
        Ok(ProvidersSnapshot {
            providers: data.providers,
            allow_paid_fallback: data.allow_paid_fallback,
            auto_failover: data.auto_failover,
            request_timeout_secs: data.request_timeout_secs,
            max_retries: data.max_retries,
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
            self.maybe_save(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub fn set_routing_config(
        &self,
        allow_paid_fallback: bool,
        auto_failover: bool,
        request_timeout_secs: u64,
        max_retries: u8,
    ) -> Result<ProvidersSnapshot, String> {
        {
            let mut data = self
                .state
                .write()
                .map_err(|_| "Provider registry lock poisoned".to_string())?;
            data.allow_paid_fallback = allow_paid_fallback;
            data.auto_failover = auto_failover;
            data.request_timeout_secs = request_timeout_secs.clamp(3, 120);
            data.max_retries = max_retries.min(3);
            self.maybe_save(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub async fn update_provider(
        &self,
        input: ProviderUpdateInput,
    ) -> Result<ProvidersSnapshot, String> {
        // Validate non-empty API keys before saving them to SecretStore.
        if let Some(ref raw_key) = input.api_key {
            let trimmed = raw_key.trim();
            if !trimmed.is_empty() {
                let raw_base = input
                    .base_url
                    .as_deref()
                    .filter(|u| !u.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| self.current_base_url(input.id));

                let base_url = if input.id == ProviderKind::Gemini {
                    normalize_gemini_base_url(&raw_base)
                } else {
                    raw_base
                };

                match input.id {
                    ProviderKind::Openrouter | ProviderKind::OpencodeZen => {
                        openai_compat::verify_api_key(&self.client, input.id, &base_url, trimmed)
                            .await?;
                    }
                    ProviderKind::Gemini => {
                        let ctx = ProviderContext::new(
                            self.client.clone(),
                            base_url,
                            Some(RedactedSecret::new(trimmed)),
                            Duration::from_secs(10),
                        );
                        let health = GeminiProvider::new().health_check(&ctx).await;
                        if health.status != HealthStatus::Green {
                            return Err(health.message.unwrap_or_else(|| {
                                "Gemini API key verification failed".to_string()
                            }));
                        }
                    }
                    ProviderKind::Anthropic => {
                        let _ = anthropic::list_models(&self.client, &base_url, trimmed).await?;
                    }
                    ProviderKind::GithubCopilot => {
                        self.copilot.set_direct_token(trimmed)?;
                    }
                    ProviderKind::ColabTunnel
                    | ProviderKind::OllamaLocal
                    | ProviderKind::OpencodeLocal => {}
                }

                if input.id != ProviderKind::GithubCopilot {
                    self.secret_store
                        .save_secret(input.id.key_name(), &RedactedSecret::new(trimmed))?;
                }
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
                if let Some(url) = input.base_url {
                    let trimmed = url.trim().trim_end_matches('/');
                    if input.id == ProviderKind::Gemini {
                        cfg.base_url = normalize_gemini_base_url(trimmed);
                    } else if !trimmed.is_empty() || input.id == ProviderKind::ColabTunnel {
                        cfg.base_url = trimmed.to_string();
                    }
                }
                if let Some(user) = input.username {
                    let trimmed = user.trim();
                    cfg.username = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                if let Some(ref referer) = input.http_referer {
                    let trimmed = referer.trim();
                    cfg.http_referer = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                if let Some(ref title) = input.x_title {
                    let trimmed = title.trim();
                    cfg.x_title = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                cfg.last_error = None;
                hydrate_status_flags(cfg, &self.copilot, self.secret_store.as_ref());
            }
            data.providers.sort_by_key(|p| p.priority);
            self.maybe_save(&data)?;
        }

        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub fn remove_provider_secret(&self, kind: ProviderKind) -> Result<ProvidersSnapshot, String> {
        if kind == ProviderKind::GithubCopilot {
            self.copilot.logout()?;
        } else {
            self.secret_store.delete_secret(kind.key_name())?;
        }
        {
            let mut data = self
                .state
                .write()
                .map_err(|_| "Provider registry lock poisoned".to_string())?;
            if let Some(cfg) = data.providers.iter_mut().find(|p| p.id == kind) {
                hydrate_status_flags(cfg, &self.copilot, self.secret_store.as_ref());
                cfg.last_error = None;
            }
            self.maybe_save(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub async fn test_connection(&self, kind: ProviderKind) -> Result<ProviderHealth, String> {
        let cfg = self.provider_config(kind)?;
        let timeout_secs = self
            .state
            .read()
            .map(|s| s.request_timeout_secs)
            .unwrap_or(types::DEFAULT_REQUEST_TIMEOUT_SECS);
        let ctx = self.build_context(&cfg, Duration::from_secs(timeout_secs.clamp(3, 120)));
        let provider = self
            .providers
            .get(&kind)
            .ok_or_else(|| format!("Unknown provider: {}", kind.key_name()))?;

        let health = provider.health_check(&ctx).await;

        if let Ok(mut data) = self.state.write() {
            if let Some(entry) = data.providers.iter_mut().find(|p| p.id == kind) {
                entry.last_latency_ms = health.latency_ms;
                entry.connected = health.status != HealthStatus::Red;
                entry.last_error = if health.status == HealthStatus::Green {
                    None
                } else {
                    health.message.clone()
                };
            }
        }

        Ok(health)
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
            self.maybe_save(&data)?;
        }
        self.clear_cooldowns()?;
        self.snapshot()
    }

    pub async fn list_models(&self, kind: ProviderKind) -> Result<Vec<ProviderModel>, String> {
        let cfg = self.provider_config(kind)?;
        let timeout_secs = self
            .state
            .read()
            .map(|s| s.request_timeout_secs)
            .unwrap_or(types::DEFAULT_REQUEST_TIMEOUT_SECS);
        let ctx = self.build_context(&cfg, Duration::from_secs(timeout_secs.clamp(3, 120)));
        let provider = self
            .providers
            .get(&kind)
            .ok_or_else(|| format!("Unknown provider: {}", kind.key_name()))?;
        provider.list_models(&ctx).await
    }

    /// Executes a chat or vision request walking enabled providers in priority order
    /// with configurable timeouts, retries, cooldowns, and automatic failover.
    pub async fn chat(&self, request: ChatRequest) -> Result<ChatResponse, String> {
        self.chat_internal(request, None).await
    }

    pub async fn chat_stream(
        &self,
        request: ChatRequest,
        on_chunk: StreamSender,
    ) -> Result<ChatResponse, String> {
        self.chat_internal(request, Some(on_chunk)).await
    }

    async fn chat_internal(
        &self,
        request: ChatRequest,
        on_chunk: Option<StreamSender>,
    ) -> Result<ChatResponse, String> {
        let snapshot = self.snapshot()?;
        let mut candidates: Vec<ProviderConfig> = snapshot
            .providers
            .into_iter()
            .filter(|p| p.enabled && p.connected)
            .collect();
        candidates.sort_by_key(|p| p.priority);

        if candidates.is_empty() {
            return Err(
                "No AI provider is enabled and connected. Open Settings → Providers to sign in to GitHub Copilot, configure Colab Tunnel, or add an OpenRouter / Gemini key."
                    .to_string(),
            );
        }

        let timeout = Duration::from_secs(snapshot.request_timeout_secs.clamp(3, 120));
        let max_retries = snapshot.max_retries.min(3);
        let primary_kind = candidates[0].id;
        let primary_label = candidates[0].label.clone();

        let mut errors: Vec<String> = Vec::new();
        let mut first_failure_reason: Option<String> = None;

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
                let msg = format!("{}: paid model skipped (free-only mode)", cfg.label);
                if first_failure_reason.is_none() {
                    first_failure_reason = Some(msg.clone());
                }
                errors.push(msg);
                continue;
            }

            let cooldown_key = format!("{}:{model}", cfg.id.key_name());
            if self.is_in_cooldown(&cooldown_key) {
                let msg = format!("{} ({model}): on cooldown", cfg.label);
                if first_failure_reason.is_none() {
                    first_failure_reason = Some(msg.clone());
                }
                errors.push(msg);
                continue;
            }

            let Some(provider) = self.providers.get(&cfg.id) else {
                continue;
            };
            let ctx = self.build_context(cfg, timeout);

            let mut attempt: u8 = 0;
            loop {
                let started = Instant::now();
                let result = match on_chunk.as_ref() {
                    Some(sender) => {
                        provider
                            .chat_completion_stream(&ctx, &model, &request, Arc::clone(sender))
                            .await
                    }
                    None => provider.chat_completion(&ctx, &model, &request).await,
                };

                match result {
                    Ok((message, model_used)) => {
                        let latency_ms = started.elapsed().as_millis() as u64;
                        self.record_provider_success(cfg.id, latency_ms);

                        let (fallback_notice, failover_notice) = if index > 0 {
                            let reason = first_failure_reason
                                .clone()
                                .unwrap_or_else(|| "Primary provider unavailable".to_string());
                            (
                                Some(format!(
                                    "{primary_label} unavailable; routed via {} ({model_used}).",
                                    cfg.label
                                )),
                                Some(FailoverNotice {
                                    from_provider: primary_kind,
                                    to_provider: cfg.id,
                                    model_used: model_used.clone(),
                                    reason,
                                    latency_ms,
                                }),
                            )
                        } else {
                            (None, None)
                        };

                        return Ok(ChatResponse {
                            message,
                            provider_used: cfg.id,
                            model_used,
                            fallback_notice,
                            failover_notice,
                            latency_ms,
                        });
                    }
                    Err(err) => {
                        self.record_provider_failure(cfg.id);

                        if err.is_retryable_transient() && attempt < max_retries {
                            attempt = attempt.saturating_add(1);
                            tokio::time::sleep(Duration::from_millis(75)).await;
                            continue;
                        }

                        let reason = err.reason().to_string();
                        if first_failure_reason.is_none() {
                            first_failure_reason = Some(reason.clone());
                        }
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
                                        let free_start = Instant::now();
                                        let free_res = match on_chunk.as_ref() {
                                            Some(sender) => {
                                                provider
                                                    .chat_completion_stream(
                                                        &ctx,
                                                        "openrouter/free",
                                                        &request,
                                                        Arc::clone(sender),
                                                    )
                                                    .await
                                            }
                                            None => {
                                                provider
                                                    .chat_completion(
                                                        &ctx,
                                                        "openrouter/free",
                                                        &request,
                                                    )
                                                    .await
                                            }
                                        };
                                        if let Ok((message, model_used)) = free_res {
                                            let latency_ms =
                                                free_start.elapsed().as_millis() as u64;
                                            self.record_provider_success(cfg.id, latency_ms);
                                            return Ok(ChatResponse {
                                                message,
                                                provider_used: cfg.id,
                                                model_used,
                                                fallback_notice: Some(
                                                    "Paid OpenRouter credits exhausted; switched to openrouter/free."
                                                        .to_string(),
                                                ),
                                                failover_notice: Some(FailoverNotice {
                                                    from_provider: primary_kind,
                                                    to_provider: cfg.id,
                                                    model_used: "openrouter/free".to_string(),
                                                    reason: "OpenRouter credits exhausted (402)".to_string(),
                                                    latency_ms,
                                                }),
                                                latency_ms,
                                            });
                                        }
                                    }
                                }
                            }
                            ProviderCallError::AuthError(_) => {}
                        }
                        errors.push(format!("{}: {reason}", cfg.label));
                        break;
                    }
                }
            }
        }

        Err(format!(
            "All enabled AI providers failed: {}",
            errors.join(" | ")
        ))
    }

    pub fn metrics(&self) -> HashMap<ProviderKind, ProviderMetrics> {
        self.metrics.lock().map(|m| m.clone()).unwrap_or_default()
    }

    pub fn clear_cooldowns(&self) -> Result<(), String> {
        self.cooldowns
            .lock()
            .map_err(|_| "Provider cooldown lock poisoned".to_string())?
            .clear();
        Ok(())
    }

    fn build_context(&self, cfg: &ProviderConfig, timeout: Duration) -> ProviderContext {
        let secret = resolve_secret(cfg.id, self.secret_store.as_ref());
        let mut ctx =
            ProviderContext::new(self.client.clone(), cfg.base_url.clone(), secret, timeout);
        if let Some(ref referer) = cfg.http_referer {
            if !referer.trim().is_empty() {
                ctx = ctx.with_header("HTTP-Referer", referer.trim());
            }
        }
        if let Some(ref title) = cfg.x_title {
            if !title.trim().is_empty() {
                ctx = ctx.with_header("X-Title", title.trim());
            }
        }
        if let Some(ref username) = cfg.username {
            if !username.trim().is_empty() {
                ctx = ctx.with_header("X-Opencode-Username", username.trim());
            }
        }
        ctx
    }

    fn maybe_save(&self, data: &PersistedProvidersFile) -> Result<(), String> {
        if self.persist_to_disk {
            save_config_file(data)?;
        }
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

    fn record_provider_success(&self, kind: ProviderKind, latency_ms: u64) {
        if let Ok(mut data) = self.state.write() {
            if let Some(cfg) = data.providers.iter_mut().find(|p| p.id == kind) {
                cfg.last_error = None;
                cfg.last_latency_ms = Some(latency_ms);
            }
        }
        if let Ok(mut metrics) = self.metrics.lock() {
            let entry = metrics.entry(kind).or_default();
            entry.total_requests += 1;
            entry.last_latency_ms = Some(latency_ms);
            let prev_success = entry
                .total_requests
                .saturating_sub(entry.failed_requests)
                .saturating_sub(1);
            entry.avg_latency_ms = Some(match entry.avg_latency_ms {
                Some(prev) if prev_success > 0 => {
                    ((prev * prev_success) + latency_ms) / (prev_success + 1)
                }
                _ => latency_ms,
            });
        }
    }

    fn record_provider_failure(&self, kind: ProviderKind) {
        if let Ok(mut metrics) = self.metrics.lock() {
            let entry = metrics.entry(kind).or_default();
            entry.total_requests += 1;
            entry.failed_requests += 1;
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

fn resolve_secret(kind: ProviderKind, store: &dyn SecretStore) -> Option<RedactedSecret> {
    store
        .load_secret(kind.key_name())
        .ok()
        .flatten()
        .or_else(|| env_fallback_secret(kind).map(RedactedSecret::new))
}

fn hydrate_status_flags(
    cfg: &mut ProviderConfig,
    copilot: &CopilotClient,
    store: &dyn SecretStore,
) {
    match cfg.id {
        ProviderKind::ColabTunnel => {
            cfg.has_secret = resolve_secret(cfg.id, store).is_some();
            cfg.connected = !cfg.base_url.trim().is_empty();
            cfg.plan = if cfg.connected {
                Some("Remote Tunnel".to_string())
            } else {
                None
            };
        }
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
            let has_direct_or_oauth =
                copilot.is_connected() || resolve_secret(cfg.id, store).is_some();
            if is_custom_proxy_url(&cfg.base_url) {
                cfg.connected = true;
                cfg.has_secret = has_direct_or_oauth;
                cfg.plan = Some("Custom Proxy".to_string());
            } else {
                cfg.connected = has_direct_or_oauth;
                cfg.has_secret = has_direct_or_oauth;
                if let Some(plan) = copilot.cached_plan() {
                    cfg.plan = Some(plan);
                }
            }
        }
        ProviderKind::OpencodeLocal => {
            cfg.has_secret = resolve_secret(cfg.id, store).is_some();
            cfg.connected = ollama::is_endpoint_reachable(&cfg.base_url);
        }
        _ => {
            cfg.has_secret = resolve_secret(cfg.id, store).is_some();
            cfg.connected = cfg.has_secret;
        }
    }
}

fn is_free_slug(model_id: &str) -> bool {
    model_id == "openrouter/free" || model_id.ends_with(":free") || model_id.ends_with("-free")
}

#[cfg(test)]
mod tests;
