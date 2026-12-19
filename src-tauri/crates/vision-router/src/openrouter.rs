use crate::grounding::{
    apply_coordinate_grid, crop_zoom_region, jpeg_to_data_url, to_grounded_element,
    GroundingResult, RawVisionResponse,
};
use keyring::Entry;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";
const KEYRING_SERVICE: &str = "airnxy.openrouter.vision";
const KEYRING_API_KEY_USER: &str = "api_key";
const KEYRING_MODEL_USER: &str = "vision_model";

#[derive(Debug, Clone)]
pub struct VisionRouterConfig {
    pub api_key: String,
    pub selected_model: Option<String>,
    pub free_models: Vec<String>,
    pub paid_models: Vec<String>,
    pub deep_models: Vec<String>,
    pub use_grid_overlay: bool,
    /// Set false if you want strictly $0 usage (never escalate to paid models).
    pub allow_paid_fallback: bool,
}

fn parse_csv_env(key: &str, defaults: &[&str]) -> Vec<String> {
    std::env::var(key)
        .ok()
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| defaults.iter().map(|s| s.to_string()).collect())
}

impl VisionRouterConfig {
    pub fn from_env() -> Result<Self, String> {
        let api_key = load_keyring_secret(KEYRING_API_KEY_USER)?
            .or_else(|| std::env::var("OPENROUTER_API_KEY").ok())
            .unwrap_or_default();
        let selected_model = load_keyring_secret(KEYRING_MODEL_USER)?
            .or_else(|| std::env::var("AIRNXY_VISION_MODEL").ok())
            .filter(|model| !model.trim().is_empty());
        let free_models = parse_csv_env(
            "AIRNXY_VISION_FREE_MODELS",
            &["openrouter/free", "google/gemma-4-31b-it:free"],
        );

        Ok(Self {
            api_key,
            selected_model,
            free_models,
            paid_models: parse_csv_env(
                "AIRNXY_VISION_PAID_MODELS",
                &["google/gemini-2.5-flash", "deepseek/deepseek-v4.1-flash"],
            ),
            deep_models: parse_csv_env(
                "AIRNXY_VISION_DEEP_MODELS",
                &["anthropic/claude-sonnet-4", "openai/gpt-4o"],
            ),
            use_grid_overlay: true,
            allow_paid_fallback: true,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VisionModel {
    pub id: String,
    pub name: String,
    pub context_length: Option<u64>,
    pub is_free: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct VisionSettings {
    pub api_key_configured: bool,
    pub selected_model: Option<String>,
}

#[derive(Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    architecture: Option<ModelArchitecture>,
    #[serde(default)]
    pricing: Option<ModelPricing>,
}

#[derive(Deserialize)]
struct ModelArchitecture {
    #[serde(default)]
    input_modalities: Vec<String>,
}

#[derive(Deserialize)]
struct ModelPricing {
    prompt: Option<String>,
    completion: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum VisionTier {
    Fast,
    Precision,
}

#[derive(Deserialize)]
struct OpenRouterResponse {
    model: Option<String>,
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: AssistantMessage,
}

#[derive(Deserialize)]
struct AssistantMessage {
    content: Option<String>,
}

enum CallError {
    /// Put this specific model on cooldown and try the next candidate.
    SwitchModel { cooldown_secs: u64, reason: String },
    /// Account/key credits exhausted (402) — skip all remaining paid models.
    CreditsExhausted(String),
    /// Invalid API key (401) — fail immediately.
    FatalAuth(String),
}

pub struct VisionRouter {
    client: Client,
    config: RwLock<VisionRouterConfig>,
    /// Tracks models temporarily benched after 429 / 5xx / bad JSON.
    cooldowns: Arc<Mutex<HashMap<String, Instant>>>,
}

impl VisionRouter {
    pub fn new(config: VisionRouterConfig) -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
        Ok(Self {
            client,
            config: RwLock::new(config),
            cooldowns: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn from_env() -> Result<Self, String> {
        Self::new(VisionRouterConfig::from_env()?)
    }

    pub fn settings(&self) -> Result<VisionSettings, String> {
        let config = self.config_snapshot()?;
        Ok(VisionSettings {
            api_key_configured: !config.api_key.is_empty(),
            selected_model: config
                .selected_model
                .or_else(|| config.free_models.first().cloned()),
        })
    }

    pub fn clear_cooldowns(&self) -> Result<(), String> {
        self.cooldowns
            .lock()
            .map_err(|_| "Vision model cooldown state poisoned".to_string())?
            .clear();
        Ok(())
    }

    pub fn configured_api_key(&self) -> Result<Option<String>, String> {
        let api_key = self.config_snapshot()?.api_key;
        Ok((!api_key.is_empty()).then_some(api_key))
    }

    pub async fn list_vision_models(&self) -> Result<Vec<VisionModel>, String> {
        let config = self.config_snapshot()?;
        list_vision_models_with_key(&self.client, &config.api_key).await
    }

    pub async fn save_api_key(&self, api_key: String) -> Result<Vec<VisionModel>, String> {
        let api_key = api_key.trim().to_string();
        if api_key.is_empty() {
            return Err("OpenRouter API key cannot be empty.".to_string());
        }

        let models = list_vision_models_with_key(&self.client, &api_key).await?;
        save_keyring_secret(KEYRING_API_KEY_USER, &api_key)?;
        let mut config = self
            .config
            .write()
            .map_err(|_| "Vision router configuration lock poisoned".to_string())?;
        config.api_key = api_key;
        drop(config);
        self.clear_cooldowns()?;
        Ok(models)
    }

    pub fn select_model(&self, model_id: String) -> Result<(), String> {
        let model_id = model_id.trim().to_string();
        if model_id.is_empty() {
            return Err("Vision model ID cannot be empty.".to_string());
        }
        save_keyring_secret(KEYRING_MODEL_USER, &model_id)?;
        self.config
            .write()
            .map_err(|_| "Vision router configuration lock poisoned".to_string())?
            .selected_model = Some(model_id);
        self.clear_cooldowns()?;
        Ok(())
    }

    fn config_snapshot(&self) -> Result<VisionRouterConfig, String> {
        self.config
            .read()
            .map(|config| config.clone())
            .map_err(|_| "Vision router configuration lock poisoned".to_string())
    }

    pub async fn locate_on_screen(
        &self,
        jpeg_bytes: &[u8],
        orig_width: u32,
        orig_height: u32,
        query: &str,
        zoom_precision: bool,
    ) -> Result<GroundingResult, String> {
        let config = self.config_snapshot()?;
        if config.api_key.is_empty() {
            return Err("Missing OpenRouter API key. Add one in the HUD settings.".to_string());
        }
        let frame_for_fast = if config.use_grid_overlay {
            apply_coordinate_grid(jpeg_bytes, 82)?
        } else {
            jpeg_bytes.to_vec()
        };

        let (mut parsed, mut model_used) = self
            .call_with_auto_switch(&config, &frame_for_fast, query, VisionTier::Fast, false)
            .await?;

        let mut zoom_refined = false;

        if zoom_precision {
            if let Some(coarse) = parsed.elements.first().cloned() {
                let (cropped_jpeg, crop_window) =
                    crop_zoom_region(jpeg_bytes, coarse.x, coarse.y, 88)?;
                let cropped_with_grid = if config.use_grid_overlay {
                    apply_coordinate_grid(&cropped_jpeg, 88)?
                } else {
                    cropped_jpeg
                };

                match self
                    .call_with_auto_switch(
                        &config,
                        &cropped_with_grid,
                        query,
                        VisionTier::Precision,
                        true,
                    )
                    .await
                {
                    Ok((refined, deep_model)) => {
                        if let Some(mut best) = refined.elements.into_iter().next() {
                            let (full_x, full_y) = crop_window.remap_point(best.x, best.y);
                            best.x = full_x;
                            best.y = full_y;
                            best.bbox = best.bbox.map(|b| crop_window.remap_bbox(b));
                            parsed.elements[0] = best;
                            model_used = deep_model;
                            zoom_refined = true;
                        }
                    }
                    Err(error) => {
                        eprintln!(
                            "[vision-router] precision refinement failed; retaining fast result: {error}"
                        );
                    }
                }
            }
        }

        let elements = parsed
            .elements
            .into_iter()
            .map(|el| to_grounded_element(el, orig_width, orig_height))
            .collect();

        Ok(GroundingResult {
            active_app: parsed.active_app,
            screen_summary: parsed.screen_summary,
            model_used,
            zoom_refined,
            elements,
        })
    }

    /// Walks candidate models in order: Free models first -> Paid models (if allowed).
    /// Automatically switches on 429, 402, 404, 5xx, timeout, or invalid JSON.
    async fn call_with_auto_switch(
        &self,
        config: &VisionRouterConfig,
        jpeg_bytes: &[u8],
        query: &str,
        tier: VisionTier,
        is_zoomed_crop: bool,
    ) -> Result<(RawVisionResponse, String), String> {
        let chain = candidate_models(config, tier);

        let mut errors: Vec<String> = Vec::new();
        let mut skip_paid = false;

        for model_id in chain {
            let is_free = model_id == "openrouter/free" || model_id.ends_with(":free");
            if skip_paid && !is_free {
                continue;
            }
            if self.is_in_cooldown(&model_id)? {
                errors.push(format!("{model_id}: on cooldown"));
                continue;
            }

            match self
                .try_single_model(config, &model_id, jpeg_bytes, query, is_zoomed_crop)
                .await
            {
                Ok(ok) => return Ok(ok),
                Err(CallError::FatalAuth(msg)) => return Err(msg),
                Err(CallError::CreditsExhausted(msg)) => {
                    skip_paid = true;
                    errors.push(format!("{model_id}: {msg}"));
                }
                Err(CallError::SwitchModel {
                    cooldown_secs,
                    reason,
                }) => {
                    self.set_cooldown(&model_id, cooldown_secs)?;
                    errors.push(format!("{model_id}: {reason}"));
                }
            }
        }

        Err(format!(
            "All vision models failed or are on cooldown: {}",
            errors.join(" | ")
        ))
    }

    async fn try_single_model(
        &self,
        config: &VisionRouterConfig,
        model_id: &str,
        jpeg_bytes: &[u8],
        query: &str,
        is_zoomed_crop: bool,
    ) -> Result<(RawVisionResponse, String), CallError> {
        let system_prompt = concat!(
            "You are Airnxy's UI grounding engine. Locate the requested UI target(s).\n",
            "Coordinates are normalized [0..1000] where (0,0) is top-left and (1000,1000) is bottom-right.\n",
            "Return ONLY valid JSON: {\"active_app\":\"...\",\"screen_summary\":\"...\",\"elements\":[{\"id\":\"el_1\",\"label\":\"...\",\"x\":500,\"y\":250,\"bbox\":[480,235,520,265]}]}"
        );

        let user_text = if is_zoomed_crop {
            format!("2x zoomed crop. Return exact center (x, y) in [0..1000] for: {query}")
        } else {
            format!("Locate this UI target on screen: {query}")
        };

        let payload = json!({
            "model": model_id,
            "provider": { "sort": "latency", "allow_fallbacks": true },
            "temperature": 0.0,
            "messages": [
                { "role": "system", "content": system_prompt },
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": user_text },
                        { "type": "image_url", "image_url": { "url": jpeg_to_data_url(jpeg_bytes) } }
                    ]
                }
            ]
        });

        let resp = self
            .client
            .post(OPENROUTER_URL)
            .bearer_auth(&config.api_key)
            .header("HTTP-Referer", "https://airnxy.local")
            .header("X-Title", "Airnxy Desktop Agent")
            .json(&payload)
            .send()
            .await
            .map_err(|e| CallError::SwitchModel {
                cooldown_secs: 30,
                reason: format!("network/timeout: {e}"),
            })?;

        let status = resp.status();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(60);

        if status.as_u16() == 401 {
            let body = resp
                .text()
                .await
                .unwrap_or_else(|error| format!("could not read error body: {error}"));
            return Err(CallError::FatalAuth(format!(
                "Invalid OPENROUTER_API_KEY (401): {body}"
            )));
        }

        if status.as_u16() == 402 {
            let body = resp
                .text()
                .await
                .unwrap_or_else(|error| format!("could not read error body: {error}"));
            return Err(CallError::CreditsExhausted(format!(
                "Insufficient credits / token budget (402): {body}"
            )));
        }

        if !status.is_success() {
            let body = resp.text().await.map_err(|error| CallError::SwitchModel {
                cooldown_secs: 45,
                reason: format!("HTTP {status}, could not read error body: {error}"),
            })?;
            return match status.as_u16() {
                429 => Err(CallError::SwitchModel {
                    cooldown_secs: retry_after.clamp(15, 300),
                    reason: format!("rate limited (429): {body}"),
                }),
                404 => Err(CallError::SwitchModel {
                    cooldown_secs: 600, // Model rotated out of OpenRouter
                    reason: format!("model unavailable (404): {body}"),
                }),
                _ => Err(CallError::SwitchModel {
                    cooldown_secs: 45,
                    reason: format!("HTTP {status}: {body}"),
                }),
            };
        }

        let api_res: OpenRouterResponse =
            resp.json().await.map_err(|e| CallError::SwitchModel {
                cooldown_secs: 20,
                reason: format!("invalid envelope: {e}"),
            })?;

        let raw_text = api_res
            .choices
            .first()
            .and_then(|c| c.message.content.as_deref())
            .ok_or_else(|| CallError::SwitchModel {
                cooldown_secs: 30,
                reason: "empty completion".to_string(),
            })?;

        let clean = strip_markdown_fences(raw_text);
        let parsed: RawVisionResponse =
            serde_json::from_str(clean).map_err(|e| CallError::SwitchModel {
                cooldown_secs: 20,
                reason: format!("malformed Vision JSON ({e})"),
            })?;

        Ok((
            parsed,
            api_res.model.unwrap_or_else(|| model_id.to_string()),
        ))
    }

    fn is_in_cooldown(&self, model_id: &str) -> Result<bool, String> {
        let mut map = self
            .cooldowns
            .lock()
            .map_err(|_| "Vision model cooldown state poisoned".to_string())?;
        if let Some(&until) = map.get(model_id) {
            if Instant::now() < until {
                return Ok(true);
            }
            map.remove(model_id);
        }
        Ok(false)
    }

    fn set_cooldown(&self, model_id: &str, secs: u64) -> Result<(), String> {
        let mut map = self
            .cooldowns
            .lock()
            .map_err(|_| "Vision model cooldown state poisoned".to_string())?;
        map.insert(
            model_id.to_string(),
            Instant::now() + Duration::from_secs(secs),
        );
        Ok(())
    }
}

async fn list_vision_models_with_key(
    client: &Client,
    api_key: &str,
) -> Result<Vec<VisionModel>, String> {
    if api_key.is_empty() {
        return Err("Missing OpenRouter API key. Enter one in the HUD settings.".to_string());
    }

    let response = client
        .get(OPENROUTER_MODELS_URL)
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|error| format!("Failed to fetch OpenRouter models: {error}"))?;

    let status = response.status();
    if !status.is_success() {
        let body = response
            .text()
            .await
            .map_err(|error| format!("Failed reading OpenRouter model-list error: {error}"))?;
        return Err(format!(
            "OpenRouter model list failed (HTTP {status}): {body}"
        ));
    }

    let response = response
        .json::<ModelsResponse>()
        .await
        .map_err(|error| format!("Invalid OpenRouter model-list response: {error}"))?;

    let mut models = response
        .data
        .into_iter()
        .filter(supports_image_input)
        .map(|model| {
            let is_free = model.pricing.as_ref().is_some_and(|pricing| {
                is_zero_price(pricing.prompt.as_deref())
                    && is_zero_price(pricing.completion.as_deref())
            });
            VisionModel {
                id: model.id,
                name: model.name.unwrap_or_default(),
                context_length: model.context_length,
                is_free,
            }
        })
        .collect::<Vec<_>>();
    models.sort_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)));
    Ok(models)
}

fn supports_image_input(model: &ModelEntry) -> bool {
    model.architecture.as_ref().is_some_and(|architecture| {
        architecture
            .input_modalities
            .iter()
            .any(|modality| modality == "image")
    })
}

fn is_zero_price(price: Option<&str>) -> bool {
    price
        .and_then(|price| price.parse::<f64>().ok())
        .is_some_and(|price| price == 0.0)
}

fn candidate_models(config: &VisionRouterConfig, tier: VisionTier) -> Vec<String> {
    let mut chain = Vec::new();
    match tier {
        VisionTier::Fast => {
            chain.extend(config.free_models.clone());
            if config.allow_paid_fallback {
                chain.extend(config.paid_models.clone());
            }
        }
        VisionTier::Precision => {
            if config.allow_paid_fallback {
                chain.extend(config.deep_models.clone());
                chain.extend(config.paid_models.clone());
            }
            chain.extend(config.free_models.clone());
        }
    }
    if let Some(selected_model) = &config.selected_model {
        chain.retain(|model| model != selected_model);
        chain.insert(0, selected_model.clone());
    }
    chain
}

fn save_keyring_secret(account: &str, value: &str) -> Result<(), String> {
    Entry::new(KEYRING_SERVICE, account)
        .and_then(|entry| entry.set_password(value))
        .map_err(|error| format!("Could not store OpenRouter settings securely: {error}"))
}

fn load_keyring_secret(account: &str) -> Result<Option<String>, String> {
    let entry = Entry::new(KEYRING_SERVICE, account)
        .map_err(|error| format!("Could not access OpenRouter credential storage: {error}"))?;
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("Could not load OpenRouter setting: {error}")),
    }
}

fn strip_markdown_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(without_open) = trimmed.strip_prefix("```") {
        let after_lang = without_open
            .find('\n')
            .map(|idx| &without_open[idx + 1..])
            .unwrap_or(without_open);
        after_lang.strip_suffix("```").unwrap_or(after_lang).trim()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::{
        candidate_models, is_zero_price, supports_image_input, ModelArchitecture, ModelEntry,
        ModelPricing, VisionRouter, VisionRouterConfig, VisionTier,
    };

    fn test_config() -> VisionRouterConfig {
        VisionRouterConfig {
            api_key: String::new(),
            selected_model: Some("selected/vision".to_string()),
            free_models: vec!["free/one".to_string(), "selected/vision".to_string()],
            paid_models: vec!["paid/one".to_string()],
            deep_models: vec!["deep/one".to_string()],
            use_grid_overlay: true,
            allow_paid_fallback: true,
        }
    }

    #[test]
    fn selected_model_runs_before_deduplicated_fallbacks() {
        assert_eq!(
            candidate_models(&test_config(), VisionTier::Fast),
            vec!["selected/vision", "free/one", "paid/one"]
        );
    }

    #[test]
    fn vision_catalog_filters_for_image_input_and_labels_zero_cost() {
        let vision_model = ModelEntry {
            id: "vision/model".to_string(),
            name: None,
            context_length: None,
            architecture: Some(ModelArchitecture {
                input_modalities: vec!["text".to_string(), "image".to_string()],
            }),
            pricing: Some(ModelPricing {
                prompt: Some("0.0000000".to_string()),
                completion: Some("0".to_string()),
            }),
        };
        let text_model = ModelEntry {
            id: "text/model".to_string(),
            name: None,
            context_length: None,
            architecture: Some(ModelArchitecture {
                input_modalities: vec!["text".to_string()],
            }),
            pricing: None,
        };

        assert!(supports_image_input(&vision_model));
        assert!(!supports_image_input(&text_model));
        assert!(is_zero_price(Some("0.0000000")));
        assert!(!is_zero_price(Some("0.000001")));
    }

    #[test]
    fn model_cooldowns_can_be_cleared() {
        let router = VisionRouter::new(test_config()).unwrap();
        router.set_cooldown("vision/model", 600).unwrap();

        router.clear_cooldowns().unwrap();

        assert!(!router.is_in_cooldown("vision/model").unwrap());
    }
}
