use crate::openai_compat::{
    classify_http_status, list_models_endpoint, openai_chat_completions,
    openai_chat_completions_stream, parse_retry_after,
};
use crate::provider_trait::{sanitize_error_text, ProviderContext, ProviderTrait, StreamSender};
use crate::storage::{default_secret_store, SecretStore};
use crate::types::{
    now_unix_ms, ChatFunctionCall, ChatMessage, ChatRequest, ChatToolCall, DeviceCodeResponse,
    HealthStatus, ProviderCallError, ProviderHealth, ProviderKind, ProviderModel,
    ProviderStreamChunk, RedactedSecret,
};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::StreamExt;
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::time::sleep;

const COPILOT_KEYRING_ACCOUNT: &str = "github_copilot_oauth_token";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const COPILOT_USER_URL: &str = "https://api.github.com/copilot_internal/user";
const COPILOT_TOKEN_URL: &str = "https://api.github.com/copilot_internal/v2/token";
const DEFAULT_COPILOT_API: &str = "https://api.githubcopilot.com";
const DEFAULT_INDIVIDUAL_COPILOT_API: &str = "https://api.individual.githubcopilot.com";
const DEFAULT_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";

const EDITOR_VERSION: &str = "vscode/1.104.1";
const PLUGIN_VERSION: &str = "copilot-chat/0.26.7";
const USER_AGENT: &str = "GitHubCopilotChat/0.26.7";
const COPILOT_API_VERSION: &str = "2025-04-01";

#[derive(Debug, Clone)]
pub struct CopilotSession {
    pub token: String,
    pub api_base_url: String,
    pub plan: String,
    pub expires_at: u64,
}

#[derive(Deserialize)]
struct AccessTokenPollResponse {
    access_token: Option<String>,
    error: Option<String>,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct CopilotUserResponse {
    #[serde(default)]
    copilot_plan: Option<String>,
    #[serde(default)]
    endpoints: Option<CopilotEndpoints>,
}

#[derive(Deserialize)]
struct CopilotTokenResponse {
    token: String,
    expires_at: Option<u64>,
    endpoints: Option<CopilotEndpoints>,
}

#[derive(Deserialize)]
struct CopilotEndpoints {
    api: Option<String>,
}

#[derive(Deserialize)]
struct ModelsListResponse {
    #[serde(default)]
    data: Vec<RawCopilotModel>,
}

#[derive(Deserialize)]
struct RawCopilotModel {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    model_picker_enabled: Option<bool>,
    #[serde(default)]
    capabilities: Option<RawCopilotCapabilities>,
}

#[derive(Deserialize)]
struct RawCopilotCapabilities {
    #[serde(default)]
    supports: Option<RawCopilotSupports>,
}

#[derive(Deserialize)]
struct RawCopilotSupports {
    #[serde(default)]
    vision: Option<bool>,
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    #[serde(default)]
    model: Option<String>,
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Deserialize)]
struct CopilotStreamChunk {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    choices: Vec<CopilotStreamChoice>,
}

#[derive(Deserialize)]
struct CopilotStreamChoice {
    #[serde(default)]
    delta: CopilotDelta,
}

#[derive(Deserialize, Default)]
struct CopilotDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<CopilotStreamToolCallDelta>,
}

#[derive(Deserialize)]
struct CopilotStreamToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<CopilotStreamFunctionDelta>,
}

#[derive(Deserialize)]
struct CopilotStreamFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

struct CopilotState {
    github_token: Option<String>,
    session: Option<CopilotSession>,
}

pub struct CopilotClient {
    client: Client,
    client_id: String,
    secret_store: Arc<dyn SecretStore>,
    state: Mutex<CopilotState>,
}

impl CopilotClient {
    pub fn new(client: Client) -> Self {
        Self::with_secret_store(client, default_secret_store())
    }

    pub fn with_secret_store(client: Client, secret_store: Arc<dyn SecretStore>) -> Self {
        let client_id = std::env::var("GITHUB_COPILOT_CLIENT_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string());

        let saved_token = secret_store
            .load_secret(COPILOT_KEYRING_ACCOUNT)
            .ok()
            .flatten()
            .or_else(|| {
                secret_store
                    .load_secret(ProviderKind::GithubCopilot.key_name())
                    .ok()
                    .flatten()
            })
            .map(|s| s.expose().to_string());

        Self {
            client,
            client_id,
            secret_store,
            state: Mutex::new(CopilotState {
                github_token: saved_token,
                session: None,
            }),
        }
    }

    pub fn set_direct_token(&self, token: &str) -> Result<(), String> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err("Token cannot be empty".to_string());
        }
        self.secret_store.save_secret(
            ProviderKind::GithubCopilot.key_name(),
            &RedactedSecret::new(trimmed),
        )?;
        let mut st = self
            .state
            .lock()
            .map_err(|_| "Copilot auth lock poisoned".to_string())?;
        st.github_token = Some(trimmed.to_string());
        st.session = None;
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        if self
            .state
            .lock()
            .map(|s| s.github_token.is_some())
            .unwrap_or(false)
        {
            return true;
        }
        self.secret_store
            .load_secret(ProviderKind::GithubCopilot.key_name())
            .ok()
            .flatten()
            .is_some()
    }

    pub fn cached_plan(&self) -> Option<String> {
        self.state
            .lock()
            .ok()
            .and_then(|s| s.session.as_ref().map(|sess| sess.plan.clone()))
    }

    pub async fn start_device_flow(&self) -> Result<DeviceCodeResponse, String> {
        let resp = self
            .client
            .post(DEVICE_CODE_URL)
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .json(&json!({
                "client_id": self.client_id,
                "scope": "read:user"
            }))
            .send()
            .await
            .map_err(|e| format!("Device code request failed: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(format!("GitHub device code error (HTTP {status}): {body}"));
        }

        let flow = resp
            .json::<DeviceCodeResponse>()
            .await
            .map_err(|e| format!("Invalid device code response: {e}"))?;
        validate_device_verification_uri(&flow.verification_uri)?;
        Ok(flow)
    }

    pub async fn poll_until_authorized(
        &self,
        device_code: &str,
        initial_interval_secs: u64,
        expires_in_secs: u64,
    ) -> Result<String, String> {
        let mut interval = initial_interval_secs.clamp(5, 60);
        let deadline = now_unix()?.saturating_add(expires_in_secs.clamp(1, 900));

        while now_unix()? < deadline {
            sleep(Duration::from_secs(interval)).await;

            let resp = self
                .client
                .post(ACCESS_TOKEN_URL)
                .header("Accept", "application/json")
                .header("User-Agent", USER_AGENT)
                .json(&json!({
                    "client_id": self.client_id,
                    "device_code": device_code,
                    "grant_type": "urn:ietf:params:oauth:grant-type:device_code"
                }))
                .send()
                .await
                .map_err(|e| format!("OAuth poll request failed: {e}"))?;

            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                return Err(format!("OAuth poll failed (HTTP {status}): {body}"));
            }

            let data = resp
                .json::<AccessTokenPollResponse>()
                .await
                .map_err(|e| format!("Invalid OAuth poll payload: {e}"))?;

            if let Some(gh_token) = data.access_token {
                {
                    let mut st = self
                        .state
                        .lock()
                        .map_err(|_| "Copilot auth state poisoned".to_string())?;
                    st.github_token = Some(gh_token.clone());
                    st.session = None;
                }
                match self.get_valid_session(true).await {
                    Ok(session) => {
                        if let Err(err) = self
                            .secret_store
                            .save_secret(COPILOT_KEYRING_ACCOUNT, &RedactedSecret::new(&gh_token))
                        {
                            self.clear_memory_state();
                            return Err(err);
                        }
                        return Ok(session.plan);
                    }
                    Err(err) => {
                        self.clear_memory_state();
                        return Err(err);
                    }
                }
            }

            match data.error.as_deref() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    interval = data
                        .interval
                        .unwrap_or_else(|| interval.saturating_add(5))
                        .max(interval.saturating_add(5))
                        .min(300);
                }
                Some("expired_token") => return Err("Device code expired. Start again.".into()),
                Some("access_denied") => return Err("GitHub sign-in was cancelled.".into()),
                Some(other) => return Err(format!("GitHub OAuth error: {other}")),
                None => return Err("Unexpected empty OAuth response.".into()),
            }
        }

        Err("Timed out waiting for GitHub authorization.".into())
    }

    pub fn logout(&self) -> Result<(), String> {
        let r1 = self.secret_store.delete_secret(COPILOT_KEYRING_ACCOUNT);
        let r2 = self
            .secret_store
            .delete_secret(ProviderKind::GithubCopilot.key_name());
        self.clear_memory_state();
        r1?;
        r2?;
        Ok(())
    }

    fn clear_memory_state(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.github_token = None;
            st.session = None;
        }
    }

    fn current_github_token(&self) -> Option<String> {
        if let Ok(st) = self.state.lock() {
            if let Some(ref t) = st.github_token {
                return Some(t.clone());
            }
        }
        self.secret_store
            .load_secret(COPILOT_KEYRING_ACCOUNT)
            .ok()
            .flatten()
            .or_else(|| {
                self.secret_store
                    .load_secret(ProviderKind::GithubCopilot.key_name())
                    .ok()
                    .flatten()
            })
            .map(|s| s.expose().to_string())
    }

    pub async fn get_valid_session(&self, force_refresh: bool) -> Result<CopilotSession, String> {
        let gh_token = {
            let st = self
                .state
                .lock()
                .map_err(|_| "Copilot auth lock poisoned".to_string())?;
            let current_time = now_unix()?;
            if !force_refresh {
                if let Some(ref s) = st.session {
                    if s.expires_at > current_time.saturating_add(300) {
                        return Ok(s.clone());
                    }
                }
            }
            st.github_token.clone()
        }
        .or_else(|| self.current_github_token())
        .ok_or_else(|| "Not signed in to GitHub Copilot.".to_string())?;

        let (detected_plan, detected_api) = self.fetch_user_entitlement(&gh_token).await?;

        let resp = self
            .client
            .get(COPILOT_TOKEN_URL)
            .header("Accept", "application/json")
            .header("Authorization", format!("token {gh_token}"))
            .header("Editor-Version", EDITOR_VERSION)
            .header("Editor-Plugin-Version", PLUGIN_VERSION)
            .header("User-Agent", USER_AGENT)
            .send()
            .await
            .map_err(|e| format!("Copilot token exchange failed: {e}"))?;

        let status = resp.status();
        let session = if status.is_success() {
            let data = resp
                .json::<CopilotTokenResponse>()
                .await
                .map_err(|e| format!("Invalid Copilot token JSON: {e}"))?;

            let fallback_expiry = now_unix()?.saturating_add(1500);
            let expires_at = data
                .expires_at
                .or_else(|| parse_exp_from_token(&data.token))
                .unwrap_or(fallback_expiry);

            let token_api = data
                .endpoints
                .and_then(|ep| ep.api)
                .map(|api| validate_api_base_url(&api))
                .transpose()?;
            let api_base_url = token_api.or(detected_api).unwrap_or_else(|| {
                if is_individual_or_free_plan(detected_plan.as_deref()) {
                    DEFAULT_INDIVIDUAL_COPILOT_API.to_string()
                } else {
                    DEFAULT_COPILOT_API.to_string()
                }
            });

            CopilotSession {
                token: data.token,
                api_base_url,
                plan: detected_plan.unwrap_or_else(|| "copilot".to_string()),
                expires_at,
            }
        } else if status.as_u16() == 404 && is_individual_or_free_plan(detected_plan.as_deref()) {
            let api_base_url =
                detected_api.unwrap_or_else(|| DEFAULT_INDIVIDUAL_COPILOT_API.to_string());
            CopilotSession {
                token: gh_token,
                api_base_url,
                plan: detected_plan.unwrap_or_else(|| "individual".to_string()),
                expires_at: now_unix()?.saturating_add(1500),
            }
        } else {
            let body = resp.text().await.unwrap_or_default();
            let gh_secret = RedactedSecret::new(&gh_token);
            return Err(format!(
                "Copilot access denied (HTTP {status}). Verify Copilot is enabled on your GitHub account: {}",
                sanitize_error_text(&body, Some(&gh_secret))
            ));
        };

        if let Ok(mut st) = self.state.lock() {
            st.session = Some(session.clone());
        }
        Ok(session)
    }

    async fn fetch_user_entitlement(
        &self,
        gh_token: &str,
    ) -> Result<(Option<String>, Option<String>), String> {
        let gh_secret = RedactedSecret::new(gh_token);
        let resp = self
            .client
            .get(COPILOT_USER_URL)
            .header("Accept", "application/json")
            .header("Authorization", format!("token {gh_token}"))
            .header("Editor-Version", EDITOR_VERSION)
            .header("Editor-Plugin-Version", PLUGIN_VERSION)
            .header("User-Agent", USER_AGENT)
            .send()
            .await
            .map_err(|e| {
                format!(
                    "Failed to fetch Copilot entitlement: {}",
                    sanitize_error_text(&e.to_string(), Some(&gh_secret))
                )
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(format!(
                "Copilot entitlement lookup failed (HTTP {status}): {}",
                sanitize_error_text(&body, Some(&gh_secret))
            ));
        }

        let user = resp
            .json::<CopilotUserResponse>()
            .await
            .map_err(|e| format!("Invalid Copilot entitlement response: {e}"))?;
        let api_base = user
            .endpoints
            .and_then(|e| e.api)
            .map(|api| validate_api_base_url(&api))
            .transpose()?;
        Ok((user.copilot_plan, api_base))
    }

    pub async fn list_models(&self) -> Result<Vec<ProviderModel>, String> {
        let session = self.get_valid_session(false).await?;
        let url = format!("{}/models", session.api_base_url.trim_end_matches('/'));
        let resp = self
            .with_headers(self.client.get(&url).bearer_auth(&session.token))
            .send()
            .await
            .map_err(|e| format!("Failed to list Copilot models: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let tok_secret = RedactedSecret::new(&session.token);
            return Err(format!(
                "Copilot /models failed (HTTP {status}): {}",
                sanitize_error_text(&body, Some(&tok_secret))
            ));
        }

        let parsed = resp
            .json::<ModelsListResponse>()
            .await
            .map_err(|e| format!("Invalid Copilot /models JSON: {e}"))?;

        let mut models: Vec<ProviderModel> = parsed
            .data
            .into_iter()
            .filter(|m| m.model_picker_enabled.unwrap_or(true))
            .map(|m| {
                let supports_vision = m
                    .capabilities
                    .as_ref()
                    .and_then(|c| c.supports.as_ref())
                    .and_then(|s| s.vision)
                    .unwrap_or(true);
                ProviderModel {
                    name: m.name.unwrap_or_else(|| m.id.clone()),
                    id: m.id,
                    provider: ProviderKind::GithubCopilot,
                    supports_vision,
                    is_free: true,
                    context_length: None,
                }
            })
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }

    pub async fn chat_completions(
        &self,
        model: &str,
        messages: &[Value],
        tools: &[Value],
        temperature: f32,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        self.chat_completions_with_timeout(
            model,
            messages,
            tools,
            temperature,
            Duration::from_secs(12),
        )
        .await
    }

    pub async fn chat_completions_with_timeout(
        &self,
        model: &str,
        messages: &[Value],
        tools: &[Value],
        temperature: f32,
        timeout: Duration,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let mut payload = json!({
            "model": model,
            "temperature": temperature,
            "messages": messages,
        });
        if !tools.is_empty() {
            payload["tools"] = Value::Array(tools.to_vec());
            payload["tool_choice"] = Value::String("auto".to_string());
        }

        let is_vision = sanitize_vision_payload(&mut payload).map_err(|reason| {
            ProviderCallError::RetryNext {
                cooldown_secs: 10,
                reason,
            }
        })?;

        for attempt in 0..2 {
            let session = self
                .get_valid_session(attempt == 1)
                .await
                .map_err(ProviderCallError::AuthError)?;
            let tok_secret = RedactedSecret::new(&session.token);
            let url = format!(
                "{}/chat/completions",
                session.api_base_url.trim_end_matches('/')
            );

            let mut req = self
                .with_headers(self.client.post(&url).bearer_auth(&session.token))
                .timeout(timeout);
            if is_vision {
                req = req.header("Copilot-Vision-Request", "true");
            }

            let resp =
                req.json(&payload)
                    .send()
                    .await
                    .map_err(|e| ProviderCallError::RetryNext {
                        cooldown_secs: 25,
                        reason: format!(
                            "Copilot network error: {}",
                            sanitize_error_text(&e.to_string(), Some(&tok_secret))
                        ),
                    })?;

            let status = resp.status();
            let retry_after = parse_retry_after(&resp);
            if status.as_u16() == 401 && attempt == 0 {
                continue;
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(classify_http_status(
                    ProviderKind::GithubCopilot,
                    model,
                    status.as_u16(),
                    retry_after,
                    &body,
                    Some(&tok_secret),
                ));
            }

            let parsed = resp.json::<ChatCompletionResponse>().await.map_err(|e| {
                ProviderCallError::RetryNext {
                    cooldown_secs: 15,
                    reason: format!("Invalid Copilot completion JSON: {e}"),
                }
            })?;

            let choice =
                parsed
                    .choices
                    .into_iter()
                    .next()
                    .ok_or_else(|| ProviderCallError::RetryNext {
                        cooldown_secs: 15,
                        reason: "Copilot returned zero choices".to_string(),
                    })?;

            return Ok((
                choice.message,
                parsed.model.unwrap_or_else(|| model.to_string()),
            ));
        }

        Err(ProviderCallError::AuthError(
            "Copilot authentication failed after token refresh.".to_string(),
        ))
    }

    pub async fn chat_completions_stream(
        &self,
        model: &str,
        messages: &[Value],
        tools: &[Value],
        temperature: f32,
        timeout: Duration,
        on_chunk: StreamSender,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        let mut payload = json!({
            "model": model,
            "temperature": temperature,
            "messages": messages,
            "stream": true,
        });
        if !tools.is_empty() {
            payload["tools"] = Value::Array(tools.to_vec());
            payload["tool_choice"] = Value::String("auto".to_string());
        }

        let is_vision = sanitize_vision_payload(&mut payload).map_err(|reason| {
            ProviderCallError::RetryNext {
                cooldown_secs: 10,
                reason,
            }
        })?;

        for attempt in 0..2 {
            let session = self
                .get_valid_session(attempt == 1)
                .await
                .map_err(ProviderCallError::AuthError)?;
            let tok_secret = RedactedSecret::new(&session.token);
            let url = format!(
                "{}/chat/completions",
                session.api_base_url.trim_end_matches('/')
            );

            let mut req = self
                .with_headers(self.client.post(&url).bearer_auth(&session.token))
                .timeout(timeout);
            if is_vision {
                req = req.header("Copilot-Vision-Request", "true");
            }

            let resp =
                req.json(&payload)
                    .send()
                    .await
                    .map_err(|e| ProviderCallError::RetryNext {
                        cooldown_secs: 25,
                        reason: format!(
                            "Copilot network error: {}",
                            sanitize_error_text(&e.to_string(), Some(&tok_secret))
                        ),
                    })?;

            let status = resp.status();
            let retry_after = parse_retry_after(&resp);
            if status.as_u16() == 401 && attempt == 0 {
                continue;
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(classify_http_status(
                    ProviderKind::GithubCopilot,
                    model,
                    status.as_u16(),
                    retry_after,
                    &body,
                    Some(&tok_secret),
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
                        reason: format!("Copilot stream error: {e}"),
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
                                provider: ProviderKind::GithubCopilot,
                                model: model_used.clone(),
                                delta_text: None,
                                done: true,
                            });
                            return Ok(());
                        }
                        if let Ok(parsed) = serde_json::from_str::<CopilotStreamChunk>(data) {
                            if let Some(m) = parsed.model.filter(|s| !s.is_empty()) {
                                model_used = m;
                            }
                            if let Some(choice) = parsed.choices.into_iter().next() {
                                if let Some(delta_text) = choice.delta.content {
                                    if !delta_text.is_empty() {
                                        content_buf.push_str(&delta_text);
                                        on_chunk(ProviderStreamChunk {
                                            provider: ProviderKind::GithubCopilot,
                                            model: model_used.clone(),
                                            delta_text: Some(delta_text),
                                            done: false,
                                        });
                                    }
                                }
                                for tc in choice.delta.tool_calls {
                                    let entry = tool_acc.entry(tc.index).or_insert_with(|| {
                                        (String::new(), String::new(), String::new())
                                    });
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
                    provider: ProviderKind::GithubCopilot,
                    model: model_used.clone(),
                    delta_text: None,
                    done: true,
                });
                Ok(())
            };

            tokio::time::timeout(timeout, read_fut)
                .await
                .map_err(|_| ProviderCallError::RetryNext {
                    cooldown_secs: 25,
                    reason: "Copilot stream timeout".to_string(),
                })??;

            let tool_calls = tool_acc
                .into_iter()
                .map(|(idx, (id, name, arguments))| ChatToolCall {
                    id: if id.is_empty() {
                        format!("copilot_stream_{idx}")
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

            return Ok((
                ChatMessage {
                    content,
                    tool_calls,
                },
                model_used,
            ));
        }

        Err(ProviderCallError::AuthError(
            "Copilot authentication failed after token refresh.".to_string(),
        ))
    }

    fn with_headers(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("Copilot-Integration-Id", "vscode-chat")
            .header("Editor-Version", EDITOR_VERSION)
            .header("Editor-Plugin-Version", PLUGIN_VERSION)
            .header("User-Agent", USER_AGENT)
            .header("openai-intent", "conversation-panel")
            .header("x-github-api-version", COPILOT_API_VERSION)
    }
}

pub fn is_custom_proxy_url(base_url: &str) -> bool {
    let clean = base_url.trim().trim_end_matches('/');
    !clean.is_empty() && !clean.eq_ignore_ascii_case(DEFAULT_COPILOT_API)
}

#[async_trait]
impl ProviderTrait for CopilotClient {
    fn kind(&self) -> ProviderKind {
        ProviderKind::GithubCopilot
    }

    fn supports_vision(&self) -> bool {
        true
    }

    async fn health_check(&self, ctx: &ProviderContext) -> ProviderHealth {
        let checked_at_ms = now_unix_ms();
        if is_custom_proxy_url(&ctx.base_url) {
            let url = format!("{}/models", ctx.clean_base_url());
            let started = Instant::now();
            let mut req = ctx
                .client
                .get(&url)
                .timeout(ctx.timeout.min(Duration::from_secs(6)));
            let token = ctx
                .api_key
                .clone()
                .or_else(|| self.current_github_token().map(RedactedSecret::new));
            if let Some(ref tok) = token {
                req = req.bearer_auth(tok.expose());
            }
            return match req.send().await {
                Ok(resp) => {
                    let latency_ms = started.elapsed().as_millis() as u64;
                    let status = resp.status();
                    if status.is_success() {
                        ProviderHealth {
                            id: ProviderKind::GithubCopilot,
                            status: HealthStatus::Green,
                            latency_ms: Some(latency_ms),
                            message: Some(format!("Copilot proxy connected ({latency_ms} ms)")),
                            checked_at_ms,
                        }
                    } else {
                        let health_status = if matches!(status.as_u16(), 401 | 403) {
                            HealthStatus::Red
                        } else {
                            HealthStatus::Yellow
                        };
                        ProviderHealth {
                            id: ProviderKind::GithubCopilot,
                            status: health_status,
                            latency_ms: Some(latency_ms),
                            message: Some(format!("Copilot proxy HTTP {status}")),
                            checked_at_ms,
                        }
                    }
                }
                Err(e) => ProviderHealth {
                    id: ProviderKind::GithubCopilot,
                    status: HealthStatus::Red,
                    latency_ms: None,
                    message: Some(format!("Copilot proxy unreachable: {e}")),
                    checked_at_ms,
                },
            };
        }

        let started = Instant::now();
        match self.get_valid_session(false).await {
            Ok(session) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                ProviderHealth {
                    id: ProviderKind::GithubCopilot,
                    status: HealthStatus::Green,
                    latency_ms: Some(latency_ms),
                    message: Some(format!(
                        "GitHub Copilot ({}, {latency_ms} ms)",
                        session.plan
                    )),
                    checked_at_ms,
                }
            }
            Err(err) => ProviderHealth {
                id: ProviderKind::GithubCopilot,
                status: HealthStatus::Red,
                latency_ms: None,
                message: Some(err),
                checked_at_ms,
            },
        }
    }

    async fn list_models(&self, ctx: &ProviderContext) -> Result<Vec<ProviderModel>, String> {
        if is_custom_proxy_url(&ctx.base_url) {
            let url = format!("{}/models", ctx.clean_base_url());
            let token = ctx
                .api_key
                .clone()
                .or_else(|| self.current_github_token().map(RedactedSecret::new));
            return list_models_endpoint(
                ctx,
                ProviderKind::GithubCopilot,
                &url,
                token.as_ref(),
                &[],
            )
            .await;
        }
        CopilotClient::list_models(self).await
    }

    async fn chat_completion(
        &self,
        ctx: &ProviderContext,
        model: &str,
        request: &ChatRequest,
    ) -> Result<(ChatMessage, String), ProviderCallError> {
        if is_custom_proxy_url(&ctx.base_url) {
            let url = format!("{}/chat/completions", ctx.clean_base_url());
            let token = ctx
                .api_key
                .clone()
                .or_else(|| self.current_github_token().map(RedactedSecret::new));
            let extra: &[(&str, &str)] = if request.is_vision {
                &[("Copilot-Vision-Request", "true")]
            } else {
                &[]
            };
            return openai_chat_completions(
                ctx,
                ProviderKind::GithubCopilot,
                &url,
                token.as_ref(),
                model,
                request,
                extra,
            )
            .await;
        }

        self.chat_completions_with_timeout(
            model,
            &request.messages,
            &request.tools,
            request.temperature,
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
        if is_custom_proxy_url(&ctx.base_url) {
            let url = format!("{}/chat/completions", ctx.clean_base_url());
            let token = ctx
                .api_key
                .clone()
                .or_else(|| self.current_github_token().map(RedactedSecret::new));
            let extra: &[(&str, &str)] = if request.is_vision {
                &[("Copilot-Vision-Request", "true")]
            } else {
                &[]
            };
            return openai_chat_completions_stream(
                ctx,
                ProviderKind::GithubCopilot,
                &url,
                token.as_ref(),
                model,
                request,
                extra,
                on_chunk,
            )
            .await;
        }

        self.chat_completions_stream(
            model,
            &request.messages,
            &request.tools,
            request.temperature,
            ctx.timeout,
            on_chunk,
        )
        .await
    }
}

pub fn sanitize_vision_payload(payload: &mut Value) -> Result<bool, String> {
    let Some(messages) = payload.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    let mut has_image = false;
    for msg in messages {
        let Some(parts) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("image_url") {
                continue;
            }
            has_image = true;
            let url = part
                .get("image_url")
                .and_then(|img| img.get("url"))
                .and_then(Value::as_str)
                .ok_or_else(|| "Copilot image item missing URL".to_string())?;
            let normalized = normalize_image_data_url(url)?;
            part["image_url"]["url"] = Value::String(normalized);
        }
    }
    Ok(has_image)
}

fn normalize_image_data_url(image_url: &str) -> Result<String, String> {
    let trimmed = image_url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Ok(trimmed.to_string());
    }
    let encoded = if let Some(data_uri) = trimmed.strip_prefix("data:") {
        let (meta, body) = data_uri
            .split_once(',')
            .ok_or_else(|| "Malformed image data URI".to_string())?;
        if !meta.split(';').any(|p| p.eq_ignore_ascii_case("base64")) {
            return Err("Image data URI must be base64-encoded".to_string());
        }
        body
    } else {
        trimmed
    };
    let clean: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(&clean)
        .map_err(|e| format!("Invalid image base64: {e}"))?;
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return Err("Unsupported image format; expected PNG, JPEG, GIF, or WebP".to_string());
    };
    Ok(format!("data:{mime};base64,{clean}"))
}

fn now_unix() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|e| format!("System clock error: {e}"))
}

fn parse_exp_from_token(token: &str) -> Option<u64> {
    token.split(';').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k.trim() == "exp" {
            v.trim().parse::<u64>().ok()
        } else {
            None
        }
    })
}

fn is_individual_or_free_plan(plan: Option<&str>) -> bool {
    plan.is_some_and(|p| {
        matches!(
            p.trim().to_ascii_lowercase().as_str(),
            "individual" | "individual_pro" | "free" | "free_limited_copilot"
        )
    })
}

fn validate_api_base_url(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw).map_err(|e| format!("Invalid Copilot API URL: {e}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| "Copilot API URL missing host".to_string())?
        .to_ascii_lowercase();
    if url.scheme() != "https"
        || (host != "githubcopilot.com" && !host.ends_with(".githubcopilot.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("Refusing untrusted Copilot API endpoint: {raw}"));
    }
    Ok(format!("https://{host}"))
}

fn validate_device_verification_uri(raw: &str) -> Result<(), String> {
    let url = Url::parse(raw).map_err(|e| format!("Invalid verification URI: {e}"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.path() != "/login/device"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("Refusing untrusted verification URI: {raw}"));
    }
    Ok(())
}
