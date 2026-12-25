use crate::openai_compat::{
    list_models_endpoint, openai_chat_completions, openai_chat_completions_stream,
};
use crate::provider_trait::{sanitize_error_text, ProviderContext, ProviderTrait, StreamSender};
use crate::types::{
    now_unix_ms, ChatMessage, ChatRequest, HealthStatus, ProviderCallError, ProviderHealth,
    ProviderKind, ProviderModel,
};
use async_trait::async_trait;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct ColabTunnelProvider;

impl ColabTunnelProvider {
    pub fn new() -> Self {
        Self
    }
}

pub fn colab_endpoint(base_url: &str, suffix: &str) -> Result<String, String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("Colab Tunnel base URL is not configured.".to_string());
    }
    let clean_suffix = suffix.trim_start_matches('/');
    if base.ends_with("/v1") {
        Ok(format!("{base}/{clean_suffix}"))
    } else {
        Ok(format!("{base}/v1/{clean_suffix}"))
    }
}

#[async_trait]
impl ProviderTrait for ColabTunnelProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::ColabTunnel
    }

    fn supports_vision(&self) -> bool {
        true
    }

    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth {
        let checked_at_ms = now_unix_ms();
        let url = match colab_endpoint(&ctx.base_url, "models") {
            Ok(u) => u,
            Err(msg) => {
                return ProviderHealth {
                    id: ProviderKind::ColabTunnel,
                    status: HealthStatus::Red,
                    latency_ms: None,
                    message: Some(msg),
                    checked_at_ms,
                };
            }
        };

        let probe_timeout = ctx.timeout.min(Duration::from_secs(6));
        let started = Instant::now();
        let mut req = ctx.client.get(&url).timeout(probe_timeout);
        if let Some(key) = ctx.api_key.as_ref().filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key.expose());
        }

        match req.send().await {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if status.is_success() {
                    ProviderHealth {
                        id: ProviderKind::ColabTunnel,
                        status: HealthStatus::Green,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Tunnel reachable ({latency_ms} ms)")),
                        checked_at_ms,
                    }
                } else {
                    let body = resp.text().await.unwrap_or_default();
                    let safe_body = sanitize_error_text(&body, ctx.api_key.as_ref());
                    let health_status = if matches!(status.as_u16(), 401 | 403) {
                        HealthStatus::Red
                    } else {
                        HealthStatus::Yellow
                    };
                    ProviderHealth {
                        id: ProviderKind::ColabTunnel,
                        status: health_status,
                        latency_ms: Some(latency_ms),
                        message: Some(format!("Tunnel HTTP {status}: {safe_body}")),
                        checked_at_ms,
                    }
                }
            }
            Err(e) => ProviderHealth {
                id: ProviderKind::ColabTunnel,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some(sanitize_error_text(
                    &format!("Tunnel unreachable: {e}"),
                    ctx.api_key.as_ref(),
                )),
                checked_at_ms,
            },
        }
    }

    async fn list_models(&self, ctx: &ProviderContext) -> Result<Vec<ProviderModel>, String> {
        let url = colab_endpoint(&ctx.base_url, "models")?;
        list_models_endpoint(
            ctx,
            ProviderKind::ColabTunnel,
            &url,
            ctx.api_key.as_ref(),
            &[],
        )
        .await
    }

    async fn chat_completion(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let url = colab_endpoint(&ctx.base_url, "chat/completions")
            .map_err(ProviderCallError::AuthError)?;
        openai_chat_completions(
            ctx,
            ProviderKind::ColabTunnel,
            &url,
            ctx.api_key.as_ref(),
            model,
            request,
            &[],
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
        let url = colab_endpoint(&ctx.base_url, "chat/completions")
            .map_err(ProviderCallError::AuthError)?;
        openai_chat_completions_stream(
            ctx,
            ProviderKind::ColabTunnel,
            &url,
            ctx.api_key.as_ref(),
            model,
            request,
            &[],
            on_chunk,
        )
        .await
    }
}
