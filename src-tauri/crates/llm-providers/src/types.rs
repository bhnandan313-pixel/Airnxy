use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OllamaLocal,
    GithubCopilot,
    Openrouter,
    Gemini,
    Anthropic,
    OpencodeZen,
    OpencodeLocal,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 7] = [
        ProviderKind::OllamaLocal,
        ProviderKind::GithubCopilot,
        ProviderKind::OpencodeLocal,
        ProviderKind::OpencodeZen,
        ProviderKind::Gemini,
        ProviderKind::Anthropic,
        ProviderKind::Openrouter,
    ];

    pub fn key_name(self) -> &'static str {
        match self {
            Self::OllamaLocal => "ollama_local",
            Self::GithubCopilot => "github_copilot",
            Self::Openrouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Anthropic => "anthropic",
            Self::OpencodeZen => "opencode_zen",
            Self::OpencodeLocal => "opencode_local",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::OllamaLocal => "Ollama (Local GPU)",
            Self::GithubCopilot => "GitHub Copilot",
            Self::Openrouter => "OpenRouter",
            Self::Gemini => "Google Gemini (API / Ultra Credits)",
            Self::Anthropic => "Anthropic Claude",
            Self::OpencodeZen => "OpenCode Zen",
            Self::OpencodeLocal => "OpenCode Local (Ultra / BYOK)",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::OllamaLocal => "http://127.0.0.1:11434",
            Self::GithubCopilot => "https://api.githubcopilot.com",
            Self::Openrouter => "https://openrouter.ai/api/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpencodeZen => "https://opencode.ai/zen/v1",
            Self::OpencodeLocal => "http://127.0.0.1:4096",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::OllamaLocal => "qwen3.5:4b",
            Self::GithubCopilot => "gpt-4o",
            Self::Openrouter => "openrouter/free",
            Self::Gemini => "gemini-2.5-flash",
            Self::Anthropic => "claude-sonnet-4-20250514",
            Self::OpencodeZen => "gemini-3-flash",
            Self::OpencodeLocal => "google/gemini-2.5-pro",
        }
    }

    pub fn default_vision_model(self) -> &'static str {
        match self {
            Self::OllamaLocal => "qwen3.5:4b",
            Self::GithubCopilot => "gpt-4o",
            Self::Openrouter => "google/gemini-2.5-flash",
            Self::Gemini => "gemini-2.5-flash",
            Self::Anthropic => "claude-sonnet-4-20250514",
            Self::OpencodeZen => "gemini-3-flash",
            Self::OpencodeLocal => "google/gemini-2.5-pro",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: ProviderKind,
    pub label: String,
    pub enabled: bool,
    pub priority: usize,
    pub selected_model: String,
    pub vision_model: String,
    pub base_url: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl ProviderConfig {
    pub fn default_for(kind: ProviderKind, priority: usize) -> Self {
        let base_url = if kind == ProviderKind::OllamaLocal {
            std::env::var("AIRNXY_OLLAMA_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().trim_end_matches('/').to_string())
                .unwrap_or_else(|| kind.default_base_url().to_string())
        } else {
            kind.default_base_url().to_string()
        };
        let default_ollama_model = std::env::var("AIRNXY_OLLAMA_VISION_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty());

        Self {
            id: kind,
            label: kind.display_label().to_string(),
            enabled: matches!(
                kind,
                ProviderKind::OllamaLocal | ProviderKind::GithubCopilot | ProviderKind::Openrouter
            ),
            priority,
            selected_model: if kind == ProviderKind::OllamaLocal {
                default_ollama_model
                    .clone()
                    .unwrap_or_else(|| kind.default_model().to_string())
            } else {
                kind.default_model().to_string()
            },
            vision_model: if kind == ProviderKind::OllamaLocal {
                default_ollama_model.unwrap_or_else(|| kind.default_vision_model().to_string())
            } else {
                kind.default_vision_model().to_string()
            },
            base_url,
            username: if kind == ProviderKind::OpencodeLocal {
                Some("opencode".to_string())
            } else {
                None
            },
            has_secret: false,
            connected: false,
            plan: None,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderUpdateInput {
    pub id: ProviderKind,
    pub enabled: Option<bool>,
    pub priority: Option<usize>,
    pub selected_model: Option<String>,
    pub vision_model: Option<String>,
    pub base_url: Option<String>,
    pub username: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderModel {
    pub id: String,
    pub name: String,
    pub provider: ProviderKind,
    pub supports_vision: bool,
    pub is_free: bool,
    pub context_length: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvidersSnapshot {
    pub providers: Vec<ProviderConfig>,
    pub allow_paid_fallback: bool,
    pub auto_failover: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OllamaStatusSnapshot {
    pub enabled: bool,
    pub connected: bool,
    pub base_url: String,
    pub selected_model: String,
    pub vision_model: String,
    pub model_installed: bool,
    pub loaded_in_vram: bool,
    pub vram_bytes: Option<u64>,
    pub installed_models: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatToolCall {
    pub id: String,
    #[serde(rename = "type", default = "default_function_kind")]
    pub kind: String,
    pub function: ChatFunctionCall,
}

fn default_function_kind() -> String {
    "function".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub content: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ChatToolCall>,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub messages: Vec<Value>,
    pub tools: Vec<Value>,
    pub temperature: f32,
    pub is_vision: bool,
    pub prefer_precision_model: bool,
}

#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub message: ChatMessage,
    pub provider_used: ProviderKind,
    pub model_used: String,
    pub fallback_notice: Option<String>,
}

#[derive(Debug)]
pub enum ProviderCallError {
    /// Temporarily bench this provider/model and try the next candidate.
    RetryNext { cooldown_secs: u64, reason: String },
    /// Credits exhausted (402) — skip paid models on this provider.
    CreditsExhausted(String),
    /// Invalid or missing credentials (401/403).
    AuthError(String),
}

impl ProviderCallError {
    pub fn reason(&self) -> &str {
        match self {
            Self::RetryNext { reason, .. }
            | Self::CreditsExhausted(reason)
            | Self::AuthError(reason) => reason,
        }
    }
}
