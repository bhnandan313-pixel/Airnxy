use crate::grounding::{
    apply_coordinate_grid, crop_zoom_region, jpeg_to_data_url, to_grounded_element,
    GroundingResult, RawVisionResponse,
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";

#[derive(Debug, Clone)]
pub struct VisionRouterConfig {
    pub api_key: String,
    pub fast_models: Vec<String>,
    pub deep_models: Vec<String>,
    pub use_grid_overlay: bool,
}

impl VisionRouterConfig {
    pub fn from_env() -> Result<Self, String> {
        let api_key = std::env::var("OPENROUTER_API_KEY")
            .map_err(|_| "Missing OPENROUTER_API_KEY in environment or .env".to_string())?;

        let primary_fast = std::env::var("AIRNXY_VISION_FAST_MODEL")
            .unwrap_or_else(|_| "google/gemini-2.5-flash".to_string());
        let primary_deep = std::env::var("AIRNXY_VISION_DEEP_MODEL")
            .unwrap_or_else(|_| "anthropic/claude-sonnet-4".to_string());

        Ok(Self {
            api_key,
            fast_models: vec![primary_fast, "qwen/qwen2.5-vl-72b-instruct".to_string()],
            deep_models: vec![primary_deep, "openai/gpt-4o".to_string()],
            use_grid_overlay: true,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub enum VisionTier {
    Fast,
    Precision,
}

#[derive(Serialize)]
struct OpenRouterRequest {
    model: String,
    models: Vec<String>,
    provider: ProviderPrefs,
    temperature: f32,
    response_format: ResponseFormat,
    messages: Vec<Message>,
}

#[derive(Serialize)]
struct ProviderPrefs {
    sort: &'static str,
}

#[derive(Serialize)]
struct ResponseFormat {
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct Message {
    role: &'static str,
    content: serde_json::Value,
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

pub struct VisionRouter {
    client: Client,
    config: VisionRouterConfig,
}

impl VisionRouter {
    pub fn new(config: VisionRouterConfig) -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
        Ok(Self { client, config })
    }

    pub fn from_env() -> Result<Self, String> {
        Self::new(VisionRouterConfig::from_env()?)
    }

    /// Locates UI elements matching `query` on a RAM JPEG screenshot.
    /// If `zoom_precision` is true, runs Fast Tier first, then crops a 2x zoom region
    /// around the top hit and refines with the Precision Tier.
    pub async fn locate_on_screen(
        &self,
        jpeg_bytes: &[u8],
        orig_width: u32,
        orig_height: u32,
        query: &str,
        zoom_precision: bool,
    ) -> Result<GroundingResult, String> {
        let frame_for_fast = if self.config.use_grid_overlay {
            apply_coordinate_grid(jpeg_bytes, 82)?
        } else {
            jpeg_bytes.to_vec()
        };

        let (mut parsed, mut model_used) = self
            .call_openrouter(&frame_for_fast, query, VisionTier::Fast, false)
            .await?;

        let mut zoom_refined = false;

        if zoom_precision {
            if let Some(coarse) = parsed.elements.first().cloned() {
                let (cropped_jpeg, crop_window) =
                    crop_zoom_region(jpeg_bytes, coarse.x, coarse.y, 88)?;
                let cropped_with_grid = if self.config.use_grid_overlay {
                    apply_coordinate_grid(&cropped_jpeg, 88)?
                } else {
                    cropped_jpeg
                };

                if let Ok((refined, deep_model)) = self
                    .call_openrouter(&cropped_with_grid, query, VisionTier::Precision, true)
                    .await
                {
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

    async fn call_openrouter(
        &self,
        jpeg_bytes: &[u8],
        query: &str,
        tier: VisionTier,
        is_zoomed_crop: bool,
    ) -> Result<(RawVisionResponse, String), String> {
        let models = match tier {
            VisionTier::Fast => &self.config.fast_models,
            VisionTier::Precision => &self.config.deep_models,
        };
        let primary = models
            .first()
            .cloned()
            .ok_or_else(|| "No vision models configured".to_string())?;

        let system_prompt = concat!(
            "You are Airnxy's UI grounding engine. Locate the exact UI target(s) requested by the user.\n",
            "Coordinate system: normalized [0..1000] where (0,0) is top-left and (1000,1000) is bottom-right. ",
            "Faint cyan grid lines are spaced every 100 units (100, 200, ..., 900) to aid precision.\n",
            "Return ONLY valid JSON matching this exact schema:\n",
            "{\n",
            "  \"active_app\": \"string\",\n",
            "  \"screen_summary\": \"short 1-sentence summary\",\n",
            "  \"elements\": [\n",
            "    { \"id\": \"el_1\", \"label\": \"exact UI label\", \"x\": 500, \"y\": 250, \"bbox\": [480, 235, 520, 265] }\n",
            "  ]\n",
            "}\n",
            "Place (x, y) at the exact clickable center of the target. If not visible, return an empty elements array."
        );

        let user_text = if is_zoomed_crop {
            format!(
                "This is a 2x zoomed crop around the candidate area. Return the exact center (x, y) and bbox in [0..1000] of this cropped image for: {query}"
            )
        } else {
            format!("Locate this UI target on screen: {query}")
        };

        let payload = OpenRouterRequest {
            model: primary.clone(),
            models: models.clone(),
            provider: ProviderPrefs { sort: "latency" },
            temperature: 0.0,
            response_format: ResponseFormat { kind: "json_object" },
            messages: vec![
                Message {
                    role: "system",
                    content: serde_json::Value::String(system_prompt.to_string()),
                },
                Message {
                    role: "user",
                    content: serde_json::json!([
                        { "type": "text", "text": user_text },
                        {
                            "type": "image_url",
                            "image_url": { "url": jpeg_to_data_url(jpeg_bytes) }
                        }
                    ]),
                },
            ],
        };

        let resp = self
            .client
            .post(OPENROUTER_URL)
            .bearer_auth(&self.config.api_key)
            .header("HTTP-Referer", "https://airnxy.local")
            .header("X-Title", "Airnxy Desktop Agent")
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("OpenRouter request failed: {e}"))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(format!("OpenRouter HTTP {status}: {body}"));
        }

        let api_res: OpenRouterResponse = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse OpenRouter envelope: {e}"))?;

        let raw_text = api_res
            .choices
            .first()
            .and_then(|c| c.message.content.as_deref())
            .ok_or_else(|| "OpenRouter returned empty completion content".to_string())?;

        let clean_json = strip_markdown_fences(raw_text);
        let parsed: RawVisionResponse = serde_json::from_str(clean_json)
            .map_err(|e| format!("Invalid Vision JSON ({e}): {clean_json}"))?;

        let used_model = api_res.model.unwrap_or(primary);
        Ok((parsed, used_model))
    }
}

/// Strips optional ```json ... ``` wrappers if a fallback model emits Markdown.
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
