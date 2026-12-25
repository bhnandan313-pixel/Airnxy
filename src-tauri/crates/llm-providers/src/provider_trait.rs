use crate::types::{
    ChatMessage, ChatRequest, ProviderCallError, ProviderHealth, ProviderKind, ProviderModel,
    ProviderStreamChunk, RedactedSecret,
};
use async_trait::async_trait;
use reqwest::Client;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub type StreamSender = Arc<dyn Fn(ProviderStreamChunk) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ProviderContext {
    pub client: Client,
    pub base_url: String,
    pub api_key: Option<RedactedSecret>,
    pub timeout: Duration,
    pub headers: HashMap<String, String>,
}

impl ProviderContext {
    pub fn new(
        client: Client,
        base_url: impl Into<String>,
        api_key: Option<RedactedSecret>,
        timeout: Duration,
    ) -> Self {
        Self {
            client,
            base_url: base_url.into(),
            api_key,
            timeout,
            headers: HashMap::new(),
        }
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self
    }

    pub fn clean_base_url(&self) -> &str {
        self.base_url.trim().trim_end_matches('/')
    }
}

#[async_trait]
pub trait ProviderTrait: Send + Sync {
    fn kind(&self) -> ProviderKind;
    fn supports_vision(&self) -> bool;
    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth;
    async fn list_models(&self, ctx: &ProviderContext) -> Result<Vec<ProviderModel>, String>;
    async fn chat_completion(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError>;
    async fn chat_completion_stream(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
        on_chunk: StreamSender,
    ) -> Result<(ChatMessage, String), ProviderCallError>;
}

pub fn sanitize_error_text(raw: &str, secret: Option<&RedactedSecret>) -> String {
    match secret {
        Some(sec) if !sec.is_empty() => raw.replace(sec.expose(), "[REDACTED]"),
        _ => raw.to_string(),
    }
}
