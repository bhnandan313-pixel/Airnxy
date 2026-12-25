use crate::types::{ProviderConfig, ProviderKind};
use keyring::Entry;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const KEYRING_SERVICE: &str = "airnxy.llm.providers";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedProvidersFile {
    pub providers: Vec<ProviderConfig>,
    pub allow_paid_fallback: bool,
    pub auto_failover: bool,
}

impl Default for PersistedProvidersFile {
    fn default() -> Self {
        let providers = ProviderKind::ALL
            .iter()
            .enumerate()
            .map(|(idx, &kind)| ProviderConfig::default_for(kind, idx))
            .collect();
        Self {
            providers,
            allow_paid_fallback: true,
            auto_failover: true,
        }
    }
}

pub fn config_file_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("airnxy").join("providers.json")
}

pub fn load_config_file() -> PersistedProvidersFile {
    let path = config_file_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return PersistedProvidersFile::default();
    };
    let mut parsed: PersistedProvidersFile = match serde_json::from_str(&raw) {
        Ok(cfg) => cfg,
        Err(_) => return PersistedProvidersFile::default(),
    };

    // Ensure any newly introduced ProviderKind exists in saved configs.
    for (idx, &kind) in ProviderKind::ALL.iter().enumerate() {
        if !parsed.providers.iter().any(|p| p.id == kind) {
            parsed.providers.push(ProviderConfig::default_for(
                kind,
                parsed.providers.len().max(idx),
            ));
        }
    }
    parsed.providers.sort_by_key(|p| p.priority);
    parsed
}

pub fn save_config_file(data: &PersistedProvidersFile) -> Result<(), String> {
    let path = config_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create Airnxy config directory: {e}"))?;
    }
    let serialized = serde_json::to_string_pretty(data)
        .map_err(|e| format!("Failed to serialize providers config: {e}"))?;
    fs::write(&path, serialized)
        .map_err(|e| format!("Failed to write providers config ({}): {e}", path.display()))
}

pub fn save_secret(account: &str, secret: &str) -> Result<(), String> {
    let entry = Entry::new(KEYRING_SERVICE, account)
        .map_err(|e| format!("Keyring entry error ({account}): {e}"))?;
    entry
        .set_password(secret)
        .map_err(|e| format!("Keyring save error ({account}): {e}"))
}

pub fn load_secret(account: &str) -> Result<Option<String>, String> {
    let entry = Entry::new(KEYRING_SERVICE, account)
        .map_err(|e| format!("Keyring entry error ({account}): {e}"))?;
    match entry.get_password() {
        Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("Keyring load error ({account}): {e}")),
    }
}

pub fn delete_secret(account: &str) -> Result<(), String> {
    let entry = Entry::new(KEYRING_SERVICE, account)
        .map_err(|e| format!("Keyring entry error ({account}): {e}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Keyring delete error ({account}): {e}")),
    }
}

pub fn env_fallback_secret(kind: ProviderKind) -> Option<String> {
    let vars: &[&str] = match kind {
        ProviderKind::OllamaLocal => &[],
        ProviderKind::GithubCopilot => &["GITHUB_COPILOT_TOKEN"],
        ProviderKind::Openrouter => &["OPENROUTER_API_KEY"],
        ProviderKind::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        ProviderKind::Anthropic => &["ANTHROPIC_API_KEY"],
        ProviderKind::OpencodeZen => &["OPENCODE_API_KEY"],
        ProviderKind::OpencodeLocal => &["OPENCODE_SERVER_PASSWORD"],
    };
    for name in vars {
        if let Ok(val) = std::env::var(name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.contains("replace-with-your-key") {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}
