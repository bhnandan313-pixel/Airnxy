use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, RgbaImage};
use serde::Serialize;
use xcap::Monitor;

pub fn primary_monitor_size() -> (u32, u32) {
    Monitor::all()
        .ok()
        .and_then(|monitors| monitors.into_iter().find(|monitor| monitor.is_primary()))
        .map(|monitor| (monitor.width(), monitor.height()))
        .unwrap_or((1920, 1080))
}

pub fn primary_monitor_geometry() -> ((i32, i32), (u32, u32)) {
    Monitor::all()
        .ok()
        .and_then(|monitors| monitors.into_iter().find(|monitor| monitor.is_primary()))
        .map(|monitor| {
            (
                (monitor.x(), monitor.y()),
                (monitor.width(), monitor.height()),
            )
        })
        .unwrap_or(((0, 0), (1920, 1080)))
}

const TARGET_MAX_W: u32 = 1280;
const TARGET_MAX_H: u32 = 720;
const DIFF_THUMB_W: u32 = 64;
const DIFF_THUMB_H: u32 = 36;

pub struct CapturedFrame {
    pub jpeg_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub orig_width: u32,
    pub orig_height: u32,
    pub diff_score: f32,
    pub changed: bool,
}

impl CapturedFrame {
    /// Ready to pass straight into OpenRouter Vision in Phase 3.
    pub fn to_data_url(&self) -> String {
        format!(
            "data:image/jpeg;base64,{}",
            STANDARD.encode(&self.jpeg_bytes)
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CaptureMeta {
    pub width: u32,
    pub height: u32,
    pub orig_width: u32,
    pub orig_height: u32,
    pub jpeg_bytes_len: usize,
    pub diff_score: f32,
    pub changed: bool,
}

pub struct ScreenCapturer {
    last_luma_thumb: Option<Vec<u8>>,
    diff_threshold: f32,
    jpeg_quality: u8,
}

impl Default for ScreenCapturer {
    fn default() -> Self {
        Self::new(0.015, 80)
    }
}

impl ScreenCapturer {
    pub fn new(diff_threshold: f32, jpeg_quality: u8) -> Self {
        Self {
            last_luma_thumb: None,
            diff_threshold,
            jpeg_quality,
        }
    }

    /// Captures the primary display into RAM (never written to disk).
    pub fn capture_primary(&mut self) -> Result<CapturedFrame, String> {
        let monitors = Monitor::all().map_err(|e| format!("Failed to list monitors: {e}"))?;
        let primary = monitors
            .into_iter()
            .find(|m| m.is_primary())
            .ok_or_else(|| "No primary monitor found".to_string())?;

        let raw_capture = primary
            .capture_image()
            .map_err(|e| format!("Screen capture failed: {e}"))?;

        let orig_width = raw_capture.width();
        let orig_height = raw_capture.height();

        let rgba = RgbaImage::from_raw(orig_width, orig_height, raw_capture.into_raw())
            .ok_or_else(|| "Failed to build RGBA image buffer".to_string())?;

        let dynamic = DynamicImage::ImageRgba8(rgba);

        // Fast 64x36 grayscale thumbnail for perceptual pixel-diff (Δ)
        let thumb = dynamic
            .resize_exact(DIFF_THUMB_W, DIFF_THUMB_H, FilterType::Nearest)
            .into_luma8()
            .into_raw();

        let diff_score = match &self.last_luma_thumb {
            Some(prev) if prev.len() == thumb.len() => {
                let total_delta: u64 = prev
                    .iter()
                    .zip(thumb.iter())
                    .map(|(&a, &b)| (a as i32 - b as i32).unsigned_abs() as u64)
                    .sum();
                total_delta as f32 / (thumb.len() as f32 * 255.0)
            }
            _ => 1.0, // First frame always counts as changed
        };

        let changed = diff_score >= self.diff_threshold;
        self.last_luma_thumb = Some(thumb);

        // Downscale to <= 1280x720 for low-latency Vision tokens
        let scaled = if orig_width > TARGET_MAX_W || orig_height > TARGET_MAX_H {
            dynamic.resize(TARGET_MAX_W, TARGET_MAX_H, FilterType::Triangle)
        } else {
            dynamic
        };

        let rgb = scaled.to_rgb8();
        let (width, height) = rgb.dimensions();

        let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, self.jpeg_quality);
        encoder
            .encode(rgb.as_raw(), width, height, image::ExtendedColorType::Rgb8)
            .map_err(|e| format!("JPEG encode failed: {e}"))?;

        Ok(CapturedFrame {
            jpeg_bytes,
            width,
            height,
            orig_width,
            orig_height,
            diff_score,
            changed,
        })
    }

    pub fn reset_diff_baseline(&mut self) {
        self.last_luma_thumb = None;
    }
}
