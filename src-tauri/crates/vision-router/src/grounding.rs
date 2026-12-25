use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{codecs::jpeg::JpegEncoder, DynamicImage, Rgb};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawUiElement {
    #[serde(default = "default_element_id")]
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub bbox: Option<[f32; 4]>,
}

fn default_element_id() -> String {
    "el_1".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawVisionResponse {
    #[serde(default)]
    pub active_app: String,
    #[serde(default)]
    pub screen_summary: String,
    #[serde(default)]
    pub elements: Vec<RawUiElement>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroundedElement {
    pub id: String,
    pub label: String,
    pub norm_x: f32,
    pub norm_y: f32,
    pub screen_x: i32,
    pub screen_y: i32,
    pub norm_bbox: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroundingResult {
    pub active_app: String,
    pub screen_summary: String,
    pub provider_used: String,
    pub model_used: String,
    pub zoom_refined: bool,
    pub latency_ms: u64,
    pub elements: Vec<GroundedElement>,
}

#[derive(Debug, Clone, Copy)]
pub struct CropWindow {
    pub x0: f32,
    pub y0: f32,
    pub width: f32,
    pub height: f32,
}

impl CropWindow {
    pub fn remap_point(&self, crop_x: f32, crop_y: f32) -> (f32, f32) {
        let cx = safe_clamp_norm(crop_x);
        let cy = safe_clamp_norm(crop_y);
        let full_x = safe_clamp_norm(self.x0 + (cx / 1000.0) * self.width);
        let full_y = safe_clamp_norm(self.y0 + (cy / 1000.0) * self.height);
        (full_x, full_y)
    }

    pub fn remap_bbox(&self, bbox: [f32; 4]) -> [f32; 4] {
        let (x1, y1) = self.remap_point(bbox[0], bbox[1]);
        let (x2, y2) = self.remap_point(bbox[2], bbox[3]);
        [x1, y1, x2, y2]
    }
}

pub fn safe_clamp_norm(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1000.0)
    } else {
        0.0
    }
}

pub fn norm_to_screen_px(
    norm_x: f32,
    norm_y: f32,
    origin_x: i32,
    origin_y: i32,
    orig_width: u32,
    orig_height: u32,
) -> (i32, i32) {
    let nx = safe_clamp_norm(norm_x);
    let ny = safe_clamp_norm(norm_y);
    let sx = origin_x + ((nx / 1000.0) * orig_width as f32).round() as i32;
    let sy = origin_y + ((ny / 1000.0) * orig_height as f32).round() as i32;
    (sx, sy)
}

pub fn to_grounded_element(
    raw: RawUiElement,
    origin_x: i32,
    origin_y: i32,
    orig_width: u32,
    orig_height: u32,
) -> GroundedElement {
    let norm_x = safe_clamp_norm(raw.x);
    let norm_y = safe_clamp_norm(raw.y);
    let (screen_x, screen_y) =
        norm_to_screen_px(norm_x, norm_y, origin_x, origin_y, orig_width, orig_height);
    let norm_bbox = raw.bbox.map(|b| {
        [
            safe_clamp_norm(b[0]),
            safe_clamp_norm(b[1]),
            safe_clamp_norm(b[2]),
            safe_clamp_norm(b[3]),
        ]
    });

    GroundedElement {
        id: raw.id,
        label: raw.label,
        norm_x,
        norm_y,
        screen_x,
        screen_y,
        norm_bbox,
    }
}

pub fn apply_coordinate_grid(jpeg_bytes: &[u8], jpeg_quality: u8) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(jpeg_bytes)
        .map_err(|e| format!("Failed decoding frame for grid overlay: {e}"))?;
    let mut rgb = img.to_rgb8();
    draw_grid_inplace(&mut rgb);
    encode_jpeg(&DynamicImage::ImageRgb8(rgb), jpeg_quality)
}

/// Crops a 2x zoom window and optionally overlays the grid in a single decode/encode pass.
pub fn crop_zoom_region(
    jpeg_bytes: &[u8],
    center_norm_x: f32,
    center_norm_y: f32,
    with_grid: bool,
    jpeg_quality: u8,
) -> Result<(Vec<u8>, CropWindow), String> {
    let img = image::load_from_memory(jpeg_bytes)
        .map_err(|e| format!("Failed decoding frame for zoom crop: {e}"))?;
    let (img_w, img_h) = (img.width().max(1), img.height().max(1));

    let cx = safe_clamp_norm(center_norm_x);
    let cy = safe_clamp_norm(center_norm_y);
    let crop_x0_norm = (cx - 250.0).clamp(0.0, 500.0);
    let crop_y0_norm = (cy - 250.0).clamp(0.0, 500.0);

    let px0 = ((crop_x0_norm / 1000.0) * img_w as f32).round() as u32;
    let py0 = ((crop_y0_norm / 1000.0) * img_h as f32).round() as u32;
    let pw = ((0.5 * img_w as f32).round() as u32)
        .min(img_w.saturating_sub(px0))
        .max(1);
    let ph = ((0.5 * img_h as f32).round() as u32)
        .min(img_h.saturating_sub(py0))
        .max(1);

    let mut rgb = img.crop_imm(px0, py0, pw, ph).to_rgb8();
    if with_grid {
        draw_grid_inplace(&mut rgb);
    }
    let bytes = encode_jpeg(&DynamicImage::ImageRgb8(rgb), jpeg_quality)?;

    let window = CropWindow {
        x0: (px0 as f32 / img_w as f32) * 1000.0,
        y0: (py0 as f32 / img_h as f32) * 1000.0,
        width: (pw as f32 / img_w as f32) * 1000.0,
        height: (ph as f32 / img_h as f32) * 1000.0,
    };

    Ok((bytes, window))
}

fn draw_grid_inplace(rgb: &mut image::RgbImage) {
    let (w, h) = rgb.dimensions();
    let blend = |p: Rgb<u8>| -> Rgb<u8> {
        let r = ((p[0] as f32 * 0.78) + (56.0 * 0.22)).round() as u8;
        let g = ((p[1] as f32 * 0.78) + (189.0 * 0.22)).round() as u8;
        let b = ((p[2] as f32 * 0.78) + (248.0 * 0.22)).round() as u8;
        Rgb([r, g, b])
    };

    for step in 1..10 {
        let gx = (w * step) / 10;
        if gx < w {
            for y in 0..h {
                let p = *rgb.get_pixel(gx, y);
                rgb.put_pixel(gx, y, blend(p));
            }
        }
        let gy = (h * step) / 10;
        if gy < h {
            for x in 0..w {
                let p = *rgb.get_pixel(x, gy);
                rgb.put_pixel(x, gy, blend(p));
            }
        }
    }
}

pub fn jpeg_to_data_url(jpeg_bytes: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg_bytes))
}

/// UTF-8 safe character preview that never panics on multi-byte character boundaries.
pub fn preview_chars(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in raw.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Extracts a JSON object from responses that may include prose or markdown code fences.
pub fn extract_json_object(raw: &str) -> Option<&str> {
    if let Some(fence_start) = raw.find("```") {
        let after_ticks = &raw[fence_start + 3..];
        let body_offset = after_ticks.find('\n').map(|idx| idx + 1).unwrap_or(0);
        let after_header = &after_ticks[body_offset..];
        if let Some(fence_end) = after_header.find("```") {
            let fenced = &after_header[..fence_end];
            if let (Some(s), Some(e)) = (fenced.find('{'), fenced.rfind('}')) {
                if e >= s {
                    return Some(&fenced[s..=e]);
                }
            }
        }
    }
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    (end >= start).then_some(&raw[start..=end])
}

fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let mut out = Vec::with_capacity(48 * 1024);
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("JPEG re-encode failed: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{
        extract_json_object, norm_to_screen_px, preview_chars, safe_clamp_norm, CropWindow,
        RawVisionResponse,
    };

    #[test]
    fn protects_against_nan_and_handles_monitor_offsets() {
        assert_eq!(safe_clamp_norm(f32::NAN), 0.0);
        assert_eq!(safe_clamp_norm(1200.0), 1000.0);
        let (sx, sy) = norm_to_screen_px(500.0, 500.0, -1920, 0, 1920, 1080);
        assert_eq!((sx, sy), (-960, 540));
    }

    #[test]
    fn remaps_2x_crop_window_points_and_bboxes() {
        let crop = CropWindow {
            x0: 250.0,
            y0: 250.0,
            width: 500.0,
            height: 500.0,
        };
        let (fx, fy) = crop.remap_point(500.0, 500.0);
        assert_eq!((fx, fy), (500.0, 500.0));
        let bbox = crop.remap_bbox([0.0, 0.0, 1000.0, 1000.0]);
        assert_eq!(bbox, [250.0, 250.0, 750.0, 750.0]);
    }

    #[test]
    fn parses_json_wrapped_in_prose_and_handles_multibyte_previews() {
        let raw = "Note {hint}:\n```json\n{\"elements\":[{\"label\":\"Save\",\"x\":512,\"y\":310}]}\n```\nDone!";
        let slice = extract_json_object(raw).unwrap();
        let parsed: RawVisionResponse = serde_json::from_str(slice).unwrap();
        assert_eq!(parsed.elements.len(), 1);
        assert_eq!(parsed.elements[0].id, "el_1");
        assert_eq!(parsed.elements[0].label, "Save");

        let multibyte = format!("{}☕日本語", "a".repeat(159));
        let preview = preview_chars(&multibyte, 160);
        assert!(preview.contains('☕'));
    }
}
