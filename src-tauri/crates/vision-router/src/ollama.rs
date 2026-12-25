use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{imageops::FilterType, DynamicImage, ImageFormat};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Cursor;
use std::time::{Duration, Instant};

const DEFAULT_OLLAMA_URL: &str = "http://127.0.0.1:11434";
const DEFAULT_VISION_MODEL: &str = "qwen3.5:4b";
const DEFAULT_NUM_CTX: u32 = 4096;
const DEFAULT_MAX_IMAGE_DIM: u32 = 768;
const PREFLIGHT_TIMEOUT_MS: u64 = 250;
const INFERENCE_TIMEOUT_SECS: u64 = 15;

#[derive(Debug, Clone)]
pub struct OllamaVisionConfig {
    pub base_url: String,
    pub model: String,
    pub num_ctx: u32,
    pub max_image_dim: u32,
    pub keep_alive: String,
    pub enabled: bool,
}

impl OllamaVisionConfig {
    pub fn from_env() -> Self {
        let enabled = std::env::var("AIRNXY_VISION_LOCAL_FIRST")
            .map(|v| !matches!(v.to_lowercase().as_str(), "0" | "false" | "off"))
            .unwrap_or(true);

        let base_url = std::env::var("AIRNXY_OLLAMA_URL")
            .unwrap_or_else(|_| DEFAULT_OLLAMA_URL.to_string())
            .trim_end_matches('/')
            .to_string();

        let model = std::env::var("AIRNXY_OLLAMA_VISION_MODEL")
            .unwrap_or_else(|_| DEFAULT_VISION_MODEL.to_string());

        let num_ctx = std::env::var("AIRNXY_OLLAMA_NUM_CTX")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(DEFAULT_NUM_CTX);

        let max_image_dim = std::env::var("AIRNXY_OLLAMA_MAX_DIM")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(DEFAULT_MAX_IMAGE_DIM);

        Self {
            base_url,
            model,
            num_ctx,
            max_image_dim,
            keep_alive: "10m".to_string(),
            enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GroundedTarget {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub found: bool,
}

#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    models: Vec<OllamaModelEntry>,
}

#[derive(Debug, Deserialize)]
struct OllamaModelEntry {
    name: String,
}

#[derive(Debug, Deserialize)]
struct OllamaChatResponse {
    message: OllamaChatMessage,
}

#[derive(Debug, Deserialize)]
struct OllamaChatMessage {
    content: String,
}

#[derive(Clone)]
pub struct OllamaVisionProvider {
    client: Client,
    preflight_client: Client,
    config: OllamaVisionConfig,
}

impl OllamaVisionProvider {
    pub fn new(config: OllamaVisionConfig) -> Result<Self, String> {
        let client = Client::builder()
            .pool_max_idle_per_host(4)
            .timeout(Duration::from_secs(INFERENCE_TIMEOUT_SECS))
            .build()
            .map_err(|e| format!("failed to build ollama http client: {e}"))?;

        let preflight_client = Client::builder()
            .timeout(Duration::from_millis(PREFLIGHT_TIMEOUT_MS))
            .build()
            .map_err(|e| format!("failed to build ollama preflight client: {e}"))?;

        Ok(Self {
            client,
            preflight_client,
            config,
        })
    }

    pub fn from_env() -> Result<Self, String> {
        Self::new(OllamaVisionConfig::from_env())
    }

    pub fn config(&self) -> &OllamaVisionConfig {
        &self.config
    }

    /// Fast 250ms check verifying Ollama is reachable and the configured vision model is pulled.
    pub async fn is_ready(&self) -> bool {
        if !self.config.enabled {
            return false;
        }

        let url = format!("{}/api/tags", self.config.base_url);
        let Ok(resp) = self.preflight_client.get(&url).send().await else {
            return false;
        };
        if !resp.status().is_success() {
            return false;
        }

        let Ok(tags) = resp.json::<OllamaTagsResponse>().await else {
            return false;
        };

        let wanted = self.config.model.as_str();
        tags.models
            .iter()
            .any(|m| m.name == wanted || m.name.starts_with(&format!("{wanted}:")))
    }

    /// Downscales image to max_image_dim on the longest side using fast bilinear filtering,
    /// encodes to PNG (keeps UI text crisp at 768px), and returns Base64.
    pub fn prepare_image_base64(&self, image: &DynamicImage) -> Result<String, String> {
        let dim = self.config.max_image_dim.max(256);
        let resized = if image.width() > dim || image.height() > dim {
            image.resize(dim, dim, FilterType::Triangle)
        } else {
            image.clone()
        };

        let mut buf = Vec::with_capacity(64 * 1024);
        resized
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .map_err(|e| format!("failed to encode downscaled png: {e}"))?;

        Ok(STANDARD.encode(&buf))
    }

    /// Fast single-shot UI element grounding returning normalized [0..1000] coordinates.
    pub async fn locate_target(
        &self,
        image: &DynamicImage,
        target_description: &str,
    ) -> Result<(GroundedTarget, u128), String> {
        let start = Instant::now();
        let img_b64 = self.prepare_image_base64(image)?;

        let prompt = format!(
            "Locate the UI element matching: \"{target_description}\".\n\
             Return ONLY valid JSON with normalized coordinates in the [0, 1000] range \
             where (0, 0) is top-left and (1000, 1000) is bottom-right:\n\
             {{\"found\": true, \"x\": 500, \"y\": 500, \"confidence\": 0.95, \"label\": \"short name\"}}\n\
             If the element is not visible, return {{\"found\": false, \"x\": 0, \"y\": 0, \"confidence\": 0.0, \"label\": \"\"}}."
        );

        let raw_content = self.chat_vision(&img_b64, &prompt, true, 128).await?;
        let parsed = parse_grounded_target(&raw_content)?;
        let elapsed_ms = start.elapsed().as_millis();

        Ok((parsed, elapsed_ms))
    }

    /// General vision query (used for screen description or fallback inspection).
    pub async fn describe_image(
        &self,
        image: &DynamicImage,
        prompt: &str,
    ) -> Result<(String, u128), String> {
        let start = Instant::now();
        let img_b64 = self.prepare_image_base64(image)?;
        let text = self.chat_vision(&img_b64, prompt, false, 256).await?;
        Ok((text, start.elapsed().as_millis()))
    }

    async fn chat_vision(
        &self,
        img_base64: &str,
        prompt: &str,
        json_mode: bool,
        num_predict: u32,
    ) -> Result<String, String> {
        let url = format!("{}/api/chat", self.config.base_url);

        let mut payload = json!({
            "model": self.config.model,
            "stream": false,
            "think": false,
            "keep_alive": self.config.keep_alive,
            "options": {
                "num_ctx": self.config.num_ctx,
                "num_predict": num_predict,
                "temperature": 0.0
            },
            "messages": [
                {
                    "role": "user",
                    "content": prompt,
                    "images": [img_base64]
                }
            ]
        });

        if json_mode {
            payload["format"] = json!("json");
        }

        let resp = self
            .client
            .post(&url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("ollama request failed: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(format!("ollama returned HTTP {status}: {body}"));
        }

        let parsed: OllamaChatResponse = resp
            .json()
            .await
            .map_err(|e| format!("failed to decode ollama response: {e}"))?;

        Ok(parsed.message.content)
    }
}

/// Parses and NaN-safely clamps coordinates into Airnxy's [0..1000] space.
pub fn parse_grounded_target(raw: &str) -> Result<GroundedTarget, String> {
    let trimmed = raw.trim();
    let json_slice = extract_json_object(trimmed).unwrap_or(trimmed);

    let mut target: GroundedTarget = serde_json::from_str(json_slice).map_err(|e| {
        format!(
            "invalid grounding json from ollama ({e}): {}",
            crate::grounding::preview_chars(raw, 160)
        )
    })?;

    target.x = if target.x.is_finite() {
        target.x.clamp(0.0, 1000.0)
    } else {
        0.0
    };
    target.y = if target.y.is_finite() {
        target.y.clamp(0.0, 1000.0)
    } else {
        0.0
    };
    target.confidence = if target.confidence.is_finite() {
        target.confidence.clamp(0.0, 1.0)
    } else {
        0.0
    };

    Ok(target)
}

fn extract_json_object(input: &str) -> Option<&str> {
    crate::grounding::extract_json_object(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use serde_json::Value;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn clamps_out_of_range_and_parses_wrapped_json() {
        let raw = "```json\n{\"found\": true, \"x\": 1450.5, \"y\": -12.0, \"confidence\": 1.4, \"label\": \"Submit\"}\n```";
        let target = parse_grounded_target(raw).expect("should parse");
        assert!(target.found);
        assert_eq!(target.x, 1000.0);
        assert_eq!(target.y, 0.0);
        assert_eq!(target.confidence, 1.0);
        assert_eq!(target.label, "Submit");
    }

    #[test]
    fn downscales_large_frame_within_768px() {
        let provider = OllamaVisionProvider::new(OllamaVisionConfig {
            base_url: DEFAULT_OLLAMA_URL.to_string(),
            model: DEFAULT_VISION_MODEL.to_string(),
            num_ctx: 4096,
            max_image_dim: 768,
            keep_alive: "10m".to_string(),
            enabled: true,
        })
        .expect("provider");

        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(1920, 1080, Rgba([0, 0, 0, 255])));
        let b64 = provider.prepare_image_base64(&img).expect("encode");
        let decoded_bytes = STANDARD.decode(b64).expect("decode b64");
        let decoded = image::load_from_memory(&decoded_bytes).expect("load png");
        assert_eq!(decoded.width(), 768);
        assert_eq!(decoded.height(), 432);
    }

    #[tokio::test]
    async fn verifies_preflight_and_non_thinking_chat_payload_against_local_mock() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");

        let server = tokio::spawn(async move {
            // 1. Handle GET /api/tags preflight
            let (mut sock1, _) = listener.accept().await.expect("accept tags");
            let mut buf1 = vec![0u8; 2048];
            let _ = sock1.read(&mut buf1).await.expect("read tags");
            let tags_body = r#"{"models":[{"name":"qwen3.5:4b"}]}"#;
            let tags_resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                tags_body.len(),
                tags_body
            );
            sock1
                .write_all(tags_resp.as_bytes())
                .await
                .expect("write tags");

            // 2. Handle POST /api/chat grounding inference
            let (mut sock2, _) = listener.accept().await.expect("accept chat");
            let mut raw_req = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = sock2.read(&mut chunk).await.expect("read chat");
                if n == 0 {
                    break;
                }
                raw_req.extend_from_slice(&chunk[..n]);
                if let Some(hdr_end) = raw_req
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map(|p| p + 4)
                {
                    let headers = String::from_utf8_lossy(&raw_req[..hdr_end]);
                    let content_len = headers
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if raw_req.len() >= hdr_end + content_len {
                        let json_body: Value =
                            serde_json::from_slice(&raw_req[hdr_end..hdr_end + content_len])
                                .expect("valid chat json");
                        assert_eq!(json_body["model"], "qwen3.5:4b");
                        assert_eq!(json_body["think"], false);
                        assert_eq!(json_body["format"], "json");
                        assert_eq!(json_body["keep_alive"], "10m");
                        assert_eq!(json_body["options"]["num_ctx"], 4096);
                        assert_eq!(json_body["options"]["num_predict"], 128);
                        break;
                    }
                }
            }

            let chat_body = r#"{"message":{"content":"{\"found\":true,\"x\":625.0,\"y\":340.0,\"confidence\":0.97,\"label\":\"Save\"}"}}"#;
            let chat_resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                chat_body.len(),
                chat_body
            );
            sock2
                .write_all(chat_resp.as_bytes())
                .await
                .expect("write chat");
        });

        let provider = OllamaVisionProvider::new(OllamaVisionConfig {
            base_url: format!("http://{addr}"),
            model: "qwen3.5:4b".to_string(),
            num_ctx: 4096,
            max_image_dim: 768,
            keep_alive: "10m".to_string(),
            enabled: true,
        })
        .expect("provider");

        assert!(provider.is_ready().await);
        let img =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(640, 360, Rgba([12, 24, 48, 255])));
        let (grounded, _ms) = provider
            .locate_target(&img, "Save button")
            .await
            .expect("locate");
        assert!(grounded.found);
        assert_eq!(grounded.x, 625.0);
        assert_eq!(grounded.y, 340.0);
        assert_eq!(grounded.label, "Save");

        server.await.expect("server task");
    }
}
