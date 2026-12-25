use crate::types::{
    default_max_retries, default_request_timeout_secs, ProviderConfig, ProviderKind, RedactedSecret,
};
use aes_gcm::{
    aead::{rand_core::RngCore, Aead, KeyInit, OsRng},
    Aes256Gcm, Nonce,
};
use keyring::Entry;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const KEYRING_SERVICE: &str = "airnxy.llm.providers";
const ENCRYPTED_FILE_VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedProvidersFile {
    pub providers: Vec<ProviderConfig>,
    #[serde(default = "default_true")]
    pub allow_paid_fallback: bool,
    #[serde(default = "default_true")]
    pub auto_failover: bool,
    #[serde(default = "default_request_timeout_secs")]
    pub request_timeout_secs: u64,
    #[serde(default = "default_max_retries")]
    pub max_retries: u8,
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
            request_timeout_secs: default_request_timeout_secs(),
            max_retries: default_max_retries(),
        }
    }
}

pub fn app_config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("airnxy")
}

pub fn config_file_path() -> PathBuf {
    app_config_dir().join("providers.json")
}

pub fn normalize_gemini_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return ProviderKind::Gemini.default_base_url().to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with("/openai") {
        let stripped = trimmed[..trimmed.len() - "/openai".len()].trim_end_matches('/');
        if stripped.is_empty() {
            ProviderKind::Gemini.default_base_url().to_string()
        } else {
            stripped.to_string()
        }
    } else {
        trimmed.to_string()
    }
}

pub fn parse_config_str(raw: &str) -> PersistedProvidersFile {
    let mut parsed: PersistedProvidersFile = match serde_json::from_str(raw) {
        Ok(cfg) => cfg,
        Err(_) => return PersistedProvidersFile::default(),
    };

    // Migrate legacy Gemini OpenAI-compat URL (`/v1beta/openai` -> `/v1beta`).
    for cfg in &mut parsed.providers {
        if cfg.id == ProviderKind::Gemini {
            cfg.base_url = normalize_gemini_base_url(&cfg.base_url);
        }
    }

    // Ensure any newly introduced ProviderKind exists in saved configs.
    for (idx, &kind) in ProviderKind::ALL.iter().enumerate() {
        if !parsed.providers.iter().any(|p| p.id == kind) {
            parsed.providers.push(ProviderConfig::default_for(
                kind,
                parsed.providers.len().max(idx),
            ));
        }
    }
    parsed.request_timeout_secs = parsed.request_timeout_secs.clamp(3, 120);
    parsed.max_retries = parsed.max_retries.min(3);
    parsed.providers.sort_by_key(|p| p.priority);
    parsed
}

pub fn load_config_file() -> PersistedProvidersFile {
    let path = config_file_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return PersistedProvidersFile::default();
    };
    parse_config_str(&raw)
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

// ============================================================================
// Secret Storage Abstraction (Keyring + AES-256-GCM DPAPI/0600 + In-Memory)
// ============================================================================

pub trait SecretStore: Send + Sync {
    fn save_secret(&self, account: &str, secret: &RedactedSecret) -> Result<(), String>;
    fn load_secret(&self, account: &str) -> Result<Option<RedactedSecret>, String>;
    fn delete_secret(&self, account: &str) -> Result<(), String>;
}

#[derive(Debug, Default)]
pub struct KeyringSecretStore {
    service: &'static str,
}

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self {
            service: KEYRING_SERVICE,
        }
    }
}

impl SecretStore for KeyringSecretStore {
    fn save_secret(&self, account: &str, secret: &RedactedSecret) -> Result<(), String> {
        let entry = Entry::new(self.service, account)
            .map_err(|e| format!("Keyring entry error ({account}): {e}"))?;
        entry
            .set_password(secret.expose())
            .map_err(|e| format!("Keyring save error ({account}): {e}"))
    }

    fn load_secret(&self, account: &str) -> Result<Option<RedactedSecret>, String> {
        let entry = Entry::new(self.service, account)
            .map_err(|e| format!("Keyring entry error ({account}): {e}"))?;
        match entry.get_password() {
            Ok(value) if !value.trim().is_empty() => Ok(Some(RedactedSecret::new(value))),
            Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("Keyring load error ({account}): {e}")),
        }
    }

    fn delete_secret(&self, account: &str) -> Result<(), String> {
        let entry = Entry::new(self.service, account)
            .map_err(|e| format!("Keyring entry error ({account}): {e}"))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("Keyring delete error ({account}): {e}")),
        }
    }
}

#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    inner: Mutex<HashMap<String, String>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for InMemorySecretStore {
    fn save_secret(&self, account: &str, secret: &RedactedSecret) -> Result<(), String> {
        let mut map = self
            .inner
            .lock()
            .map_err(|_| "In-memory secret store lock poisoned".to_string())?;
        map.insert(account.to_string(), secret.expose().to_string());
        Ok(())
    }

    fn load_secret(&self, account: &str) -> Result<Option<RedactedSecret>, String> {
        let map = self
            .inner
            .lock()
            .map_err(|_| "In-memory secret store lock poisoned".to_string())?;
        Ok(map
            .get(account)
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .map(RedactedSecret::new))
    }

    fn delete_secret(&self, account: &str) -> Result<(), String> {
        let mut map = self
            .inner
            .lock()
            .map_err(|_| "In-memory secret store lock poisoned".to_string())?;
        map.remove(account);
        Ok(())
    }
}

pub struct EncryptedFileSecretStore {
    enc_path: PathBuf,
    key_path: PathBuf,
    lock: Mutex<()>,
}

impl EncryptedFileSecretStore {
    pub fn new_in_dir(dir: PathBuf) -> Self {
        Self {
            enc_path: dir.join("secrets.enc"),
            key_path: dir.join("secrets.key"),
            lock: Mutex::new(()),
        }
    }

    pub fn default_store() -> Self {
        Self::new_in_dir(app_config_dir())
    }

    pub fn enc_path(&self) -> &Path {
        &self.enc_path
    }

    pub fn key_path(&self) -> &Path {
        &self.key_path
    }

    fn load_or_create_key(&self) -> Result<[u8; KEY_LEN], String> {
        if self.key_path.exists() {
            let protected = fs::read(&self.key_path)
                .map_err(|e| format!("Failed reading secret key file: {e}"))?;
            let raw = unprotect_key_bytes(&protected)?;
            if raw.len() != KEY_LEN {
                return Err("Corrupt secret key length".to_string());
            }
            let mut key = [0u8; KEY_LEN];
            key.copy_from_slice(&raw);
            return Ok(key);
        }

        if let Some(parent) = self.key_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating secret directory: {e}"))?;
        }

        let mut key = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut key);
        let protected = protect_key_bytes(&key)?;
        write_restricted_file(&self.key_path, &protected)?;
        Ok(key)
    }

    fn read_map(&self) -> Result<HashMap<String, String>, String> {
        if !self.enc_path.exists() {
            return Ok(HashMap::new());
        }
        let data = fs::read(&self.enc_path)
            .map_err(|e| format!("Failed reading encrypted secrets file: {e}"))?;
        if data.is_empty() {
            return Ok(HashMap::new());
        }
        if data.len() < 1 + NONCE_LEN + 16 || data[0] != ENCRYPTED_FILE_VERSION {
            return Err("Invalid or unsupported encrypted secrets header".to_string());
        }

        let key = self.load_or_create_key()?;
        let cipher =
            Aes256Gcm::new_from_slice(&key).map_err(|e| format!("AES-GCM key error: {e}"))?;
        let nonce = Nonce::from_slice(&data[1..1 + NONCE_LEN]);
        let plaintext = cipher
            .decrypt(nonce, &data[1 + NONCE_LEN..])
            .map_err(|_| "Failed decrypting encrypted secrets store".to_string())?;

        serde_json::from_slice::<HashMap<String, String>>(&plaintext)
            .map_err(|e| format!("Corrupt decrypted secrets JSON: {e}"))
    }

    fn write_map(&self, map: &HashMap<String, String>) -> Result<(), String> {
        if let Some(parent) = self.enc_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating secret directory: {e}"))?;
        }
        let key = self.load_or_create_key()?;
        let cipher =
            Aes256Gcm::new_from_slice(&key).map_err(|e| format!("AES-GCM key error: {e}"))?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let plaintext = serde_json::to_vec(map)
            .map_err(|e| format!("Failed serializing encrypted secrets map: {e}"))?;
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_slice())
            .map_err(|_| "AES-GCM encryption failure".to_string())?;

        let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        out.push(ENCRYPTED_FILE_VERSION);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);

        write_restricted_file(&self.enc_path, &out)
    }
}

impl SecretStore for EncryptedFileSecretStore {
    fn save_secret(&self, account: &str, secret: &RedactedSecret) -> Result<(), String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Encrypted secret store lock poisoned".to_string())?;
        let mut map = self.read_map()?;
        map.insert(account.to_string(), secret.expose().to_string());
        self.write_map(&map)
    }

    fn load_secret(&self, account: &str) -> Result<Option<RedactedSecret>, String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Encrypted secret store lock poisoned".to_string())?;
        let map = self.read_map()?;
        Ok(map
            .get(account)
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .map(RedactedSecret::new))
    }

    fn delete_secret(&self, account: &str) -> Result<(), String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Encrypted secret store lock poisoned".to_string())?;
        if !self.enc_path.exists() {
            return Ok(());
        }
        let mut map = self.read_map()?;
        map.remove(account);
        self.write_map(&map)
    }
}

pub struct FallbackSecretStore {
    keyring: KeyringSecretStore,
    encrypted_file: EncryptedFileSecretStore,
}

impl FallbackSecretStore {
    pub fn new() -> Self {
        Self {
            keyring: KeyringSecretStore::new(),
            encrypted_file: EncryptedFileSecretStore::default_store(),
        }
    }
}

impl Default for FallbackSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStore for FallbackSecretStore {
    fn save_secret(&self, account: &str, secret: &RedactedSecret) -> Result<(), String> {
        match self.keyring.save_secret(account, secret) {
            Ok(()) => {
                if self.encrypted_file.enc_path().exists() {
                    let _ = self.encrypted_file.delete_secret(account);
                }
                Ok(())
            }
            Err(_) => self.encrypted_file.save_secret(account, secret),
        }
    }

    fn load_secret(&self, account: &str) -> Result<Option<RedactedSecret>, String> {
        if let Ok(Some(sec)) = self.keyring.load_secret(account) {
            return Ok(Some(sec));
        }
        self.encrypted_file.load_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), String> {
        let kr_res = self.keyring.delete_secret(account);
        let enc_res = self.encrypted_file.delete_secret(account);
        match (kr_res, enc_res) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(_), Ok(())) => Ok(()),
            (Ok(()), Err(e)) => Err(e),
            (Err(e1), Err(e2)) => Err(format!("{e1}; {e2}")),
        }
    }
}

static DEFAULT_STORE: OnceLock<Arc<dyn SecretStore>> = OnceLock::new();

pub fn default_secret_store() -> Arc<dyn SecretStore> {
    Arc::clone(DEFAULT_STORE.get_or_init(|| Arc::new(FallbackSecretStore::new())))
}

pub fn save_secret(account: &str, secret: &str) -> Result<(), String> {
    let wrapped = RedactedSecret::new(secret);
    default_secret_store().save_secret(account, &wrapped)
}

pub fn load_secret(account: &str) -> Result<Option<String>, String> {
    default_secret_store()
        .load_secret(account)
        .map(|opt| opt.map(|s| s.expose().to_string()))
}

pub fn delete_secret(account: &str) -> Result<(), String> {
    default_secret_store().delete_secret(account)
}

pub fn env_fallback_secret(kind: ProviderKind) -> Option<String> {
    let vars: &[&str] = match kind {
        ProviderKind::ColabTunnel => &["COLAB_TUNNEL_API_KEY"],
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

fn write_restricted_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("Failed opening restricted file {}: {e}", path.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("Failed writing restricted file {}: {e}", path.display()))?;
        return Ok(());
    }
    #[cfg(not(unix))]
    {
        fs::write(path, bytes)
            .map_err(|e| format!("Failed writing file {}: {e}", path.display()))?;
        Ok(())
    }
}

#[cfg(windows)]
fn protect_key_bytes(plain: &[u8]) -> Result<Vec<u8>, String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plain.len()).map_err(|_| "Key buffer too large".to_string())?,
        pbData: plain.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &input,
            null(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err("Windows DPAPI CryptProtectData failed".to_string());
    }

    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let vec = slice.to_vec();
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(vec)
}

#[cfg(windows)]
fn unprotect_key_bytes(protected: &[u8]) -> Result<Vec<u8>, String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(protected.len()).map_err(|_| "Key buffer too large".to_string())?,
        pbData: protected.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &input,
            null_mut(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err("Windows DPAPI CryptUnprotectData failed".to_string());
    }

    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let vec = slice.to_vec();
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(vec)
}

#[cfg(not(windows))]
fn protect_key_bytes(plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn unprotect_key_bytes(protected: &[u8]) -> Result<Vec<u8>, String> {
    Ok(protected.to_vec())
}
