use crate::grounding::{
    apply_coordinate_grid, crop_zoom_region, extract_json_object, jpeg_to_data_url, preview_chars,
    to_grounded_element, GroundingResult, RawUiElement, RawVisionResponse,
};
use crate::ollama::{OllamaVisionConfig, OllamaVisionProvider};
use llm_providers::{ChatRequest, ProviderRegistry};
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;

pub struct VisionRouter {
    ollama: Option<OllamaVisionProvider>,
    sync_ollama_from_registry: bool,
    providers: Arc<ProviderRegistry>,
    use_grid_overlay: bool,
}

impl VisionRouter {
    pub fn new(providers: Arc<ProviderRegistry>) -> Self {
        let mut router = Self::with_ollama(providers, OllamaVisionProvider::from_env().ok());
        router.sync_ollama_from_registry = true;
        router
    }

    pub fn with_ollama(
        providers: Arc<ProviderRegistry>,
        ollama: Option<OllamaVisionProvider>,
    ) -> Self {
        let use_grid_overlay = std::env::var("AIRNXY_VISION_GRID")
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        Self {
            ollama,
            sync_ollama_from_registry: false,
            providers,
            use_grid_overlay,
        }
    }

    pub fn ollama(&self) -> Option<&OllamaVisionProvider> {
        self.ollama.as_ref()
    }

    fn effective_ollama(&self) -> Option<OllamaVisionProvider> {
        if self.sync_ollama_from_registry {
            if let Some(cfg) = self.providers.ollama_config() {
                let mut env_cfg = OllamaVisionConfig::from_env();
                env_cfg.enabled = env_cfg.enabled && cfg.enabled;
                if !cfg.base_url.trim().is_empty() {
                    env_cfg.base_url = cfg.base_url.trim().trim_end_matches('/').to_string();
                }
                if !cfg.vision_model.trim().is_empty() {
                    env_cfg.model = cfg.vision_model.trim().to_string();
                }
                if let Ok(live) = OllamaVisionProvider::new(env_cfg) {
                    return Some(live);
                }
            }
        }
        self.ollama.clone()
    }

    #[allow(clippy::too_many_arguments)]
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
        // 1. Local-first Tier 3 fast path via Ollama (250ms preflight guard)
        if let Some(ollama) = self.effective_ollama() {
            if ollama.is_ready().await {
                match self
                    .try_locate_via_ollama(
                        &ollama,
                        &jpeg_bytes,
                        origin_x,
                        origin_y,
                        orig_width,
                        orig_height,
                        query,
                        zoom_precision,
                    )
                    .await
                {
                    Ok(Some(local_result)) => return Ok(local_result),
                    Ok(None) => {
                        tracing::warn!(
                            model = %ollama.config().model,
                            query = %query,
                            "Local Ollama vision returned found=false; falling through to cloud vision cascade"
                        );
                    }
                    Err(err) => {
                        tracing::warn!(
                            model = %ollama.config().model,
                            error = %err,
                            "Local Ollama vision failed; falling through to cloud vision cascade"
                        );
                    }
                }
            } else if ollama.config().enabled {
                tracing::warn!(
                    base_url = %ollama.config().base_url,
                    model = %ollama.config().model,
                    "Local Ollama vision not ready during 250ms preflight; falling through to cloud vision cascade"
                );
            }
        }

        // 2. Cloud fallback cascade (GitHub Copilot Vision / OpenRouter Free -> Paid)
        let cloud_started = Instant::now();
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

        let (mut parsed, mut provider_used, mut model_used) =
            self.run_vision_pass(&frame_for_fast, query, false).await?;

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
                        tracing::warn!("2x zoom refinement skipped: {err}");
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
            latency_ms: cloud_started.elapsed().as_millis() as u64,
            elements,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn try_locate_via_ollama(
        &self,
        ollama: &OllamaVisionProvider,
        jpeg_bytes: &[u8],
        origin_x: i32,
        origin_y: i32,
        orig_width: u32,
        orig_height: u32,
        query: &str,
        zoom_precision: bool,
    ) -> Result<Option<GroundingResult>, String> {
        let raw_owned = jpeg_bytes.to_vec();
        let decoded_frame = tokio::task::spawn_blocking(move || {
            image::load_from_memory(&raw_owned)
                .map_err(|e| format!("Failed decoding frame for local Ollama vision: {e}"))
        })
        .await
        .map_err(|e| format!("Ollama frame decode task failed: {e}"))??;

        let (coarse_target, coarse_ms) = ollama.locate_target(&decoded_frame, query).await?;
        if !coarse_target.found {
            return Ok(None);
        }

        let mut final_x = coarse_target.x as f32;
        let mut final_y = coarse_target.y as f32;
        let mut final_label = if coarse_target.label.trim().is_empty() {
            query.to_string()
        } else {
            coarse_target.label
        };
        let mut total_latency_ms = coarse_ms as u64;
        let mut zoom_refined = false;

        if zoom_precision {
            let raw_for_crop = jpeg_bytes.to_vec();
            let cx = final_x;
            let cy = final_y;
            let crop_res = tokio::task::spawn_blocking(move || {
                let (cropped_jpeg, crop_window) =
                    crop_zoom_region(&raw_for_crop, cx, cy, false, 90)?;
                let cropped_img = image::load_from_memory(&cropped_jpeg)
                    .map_err(|e| format!("Failed decoding 2x zoom crop for Ollama: {e}"))?;
                Ok::<_, String>((cropped_img, crop_window))
            })
            .await
            .map_err(|e| format!("Ollama zoom crop task failed: {e}"))?;

            match crop_res {
                Ok((cropped_img, crop_window)) => {
                    let zoom_query = format!("2x zoomed crop — exact center of: {query}");
                    match ollama.locate_target(&cropped_img, &zoom_query).await {
                        Ok((refined_target, zoom_ms)) if refined_target.found => {
                            let (full_x, full_y) = crop_window
                                .remap_point(refined_target.x as f32, refined_target.y as f32);
                            final_x = full_x;
                            final_y = full_y;
                            if !refined_target.label.trim().is_empty() {
                                final_label = refined_target.label;
                            }
                            total_latency_ms = total_latency_ms.saturating_add(zoom_ms as u64);
                            zoom_refined = true;
                        }
                        Ok((_, zoom_ms)) => {
                            total_latency_ms = total_latency_ms.saturating_add(zoom_ms as u64);
                            tracing::warn!(
                                "Ollama 2x zoom pass returned found=false; keeping coarse coordinates"
                            );
                        }
                        Err(err) => {
                            tracing::warn!("Ollama 2x zoom refinement skipped: {err}");
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!("Ollama 2x zoom crop skipped: {err}");
                }
            }
        }

        let grounded = to_grounded_element(
            RawUiElement {
                id: "el_1".to_string(),
                label: final_label,
                x: final_x,
                y: final_y,
                bbox: None,
            },
            origin_x,
            origin_y,
            orig_width,
            orig_height,
        );

        let model_used = ollama.config().model.clone();
        Ok(Some(GroundingResult {
            active_app: "Desktop".to_string(),
            screen_summary: format!("Grounded locally via Ollama ({model_used})"),
            provider_used: "Ollama (Local)".to_string(),
            model_used,
            zoom_refined,
            latency_ms: total_latency_ms,
            elements: vec![grounded],
        }))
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
            format!(
                "Vision provider did not return JSON: {}",
                preview_chars(raw_text, 160)
            )
        })?;

        let parsed: RawVisionResponse =
            serde_json::from_str(json_slice).map_err(|e| format!("Malformed Vision JSON ({e})"))?;

        Ok((
            parsed,
            response.provider_used.display_label().to_string(),
            response.model_used,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::VisionRouter;
    use crate::ollama::{OllamaVisionConfig, OllamaVisionProvider};
    use image::{codecs::jpeg::JpegEncoder, Rgb, RgbImage};
    use llm_providers::ProviderRegistry;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn sample_jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = RgbImage::from_pixel(w, h, Rgb([20, 30, 45]));
        let mut buf = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut buf, 80);
        enc.encode(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .expect("jpeg encode");
        buf
    }

    #[tokio::test]
    async fn local_ollama_runs_coarse_and_2x_zoom_without_touching_cloud() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let server = tokio::spawn(async move {
            // 1. GET /api/tags
            let (mut s1, _) = listener.accept().await.expect("accept 1");
            let mut b1 = [0u8; 1024];
            let _ = s1.read(&mut b1).await;
            let tags = r#"{"models":[{"name":"qwen3.5:4b"}]}"#;
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                tags.len(),
                tags
            );
            s1.write_all(r1.as_bytes()).await.expect("write 1");

            // 2. Coarse POST /api/chat -> (500, 500)
            let (mut s2, _) = listener.accept().await.expect("accept 2");
            let mut b2 = vec![0u8; 65536];
            let _ = s2.read(&mut b2).await;
            let coarse = r#"{"message":{"content":"{\"found\":true,\"x\":500,\"y\":500,\"confidence\":0.9,\"label\":\"Run\"}"}}"#;
            let r2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                coarse.len(),
                coarse
            );
            s2.write_all(r2.as_bytes()).await.expect("write 2");

            // 3. 2x Zoom POST /api/chat -> (600, 400) inside [250..750] crop -> remaps to (550, 450)
            let (mut s3, _) = listener.accept().await.expect("accept 3");
            let mut b3 = vec![0u8; 65536];
            let _ = s3.read(&mut b3).await;
            let refined = r#"{"message":{"content":"{\"found\":true,\"x\":600,\"y\":400,\"confidence\":0.98,\"label\":\"Run Button\"}"}}"#;
            let r3 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                refined.len(),
                refined
            );
            s3.write_all(r3.as_bytes()).await.expect("write 3");
        });

        let ollama = OllamaVisionProvider::new(OllamaVisionConfig {
            base_url: format!("http://{addr}"),
            model: "qwen3.5:4b".to_string(),
            num_ctx: 4096,
            max_image_dim: 768,
            keep_alive: "10m".to_string(),
            enabled: true,
        })
        .expect("ollama");

        let providers = Arc::new(ProviderRegistry::from_env().expect("registry"));
        let router = VisionRouter::with_ollama(providers, Some(ollama));

        let res = router
            .locate_on_screen(sample_jpeg(1000, 1000), 0, 0, 1000, 1000, "Run", true)
            .await
            .expect("grounded");

        assert_eq!(res.provider_used, "Ollama (Local)");
        assert_eq!(res.model_used, "qwen3.5:4b");
        assert!(res.zoom_refined);
        assert_eq!(res.elements.len(), 1);
        assert_eq!(res.elements[0].label, "Run Button");
        assert!((res.elements[0].norm_x - 550.0).abs() < 1.0);
        assert!((res.elements[0].norm_y - 450.0).abs() < 1.0);

        server.await.expect("server");
    }
}
