use llm_providers::{RedactedSecret, SecretStore};
use os_engine::{KillSwitch, MouseSpeed};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

pub const DEFAULT_GLOBAL_SHORTCUT: &str = "Ctrl+Shift+Space";
pub const STT_API_KEY_SECRET_ACCOUNT: &str = "stt_whisper_api";

fn default_true() -> bool {
    true
}

fn default_voice_language() -> String {
    "en-US".to_string()
}

fn default_stt_endpoint() -> String {
    "http://127.0.0.1:8178/inference".to_string()
}

fn default_global_shortcut() -> String {
    DEFAULT_GLOBAL_SHORTCUT.to_string()
}

fn default_pill_opacity() -> f32 {
    0.92
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceInputMode {
    #[default]
    PushToTalk,
    ContinuousVad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SttEngineKind {
    #[default]
    WebSpeech,
    WhisperLocal,
    WhisperApi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreset {
    #[default]
    Cyan,
    Slate,
    Emerald,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceSettings {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub mode: VoiceInputMode,
    #[serde(default = "default_voice_language")]
    pub language: String,
    #[serde(default)]
    pub stt_engine: SttEngineKind,
    #[serde(default = "default_stt_endpoint")]
    pub stt_endpoint: String,
    #[serde(default)]
    pub tts_enabled: bool,
    #[serde(default)]
    pub has_stt_api_key: bool,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            mode: VoiceInputMode::PushToTalk,
            language: default_voice_language(),
            stt_engine: SttEngineKind::WebSpeech,
            stt_endpoint: default_stt_endpoint(),
            tts_enabled: false,
            has_stt_api_key: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetySettings {
    #[serde(default)]
    pub action_speed: MouseSpeed,
    #[serde(default = "default_global_shortcut")]
    pub global_shortcut: String,
    #[serde(default = "default_true")]
    pub double_esc_kill_switch: bool,
    #[serde(default = "default_true")]
    pub pause_on_user_input: bool,
    #[serde(default = "default_true")]
    pub require_high_stakes_confirmation: bool,
    #[serde(default)]
    pub custom_system_instructions: String,
}

impl Default for SafetySettings {
    fn default() -> Self {
        Self {
            action_speed: MouseSpeed::Default,
            global_shortcut: default_global_shortcut(),
            double_esc_kill_switch: true,
            pause_on_user_input: true,
            require_high_stakes_confirmation: true,
            custom_system_instructions: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceSettings {
    #[serde(default = "default_pill_opacity")]
    pub pill_opacity: f32,
    #[serde(default)]
    pub accent_preset: AccentPreset,
    #[serde(default = "default_true")]
    pub hud_compact: bool,
    #[serde(default)]
    pub launch_at_startup: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            pill_opacity: default_pill_opacity(),
            accent_preset: AccentPreset::Cyan,
            hud_compact: true,
            launch_at_startup: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default)]
    pub voice: VoiceSettings,
    #[serde(default)]
    pub safety: SafetySettings,
    #[serde(default)]
    pub appearance: AppearanceSettings,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VoiceSettingsUpdate {
    pub device_id: Option<String>,
    pub mode: Option<VoiceInputMode>,
    pub language: Option<String>,
    pub stt_engine: Option<SttEngineKind>,
    pub stt_endpoint: Option<String>,
    pub tts_enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SafetySettingsUpdate {
    pub action_speed: Option<MouseSpeed>,
    pub global_shortcut: Option<String>,
    pub double_esc_kill_switch: Option<bool>,
    pub pause_on_user_input: Option<bool>,
    pub require_high_stakes_confirmation: Option<bool>,
    pub custom_system_instructions: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AppearanceSettingsUpdate {
    pub pill_opacity: Option<f32>,
    pub accent_preset: Option<AccentPreset>,
    pub hud_compact: Option<bool>,
    pub launch_at_startup: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AppSettingsUpdate {
    pub voice: Option<VoiceSettingsUpdate>,
    pub safety: Option<SafetySettingsUpdate>,
    pub appearance: Option<AppearanceSettingsUpdate>,
    #[serde(default)]
    pub stt_api_key: Option<String>,
    #[serde(default)]
    pub clear_stt_api_key: Option<bool>,
}

pub fn settings_file_path() -> PathBuf {
    llm_providers::storage::app_config_dir().join("settings.json")
}

pub struct SettingsStore {
    path: PathBuf,
    secret_store: Arc<dyn SecretStore>,
    state: RwLock<AppSettings>,
    persist_to_disk: bool,
}

impl SettingsStore {
    pub fn load_default(secret_store: Arc<dyn SecretStore>) -> Self {
        let path = settings_file_path();
        let mut settings = load_settings_from_path(&path);
        settings.appearance.pill_opacity = settings.appearance.pill_opacity.clamp(0.40, 1.0);
        if settings.safety.global_shortcut.trim().is_empty() {
            settings.safety.global_shortcut = default_global_shortcut();
        }
        settings.voice.has_stt_api_key = has_stt_key(secret_store.as_ref());
        Self {
            path,
            secret_store,
            state: RwLock::new(settings),
            persist_to_disk: true,
        }
    }

    pub fn in_memory_for_test(path: PathBuf, secret_store: Arc<dyn SecretStore>) -> Self {
        let mut settings = load_settings_from_path(&path);
        settings.voice.has_stt_api_key = has_stt_key(secret_store.as_ref());
        Self {
            path,
            secret_store,
            state: RwLock::new(settings),
            persist_to_disk: false,
        }
    }

    pub fn get(&self) -> Result<AppSettings, String> {
        let mut snapshot = self
            .state
            .read()
            .map_err(|_| "Settings lock poisoned".to_string())?
            .clone();
        snapshot.voice.has_stt_api_key = has_stt_key(self.secret_store.as_ref());
        Ok(snapshot)
    }

    pub fn load_stt_api_key(&self) -> Option<RedactedSecret> {
        self.secret_store
            .load_secret(STT_API_KEY_SECRET_ACCOUNT)
            .ok()
            .flatten()
    }

    pub fn update(&self, patch: AppSettingsUpdate) -> Result<AppSettings, String> {
        if patch.clear_stt_api_key == Some(true) {
            self.secret_store
                .delete_secret(STT_API_KEY_SECRET_ACCOUNT)?;
        } else if let Some(ref raw_key) = patch.stt_api_key {
            let trimmed = raw_key.trim();
            if !trimmed.is_empty() {
                self.secret_store
                    .save_secret(STT_API_KEY_SECRET_ACCOUNT, &RedactedSecret::new(trimmed))?;
            }
        }

        let startup_change: Option<bool> =
            patch.appearance.as_ref().and_then(|a| a.launch_at_startup);

        let updated = {
            let mut guard = self
                .state
                .write()
                .map_err(|_| "Settings lock poisoned".to_string())?;

            if let Some(v) = patch.voice {
                if let Some(device_id) = v.device_id {
                    guard.voice.device_id = device_id;
                }
                if let Some(mode) = v.mode {
                    guard.voice.mode = mode;
                }
                if let Some(language) = v.language {
                    let trimmed = language.trim();
                    if !trimmed.is_empty() {
                        guard.voice.language = trimmed.to_string();
                    }
                }
                if let Some(stt_engine) = v.stt_engine {
                    guard.voice.stt_engine = stt_engine;
                }
                if let Some(stt_endpoint) = v.stt_endpoint {
                    guard.voice.stt_endpoint = stt_endpoint.trim().to_string();
                }
                if let Some(tts_enabled) = v.tts_enabled {
                    guard.voice.tts_enabled = tts_enabled;
                }
            }

            if let Some(s) = patch.safety {
                if let Some(action_speed) = s.action_speed {
                    guard.safety.action_speed = action_speed;
                }
                if let Some(global_shortcut) = s.global_shortcut {
                    let trimmed = global_shortcut.trim();
                    if !trimmed.is_empty() {
                        guard.safety.global_shortcut = trimmed.to_string();
                    }
                }
                if let Some(double_esc) = s.double_esc_kill_switch {
                    guard.safety.double_esc_kill_switch = double_esc;
                }
                if let Some(pause_input) = s.pause_on_user_input {
                    guard.safety.pause_on_user_input = pause_input;
                }
                if let Some(confirm) = s.require_high_stakes_confirmation {
                    guard.safety.require_high_stakes_confirmation = confirm;
                }
                if let Some(instructions) = s.custom_system_instructions {
                    guard.safety.custom_system_instructions = instructions;
                }
            }

            if let Some(a) = patch.appearance {
                if let Some(opacity) = a.pill_opacity {
                    guard.appearance.pill_opacity = opacity.clamp(0.40, 1.0);
                }
                if let Some(accent) = a.accent_preset {
                    guard.appearance.accent_preset = accent;
                }
                if let Some(compact) = a.hud_compact {
                    guard.appearance.hud_compact = compact;
                }
                if let Some(launch) = a.launch_at_startup {
                    guard.appearance.launch_at_startup = launch;
                }
            }

            guard.voice.has_stt_api_key = has_stt_key(self.secret_store.as_ref());

            if self.persist_to_disk {
                save_settings_to_path(&self.path, &guard)?;
            }
            guard.clone()
        };

        if let Some(enabled) = startup_change {
            if self.persist_to_disk {
                set_launch_at_startup(enabled)?;
            }
        }

        Ok(updated)
    }

    pub fn set_global_shortcut_value(&self, canonical: &str) -> Result<AppSettings, String> {
        self.update(AppSettingsUpdate {
            safety: Some(SafetySettingsUpdate {
                global_shortcut: Some(canonical.to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
    }
}

fn has_stt_key(store: &dyn SecretStore) -> bool {
    store
        .load_secret(STT_API_KEY_SECRET_ACCOUNT)
        .ok()
        .flatten()
        .is_some_and(|s| !s.is_empty())
}

fn load_settings_from_path(path: &PathBuf) -> AppSettings {
    let Ok(raw) = fs::read_to_string(path) else {
        return AppSettings::default();
    };
    serde_json::from_str::<AppSettings>(&raw).unwrap_or_default()
}

fn save_settings_to_path(path: &PathBuf, settings: &AppSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating settings directory: {e}"))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed serializing settings: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

// ============================================================================
// Global Shortcut Manager
// ============================================================================

#[derive(Debug, Clone)]
struct ActiveShortcut {
    raw: String,
    shortcut: Shortcut,
}

pub struct ShortcutManager {
    active: Mutex<Option<ActiveShortcut>>,
}

impl Default for ShortcutManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ShortcutManager {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub fn register_initial(
        &self,
        app: &AppHandle,
        kill_switch: &KillSwitch,
        preferred: &str,
    ) -> Result<String, String> {
        let candidates = [preferred, DEFAULT_GLOBAL_SHORTCUT, "Ctrl+Alt+Space"];
        let mut last_err = None;

        for candidate in candidates {
            let Ok((shortcut, canonical)) = parse_global_shortcut(candidate) else {
                continue;
            };
            match app.global_shortcut().register(shortcut) {
                Ok(()) => {
                    if let Ok(mut guard) = self.active.lock() {
                        *guard = Some(ActiveShortcut {
                            raw: canonical.clone(),
                            shortcut,
                        });
                    }
                    kill_switch.set_ignored_shortcut(&canonical);
                    return Ok(canonical);
                }
                Err(err) => {
                    last_err = Some(format!("{canonical}: {err}"));
                }
            }
        }

        Err(last_err.unwrap_or_else(|| "Unable to register any global shortcut".to_string()))
    }

    pub fn update_shortcut(
        &self,
        app: &AppHandle,
        kill_switch: &KillSwitch,
        raw: &str,
    ) -> Result<String, String> {
        let (new_shortcut, canonical) = parse_global_shortcut(raw)?;

        let prev = self
            .active
            .lock()
            .map_err(|_| "Shortcut manager lock poisoned".to_string())?
            .clone();

        if let Some(ref existing) = prev {
            if existing.shortcut == new_shortcut {
                kill_switch.set_ignored_shortcut(&canonical);
                return Ok(canonical);
            }
            let _ = app.global_shortcut().unregister(existing.shortcut);
        }

        if let Err(err) = app.global_shortcut().register(new_shortcut) {
            // Roll back to previous shortcut if OS rejected the new chord.
            if let Some(existing) = prev {
                let _ = app.global_shortcut().register(existing.shortcut);
            }
            return Err(format!(
                "Failed registering global shortcut `{canonical}` (it may be reserved by the OS or another app): {err}"
            ));
        }

        if let Ok(mut guard) = self.active.lock() {
            *guard = Some(ActiveShortcut {
                raw: canonical.clone(),
                shortcut: new_shortcut,
            });
        }
        kill_switch.set_ignored_shortcut(&canonical);
        Ok(canonical)
    }

    pub fn current_shortcut(&self) -> Option<String> {
        self.active
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|a| a.raw.clone()))
    }
}

pub fn parse_global_shortcut(raw: &str) -> Result<(Shortcut, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Global shortcut cannot be empty".to_string());
    }

    let mut modifiers = Modifiers::empty();
    let mut key_part: Option<(&str, Code)> = None;

    for token in trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= Modifiers::CONTROL,
            "shift" => modifiers |= Modifiers::SHIFT,
            "alt" | "option" => modifiers |= Modifiers::ALT,
            "super" | "meta" | "win" | "cmd" | "command" => modifiers |= Modifiers::SUPER,
            other => {
                if key_part.is_some() {
                    return Err(format!(
                        "Global shortcut `{trimmed}` has more than one primary key"
                    ));
                }
                let (label, code) = parse_key_code(other)?;
                key_part = Some((label, code));
            }
        }
    }

    let (key_label, code) =
        key_part.ok_or_else(|| format!("Global shortcut `{trimmed}` is missing a primary key"))?;

    let mut parts: Vec<&str> = Vec::new();
    if modifiers.contains(Modifiers::CONTROL) {
        parts.push("Ctrl");
    }
    if modifiers.contains(Modifiers::SHIFT) {
        parts.push("Shift");
    }
    if modifiers.contains(Modifiers::ALT) {
        parts.push("Alt");
    }
    if modifiers.contains(Modifiers::SUPER) {
        parts.push("Super");
    }
    parts.push(key_label);

    let mods_opt = if modifiers.is_empty() {
        None
    } else {
        Some(modifiers)
    };
    Ok((Shortcut::new(mods_opt, code), parts.join("+")))
}

fn parse_key_code(token: &str) -> Result<(&'static str, Code), String> {
    match token {
        "space" | "spacebar" => Ok(("Space", Code::Space)),
        "enter" | "return" => Ok(("Enter", Code::Enter)),
        "tab" => Ok(("Tab", Code::Tab)),
        "backspace" => Ok(("Backspace", Code::Backspace)),
        "esc" | "escape" => Ok(("Escape", Code::Escape)),
        "up" | "arrowup" => Ok(("Up", Code::ArrowUp)),
        "down" | "arrowdown" => Ok(("Down", Code::ArrowDown)),
        "left" | "arrowleft" => Ok(("Left", Code::ArrowLeft)),
        "right" | "arrowright" => Ok(("Right", Code::ArrowRight)),
        "a" => Ok(("A", Code::KeyA)),
        "b" => Ok(("B", Code::KeyB)),
        "c" => Ok(("C", Code::KeyC)),
        "d" => Ok(("D", Code::KeyD)),
        "e" => Ok(("E", Code::KeyE)),
        "f" => Ok(("F", Code::KeyF)),
        "g" => Ok(("G", Code::KeyG)),
        "h" => Ok(("H", Code::KeyH)),
        "i" => Ok(("I", Code::KeyI)),
        "j" => Ok(("J", Code::KeyJ)),
        "k" => Ok(("K", Code::KeyK)),
        "l" => Ok(("L", Code::KeyL)),
        "m" => Ok(("M", Code::KeyM)),
        "n" => Ok(("N", Code::KeyN)),
        "o" => Ok(("O", Code::KeyO)),
        "p" => Ok(("P", Code::KeyP)),
        "q" => Ok(("Q", Code::KeyQ)),
        "r" => Ok(("R", Code::KeyR)),
        "s" => Ok(("S", Code::KeyS)),
        "t" => Ok(("T", Code::KeyT)),
        "u" => Ok(("U", Code::KeyU)),
        "v" => Ok(("V", Code::KeyV)),
        "w" => Ok(("W", Code::KeyW)),
        "x" => Ok(("X", Code::KeyX)),
        "y" => Ok(("Y", Code::KeyY)),
        "z" => Ok(("Z", Code::KeyZ)),
        "0" => Ok(("0", Code::Digit0)),
        "1" => Ok(("1", Code::Digit1)),
        "2" => Ok(("2", Code::Digit2)),
        "3" => Ok(("3", Code::Digit3)),
        "4" => Ok(("4", Code::Digit4)),
        "5" => Ok(("5", Code::Digit5)),
        "6" => Ok(("6", Code::Digit6)),
        "7" => Ok(("7", Code::Digit7)),
        "8" => Ok(("8", Code::Digit8)),
        "9" => Ok(("9", Code::Digit9)),
        "f1" => Ok(("F1", Code::F1)),
        "f2" => Ok(("F2", Code::F2)),
        "f3" => Ok(("F3", Code::F3)),
        "f4" => Ok(("F4", Code::F4)),
        "f5" => Ok(("F5", Code::F5)),
        "f6" => Ok(("F6", Code::F6)),
        "f7" => Ok(("F7", Code::F7)),
        "f8" => Ok(("F8", Code::F8)),
        "f9" => Ok(("F9", Code::F9)),
        "f10" => Ok(("F10", Code::F10)),
        "f11" => Ok(("F11", Code::F11)),
        "f12" => Ok(("F12", Code::F12)),
        other => Err(format!("Unsupported shortcut key `{other}`")),
    }
}

// ============================================================================
// Launch at Startup (Windows HKCU Run key + cross-platform stub)
// ============================================================================

#[cfg(target_os = "windows")]
pub fn set_launch_at_startup(enabled: bool) -> Result<(), String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE_NAME: &str = "Airnxy";

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(RUN_SUBKEY)
        .map_err(|e| format!("Failed opening Windows Run registry key: {e}"))?;

    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed resolving executable path for startup: {e}"))?;
        let quoted = format!("\"{}\"", exe.display());
        key.set_value(VALUE_NAME, &quoted)
            .map_err(|e| format!("Failed writing startup registry value: {e}"))?;
    } else {
        match key.delete_value(VALUE_NAME) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "Failed removing startup registry value: {e}",
                    e = err
                ))
            }
        }
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn set_launch_at_startup(_enabled: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm_providers::InMemorySecretStore;

    #[test]
    fn stt_api_key_stored_in_secret_store_never_in_settings_json() {
        let temp_dir =
            std::env::temp_dir().join(format!("airnxy-settings-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let path = temp_dir.join("settings.json");

        let secrets = Arc::new(InMemorySecretStore::new());
        let store = SettingsStore {
            path: path.clone(),
            secret_store: Arc::clone(&secrets) as Arc<dyn SecretStore>,
            state: RwLock::new(AppSettings::default()),
            persist_to_disk: true,
        };

        let updated = store
            .update(AppSettingsUpdate {
                voice: Some(VoiceSettingsUpdate {
                    stt_engine: Some(SttEngineKind::WhisperApi),
                    ..Default::default()
                }),
                stt_api_key: Some("sk-secret-whisper-12345".to_string()),
                ..Default::default()
            })
            .unwrap();

        assert!(updated.voice.has_stt_api_key);
        let raw_json = fs::read_to_string(&path).unwrap();
        assert!(!raw_json.contains("sk-secret-whisper-12345"));
        assert_eq!(
            store.load_stt_api_key().unwrap().expose(),
            "sk-secret-whisper-12345"
        );

        let cleared = store
            .update(AppSettingsUpdate {
                clear_stt_api_key: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(!cleared.voice.has_stt_api_key);
        assert!(store.load_stt_api_key().is_none());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn parses_default_and_custom_global_shortcuts() {
        let (_, canonical) = parse_global_shortcut("ctrl + shift + space").unwrap();
        assert_eq!(canonical, "Ctrl+Shift+Space");

        let (_, custom) = parse_global_shortcut("Alt+F8").unwrap();
        assert_eq!(custom, "Alt+F8");

        assert!(parse_global_shortcut("Ctrl+").is_err());
        assert!(parse_global_shortcut("Ctrl+A+B").is_err());
    }
}
