use crate::grounding::{
    apply_coordinate_grid, crop_zoom_region, extract_json_object, jpeg_to_data_url,
    to_grounded_element, GroundingResult, RawVisionResponse,
};
use llm_providers::{ChatRequest, ProviderRegistry};
use serde_json::json;
use std::sync::Arc;

pub struct VisionRouter {
    providers: Arc<ProviderRegistry>,
    use_grid_overlay: bool,
}

impl VisionRouter {
    pub fn new(providers: Arc<ProviderRegistry>) -> Self {
        let use_grid_overlay = std::env::var("AIRNXY_VISION_GRID")
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        Self {
            providers,
            use_grid_overlay,
        }
    }

    pub async fn locate_on_screen(
        &self,
        jpeg_bytes: Vec<u8>,
        origin_x: i32,
        origin_y: i32,
        orig_width: u32,
        orig_height: u32,
        query: &str,
        zoom_precision: bool,
    ) -> Result<GroundingResult, String> {
        let use_grid = self.use_grid_overlay;
        let raw_for_grid = jpeg_bytes.clone();
        let frame_for_fast = tokio::task::spawn_blocking(move || {
            if use_grid {
                apply_coordinate_grid(&raw_for_grid, 82)
            } else {
                Ok(raw_for_grid)
            }
        })
        .await
        .map_err(|e| format!("Vision preprocessing task failed: {e}"))??;

        let (mut parsed, mut provider_used, mut model_used) = self
            .run_vision_pass(&frame_for_fast, query, false)
            .await?;

        let mut zoom_refined = false;
        if zoom_precision {
            if let Some(coarse) = parsed.elements.first().cloned() {
                let raw_for_crop = jpeg_bytes;
                let (cropped_jpeg, crop_window) = tokio::task::spawn_blocking(move || {
                    crop_zoom_region(&raw_for_crop, coarse.x, coarse.y, use_grid, 88)
                })
                .await
                .map_err(|e| format!("Vision zoom crop task failed: {e}"))??;

                match self.run_vision_pass(&cropped_jpeg, query, true).await {
                    Ok((refined, deep_provider, deep_model)) => {
                        if let Some(mut best) = refined.elements.into_iter().next() {
                            let (full_x, full_y) = crop_window.remap_point(best.x, best.y);
                            best.x = full_x;
                            best.y = full_y;
                            best.bbox = best.bbox.map(|b| crop_window.remap_bbox(b));
                            parsed.elements[0] = best;
                            provider_used = deep_provider;
                            model_used = deep_model;
                            zoom_refined = true;
                        }
                    }
                    Err(err) => {
                        eprintln!("[vision-router] 2x zoom refinement skipped: {err}");
                    }
                }
            }
        }

        let elements = parsed
            .elements
            .into_iter()
            .map(|el| to_grounded_element(el, origin_x, origin_y, orig_width, orig_height))
            .collect();

        Ok(GroundingResult {
            active_app: parsed.active_app,
            screen_summary: parsed.screen_summary,
            provider_used,
            model_used,
            zoom_refined,
            elements,
        })
    }

    async fn run_vision_pass(
        &self,
        jpeg_bytes: &[u8],
        query: &str,
        is_zoomed_crop: bool,
    ) -> Result<(RawVisionResponse, String, String), String> {
        let grid_hint = if self.use_grid_overlay {
            "A subtle 10x10 cyan reference grid is drawn every 100 units (100..900) along X and Y.\n"
        } else {
            ""
        };

        let system_prompt = format!(
            "You are Airnxy's UI grounding engine. Locate the requested UI target(s).\n\
             Coordinates are normalized [0..1000] where (0,0) is top-left and (1000,1000) is bottom-right.\n\
             {grid_hint}\
             Return ONLY valid JSON: {{\"active_app\":\"...\",\"screen_summary\":\"...\",\"elements\":[{{\"id\":\"el_1\",\"label\":\"...\",\"x\":500,\"y\":250,\"bbox\":[480,235,520,265]}}]}}"
        );

        let user_text = if is_zoomed_crop {
            format!("2x zoomed crop. Return exact center (x, y) in [0..1000] for: {query}")
        } else {
            format!("Locate this UI target on screen: {query}")
        };

        let request = ChatRequest {
            messages: vec![
                json!({ "role": "system", "content": system_prompt }),
                json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": user_text },
                        { "type": "image_url", "image_url": { "url": jpeg_to_data_url(jpeg_bytes) } }
                    ]
                }),
            ],
            tools: vec![],
            temperature: 0.0,
            is_vision: true,
            prefer_precision_model: is_zoomed_crop,
        };

        let response = self.providers.chat(request).await?;
        let raw_text = response
            .message
            .content
            .as_deref()
            .ok_or_else(|| "Vision provider returned empty content".to_string())?;

        let json_slice = extract_json_object(raw_text).ok_or_else(|| {
            format!("Vision provider did not return JSON: {}", &raw_text[..raw_text.len().min(160)])
        })?;

        let parsed: RawVisionResponse = serde_json::from_str(json_slice)
            .map_err(|e| format!("Malformed Vision JSON ({e})"))?;

        Ok((
            parsed,
            response.provider_used.display_label().to_string(),
            response.model_used,
        ))
    }
}