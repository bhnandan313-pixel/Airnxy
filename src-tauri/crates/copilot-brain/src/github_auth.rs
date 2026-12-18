use base64::{engine::general_purpose::STANDARD, Engine as _};
use keyring::Entry;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::sleep;

const KEYRING_SERVICE: &str = "airnxy.github.copilot";
const KEYRING_TOKEN_USER: &str = "oauth_token";
const KEYRING_MODEL_USER: &str = "selected_model";

const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const COPILOT_USER_URL: &str = "https://api.github.com/copilot_internal/user";
const COPILOT_TOKEN_URL: &str = "https://api.github.com/copilot_internal/v2/token";
const DEFAULT_COPILOT_API: &str = "https://api.githubcopilot.com";
const DEFAULT_INDIVIDUAL_COPILOT_API: &str = "https://api.individual.githubcopilot.com";

// Public Copilot OAuth Device Flow client ID used across VS Code / Copilot CLI
const DEFAULT_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";

const EDITOR_VERSION: &str = "vscode/1.104.1";
const PLUGIN_VERSION: &str = "copilot-chat/0.26.7";
const USER_AGENT: &str = "GitHubCopilotChat/0.26.7";
const COPILOT_API_VERSION: &str = "2025-04-01";
const DEFAULT_MODEL: &str = "gpt-4o";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopilotModel {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub model_picker_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CopilotStatus {
    pub connected: bool,
    pub plan: Option<String>,
    pub selected_model: String,
    pub api_base_url: Option<String>,
}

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
    data: Vec<CopilotModel>,
}

struct AuthState {
    github_token: Option<String>,
    session: Option<CopilotSession>,
    selected_model: String,
}

pub struct GitHubCopilotAuth {
    client: Client,
    client_id: String,
    state: Mutex<AuthState>,
}

impl GitHubCopilotAuth {
    /// Initializes auth state and restores any saved token/model from OS Credential Manager.
    pub fn from_env() -> Result<Self, String> {
        let client_id = std::env::var("GITHUB_COPILOT_CLIENT_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_string());

        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| format!("Failed to build Copilot HTTP client: {e}"))?;

        let saved_token = load_keyring_secret(KEYRING_TOKEN_USER)?;
        let saved_model = load_keyring_secret(KEYRING_MODEL_USER)?
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());

        Ok(Self {
            client,
            client_id,
            state: Mutex::new(AuthState {
                github_token: saved_token,
                session: None,
                selected_model: saved_model,
            }),
        })
    }

    pub fn status(&self) -> Result<CopilotStatus, String> {
        let st = self
            .state
            .lock()
            .map_err(|_| "GitHub Copilot auth state poisoned".to_string())?;
        Ok(CopilotStatus {
            connected: st.github_token.is_some(),
            plan: st.session.as_ref().map(|s| s.plan.clone()),
            selected_model: st.selected_model.clone(),
            api_base_url: st.session.as_ref().map(|s| s.api_base_url.clone()),
        })
    }

    pub fn is_connected(&self) -> Result<bool, String> {
        self.state
            .lock()
            .map(|st| st.github_token.is_some())
            .map_err(|_| "GitHub Copilot auth state poisoned".to_string())
    }

    pub fn selected_model(&self) -> Result<String, String> {
        self.state
            .lock()
            .map(|st| st.selected_model.clone())
            .map_err(|_| "GitHub Copilot auth state poisoned".to_string())
    }

    pub fn set_selected_model(&self, model_id: String) -> Result<(), String> {
        let trimmed = model_id.trim().to_string();
        if trimmed.is_empty() {
            return Err("Model ID cannot be empty.".into());
        }
        let mut st = self
            .state
            .lock()
            .map_err(|_| "GitHub Copilot auth state poisoned".to_string())?;
        save_keyring_secret(KEYRING_MODEL_USER, &trimmed)?;
        st.selected_model = trimmed;
        Ok(())
    }

    /// Step 1: Request device_code and short user_code (XXXX-XXXX).
    pub async fn start_device_flow(&self) -> Result<DeviceCodeResponse, String> {
        let resp = self
            .client
            .post(DEVICE_CODE_URL)
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .json(&serde_json::json!({
                "client_id": self.client_id,
                "scope": "read:user"
            }))
            .send()
            .await
            .map_err(|e| format!("Device code request failed: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.map_err(|e| {
                format!("Failed reading GitHub device-code error (HTTP {status}): {e}")
            })?;
            return Err(format!("GitHub device code error: {body}"));
        }

        let flow = resp
            .json::<DeviceCodeResponse>()
            .await
            .map_err(|e| format!("Invalid device code response: {e}"))?;
        validate_device_verification_uri(&flow.verification_uri)?;
        Ok(flow)
    }

    /// Step 2: Poll GitHub until the user approves the code in their browser.
    pub async fn poll_until_authorized(
        &self,
        device_code: &str,
        initial_interval_secs: u64,
        expires_in_secs: u64,
    ) -> Result<CopilotStatus, String> {
        let mut interval = initial_interval_secs.clamp(5, 60);
        let deadline = now_unix()?.saturating_add(expires_in_secs.clamp(1, 900));

        while now_unix()? < deadline {
            sleep(Duration::from_secs(interval)).await;

            let resp = self
                .client
                .post(ACCESS_TOKEN_URL)
                .header("Accept", "application/json")
                .header("User-Agent", USER_AGENT)
                .json(&serde_json::json!({
                    "client_id": self.client_id,
                    "device_code": device_code,
                    "grant_type": "urn:ietf:params:oauth:grant-type:device_code"
                }))
                .send()
                .await
                .map_err(|e| format!("OAuth poll request failed: {e}"))?;

            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp
                    .text()
                    .await
                    .map_err(|e| format!("Failed reading OAuth poll error (HTTP {status}): {e}"))?;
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
                        .map_err(|_| "GitHub Copilot auth state poisoned".to_string())?;
                    st.github_token = Some(gh_token.clone());
                    st.session = None;
                }
                if let Err(error) = self.get_valid_session(true).await {
                    return match self.clear_cached_auth_state() {
                        Ok(()) => Err(error),
                        Err(cleanup_error) => Err(format!(
                            "{error}; failed to clear temporary auth state: {cleanup_error}"
                        )),
                    };
                }
                if let Err(error) = save_keyring_secret(KEYRING_TOKEN_USER, &gh_token) {
                    return match self.clear_cached_auth_state() {
                        Ok(()) => Err(error),
                        Err(cleanup_error) => Err(format!(
                            "{error}; failed to clear temporary auth state: {cleanup_error}"
                        )),
                    };
                }
                return self.status();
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

    fn clear_cached_auth_state(&self) -> Result<(), String> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| "GitHub Copilot auth state poisoned".to_string())?;
        st.github_token = None;
        st.session = None;
        Ok(())
    }

    /// Step 3: Resolve plan & API endpoint, exchanging for a ~30-min Copilot token when supported.
    pub async fn get_valid_session(&self, force_refresh: bool) -> Result<CopilotSession, String> {
        let gh_token = {
            let st = self.state.lock().map_err(|_| "Auth lock poisoned")?;
            let current_time = now_unix()?;
            if !force_refresh {
                if let Some(ref s) = st.session {
                    if s.expires_at > current_time.saturating_add(300) {
                        return Ok(s.clone());
                    }
                }
            }
            st.github_token
                .clone()
                .ok_or_else(|| "Not signed in to GitHub Copilot.".to_string())?
        };

        let (detected_plan, detected_api) = self.fetch_user_entitlement(&gh_token).await?;

        // 3b. Attempt short-lived Copilot session token exchange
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
                if is_individual_plan(detected_plan.as_deref()) {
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
        } else if status.as_u16() == 404 {
            if !is_individual_plan(detected_plan.as_deref()) {
                return Err(format!(
                    "Copilot token endpoint returned HTTP 404 for a non-individual or unknown plan ({:?}).",
                    detected_plan
                ));
            }
            let api_base_url =
                detected_api.unwrap_or_else(|| DEFAULT_INDIVIDUAL_COPILOT_API.to_string());
            CopilotSession {
                token: gh_token,
                api_base_url,
                plan: detected_plan.unwrap_or_else(|| "individual".to_string()),
                expires_at: now_unix()?.saturating_add(1500),
            }
        } else {
            let body = resp
                .text()
                .await
                .map_err(|e| format!("Failed reading Copilot token error (HTTP {status}): {e}"))?;
            return Err(format!(
                "Copilot access denied (HTTP {status}). Check that your GitHub account has Copilot enabled: {body}"
            ));
        };

        let mut st = self.state.lock().map_err(|_| "Auth lock poisoned")?;
        st.session = Some(session.clone());
        Ok(session)
    }

    async fn fetch_user_entitlement(
        &self,
        gh_token: &str,
    ) -> Result<(Option<String>, Option<String>), String> {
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
            .map_err(|e| format!("Failed to fetch Copilot user entitlement: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.map_err(|e| {
                format!("Failed reading Copilot entitlement error (HTTP {status}): {e}")
            })?;
            return Err(format!(
                "Copilot entitlement lookup failed (HTTP {status}): {body}"
            ));
        }

        let user = resp
            .json::<CopilotUserResponse>()
            .await
            .map_err(|e| format!("Invalid Copilot entitlement response: {e}"))?;
        let api_base = user
            .endpoints
            .and_then(|endpoint| endpoint.api)
            .map(|api| validate_api_base_url(&api))
            .transpose()?;
        Ok((user.copilot_plan, api_base))
    }

    /// Step 4: Dynamically list all chat models available on the signed-in account.
    pub async fn list_models(&self) -> Result<Vec<CopilotModel>, String> {
        let session = self.get_valid_session(false).await?;
        let url = format!("{}/models", session.api_base_url.trim_end_matches('/'));

        let resp = self
            .with_copilot_headers(self.client.get(&url).bearer_auth(&session.token))
            .send()
            .await
            .map_err(|e| format!("Failed to list Copilot models: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.map_err(|e| {
                format!("Failed reading Copilot /models error (HTTP {status}): {e}")
            })?;
            return Err(format!("Copilot /models failed (HTTP {status}): {body}"));
        }

        let parsed = resp
            .json::<ModelsListResponse>()
            .await
            .map_err(|e| format!("Invalid /models JSON: {e}"))?;

        // Keep picker-enabled models first (or all models if flag isn't present)
        let mut models: Vec<CopilotModel> = parsed
            .data
            .into_iter()
            .filter(|m| m.model_picker_enabled.unwrap_or(true))
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }

    /// Step 5: OpenAI-compatible Chat Completions call with automatic 1-time 401 refresh retry.
    pub async fn chat_completions(&self, mut payload: Value) -> Result<Value, String> {
        if payload.get("model").is_none() {
            payload["model"] = Value::String(self.selected_model()?);
        }
        let is_vision_request = sanitize_vision_payload(&mut payload)?;

        for attempt in 0..2 {
            let session = self.get_valid_session(attempt == 1).await?;
            let url = format!(
                "{}/chat/completions",
                session.api_base_url.trim_end_matches('/')
            );

            let mut request =
                self.with_copilot_headers(self.client.post(&url).bearer_auth(&session.token));
            if is_vision_request {
                request = request.header("Copilot-Vision-Request", "true");
            }
            let resp = request
                .json(&payload)
                .send()
                .await
                .map_err(|e| format!("Copilot chat request failed: {e}"))?;

            let status = resp.status();
            if status.as_u16() == 401 && attempt == 0 {
                continue; // Force refresh session token and retry once
            }

            if !status.is_success() {
                let body = resp.text().await.map_err(|e| {
                    format!("Failed reading Copilot API error (HTTP {status}): {e}")
                })?;
                return Err(format!("Copilot API error (HTTP {status}): {body}"));
            }

            return resp
                .json::<Value>()
                .await
                .map_err(|e| format!("Invalid Copilot chat JSON: {e}"));
        }

        Err("Copilot authentication failed after token refresh.".into())
    }

    pub fn logout(&self) -> Result<(), String> {
        let mut st = self
            .state
            .lock()
            .map_err(|_| "GitHub Copilot auth state poisoned".to_string())?;
        delete_keyring_secret(KEYRING_TOKEN_USER)?;
        st.github_token = None;
        st.session = None;
        Ok(())
    }

    fn with_copilot_headers(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("Copilot-Integration-Id", "vscode-chat")
            .header("Editor-Version", EDITOR_VERSION)
            .header("Editor-Plugin-Version", PLUGIN_VERSION)
            .header("User-Agent", USER_AGENT)
            .header("openai-intent", "conversation-panel")
            .header("x-github-api-version", COPILOT_API_VERSION)
    }
}

fn sanitize_vision_payload(payload: &mut Value) -> Result<bool, String> {
    let Some(messages) = payload.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(false);
    };

    let mut has_image = false;
    for message in messages {
        let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(Value::as_str) != Some("image_url") {
                continue;
            }
            has_image = true;
            let url = part
                .get_mut("image_url")
                .and_then(|image| image.get_mut("url"))
                .and_then(|url| url.as_str().map(str::to_owned))
                .ok_or_else(|| "Copilot image item is missing its image URL.".to_string())?;
            let normalized_url = normalize_copilot_image_url(&url)?;
            part["image_url"]["url"] = Value::String(normalized_url);
        }
    }

    Ok(has_image)
}

fn normalize_copilot_image_url(image_url: &str) -> Result<String, String> {
    let trimmed = image_url.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return Ok(trimmed.to_string());
    }

    let encoded = if let Some(data_uri) = trimmed.strip_prefix("data:") {
        let (metadata, encoded) = data_uri.split_once(',').ok_or_else(|| {
            "Copilot image data URI is malformed: expected a base64 payload.".to_string()
        })?;
        if !metadata
            .split(';')
            .any(|parameter| parameter.eq_ignore_ascii_case("base64"))
        {
            return Err("Copilot image data URI must use base64 encoding.".to_string());
        }
        encoded
    } else {
        trimmed
    };

    let clean_base64: String = encoded
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let image_bytes = STANDARD
        .decode(&clean_base64)
        .map_err(|error| format!("Invalid Copilot image base64 data: {error}"))?;
    let mime = if image_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if image_bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else {
        return Err(
            "Unsupported Copilot image format; encode screenshots as PNG or JPEG.".to_string(),
        );
    };

    Ok(format!("data:{mime};base64,{clean_base64}"))
}

fn save_keyring_secret(account: &str, value: &str) -> Result<(), String> {
    Entry::new(KEYRING_SERVICE, account)
        .and_then(|e| e.set_password(value))
        .map_err(|e| format!("Keyring save error: {e}"))
}

fn load_keyring_secret(account: &str) -> Result<Option<String>, String> {
    let entry =
        Entry::new(KEYRING_SERVICE, account).map_err(|e| format!("Keyring entry error: {e}"))?;
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("Keyring load error: {error}")),
    }
}

fn delete_keyring_secret(account: &str) -> Result<(), String> {
    let entry =
        Entry::new(KEYRING_SERVICE, account).map_err(|e| format!("Keyring entry error: {e}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!("Keyring delete error: {error}")),
    }
}

fn now_unix() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|e| format!("System clock is before Unix epoch: {e}"))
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

fn is_individual_plan(plan: Option<&str>) -> bool {
    plan.is_some_and(|plan| {
        matches!(
            plan.trim().to_ascii_lowercase().as_str(),
            "individual" | "individual_pro"
        )
    })
}

fn validate_api_base_url(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw)
        .map_err(|e| format!("Invalid Copilot API endpoint returned by GitHub: {e}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| "Copilot API endpoint has no host".to_string())?
        .to_ascii_lowercase();

    if url.scheme() != "https"
        || (host != "githubcopilot.com" && !host.ends_with(".githubcopilot.com"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|port| port != 443)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("Refusing untrusted Copilot API endpoint: {raw}"));
    }

    Ok(format!("https://{host}"))
}

fn validate_device_verification_uri(raw: &str) -> Result<(), String> {
    let url =
        Url::parse(raw).map_err(|e| format!("Invalid GitHub device verification URI: {e}"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.path() != "/login/device"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|port| port != 443)
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("Refusing untrusted device verification URI: {raw}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        is_individual_plan, sanitize_vision_payload, validate_api_base_url,
        validate_device_verification_uri,
    };
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use serde_json::json;

    #[test]
    fn copilot_api_endpoint_must_be_https_and_under_githubcopilot() {
        assert_eq!(
            validate_api_base_url("https://api.individual.githubcopilot.com").unwrap(),
            "https://api.individual.githubcopilot.com"
        );
        for endpoint in [
            "http://api.githubcopilot.com",
            "https://githubcopilot.com.attacker.example",
            "https://user@api.githubcopilot.com",
            "https://api.githubcopilot.com/chat/completions",
        ] {
            assert!(validate_api_base_url(endpoint).is_err(), "{endpoint}");
        }
    }

    #[test]
    fn device_verification_uri_is_limited_to_github_device_login() {
        assert!(validate_device_verification_uri("https://github.com/login/device").is_ok());
        assert!(validate_device_verification_uri("https://attacker.example/login/device").is_err());
        assert!(
            validate_device_verification_uri("https://github.com.evil.example/login/device")
                .is_err()
        );
    }

    #[test]
    fn raw_github_token_fallback_requires_an_individual_plan() {
        assert!(is_individual_plan(Some("individual")));
        assert!(is_individual_plan(Some("individual_pro")));
        assert!(!is_individual_plan(Some("business")));
        assert!(!is_individual_plan(Some("free")));
        assert!(!is_individual_plan(None));
    }

    #[test]
    fn vision_payload_normalizes_data_uri_from_image_signature() {
        let encoded = STANDARD.encode(b"\x89PNG\r\n\x1a\nimage-data");
        let url = format!("data:image/jpg;base64,{}\n{}", &encoded[..8], &encoded[8..]);
        let mut payload = json!({
            "messages": [{
                "role": "user",
                "content": [{"type": "image_url", "image_url": {"url": url}}]
            }]
        });

        assert!(sanitize_vision_payload(&mut payload).unwrap());
        assert_eq!(
            payload["messages"][0]["content"][0]["image_url"]["url"],
            format!("data:image/png;base64,{encoded}")
        );
    }

    #[test]
    fn vision_payload_accepts_raw_base64_but_rejects_unsupported_or_malformed_images() {
        let jpeg = STANDARD.encode(b"\xff\xd8\xffimage-data");
        let mut payload = json!({
            "messages": [{
                "content": [{"type": "image_url", "image_url": {"url": jpeg}}]
            }]
        });
        assert!(sanitize_vision_payload(&mut payload).unwrap());
        assert!(payload["messages"][0]["content"][0]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));

        let mut unsupported = json!({
            "messages": [{
                "content": [{"type": "image_url", "image_url": {"url": "data:image/bmp;base64,YWJj"}}]
            }]
        });
        assert!(sanitize_vision_payload(&mut unsupported).is_err());

        let mut malformed = json!({
            "messages": [{
                "content": [{"type": "image_url", "image_url": {"url": "data:image/png;base64"}}]
            }]
        });
        assert!(sanitize_vision_payload(&mut malformed).is_err());
    }
}
