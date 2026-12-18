use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{codecs::jpeg::JpegEncoder, DynamicImage, Rgb};
use serde::{Deserialize, Serialize};

/// Raw model prediction in normalized [0..1000] image coordinates.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawUiElement {
    pub id: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub bbox: Option<[f32; 4]>, // [x1, y1, x2, y2] in 0..1000
}

/// Raw JSON schema returned by OpenRouter Vision.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawVisionResponse {
    pub active_app: String,
    pub screen_summary: String,
    #[serde(default)]
    pub elements: Vec<RawUiElement>,
}

/// Grounded UI target ready for both Rust `enigo` clicks and React overlays.
#[derive(Debug, Clone, Serialize)]
pub struct GroundedElement {
    pub id: String,
    pub label: String,
    /// Normalized 0..1000 coords (use `norm_x / 10` % in React overlay to stay DPI-safe).
    pub norm_x: f32,
    pub norm_y: f32,
    /// Physical screen pixel coords for `os_engine::Actuator`.
    pub screen_x: i32,
    pub screen_y: i32,
    /// Normalized [x1, y1, x2, y2] bounding box if returned.
    pub norm_bbox: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroundingResult {
    pub active_app: String,
    pub screen_summary: String,
    pub model_used: String,
    pub zoom_refined: bool,
    pub elements: Vec<GroundedElement>,
}

/// Tracks the normalized [0..1000] bounds of a cropped 2x region so refined
/// coordinates map back cleanly onto the full monitor.
#[derive(Debug, Clone, Copy)]
pub struct CropWindow {
    pub x0: f32,
    pub y0: f32,
    pub width: f32,
    pub height: f32,
}

impl CropWindow {
    pub fn remap_point(&self, crop_x: f32, crop_y: f32) -> (f32, f32) {
        let full_x =
            (self.x0 + (crop_x.clamp(0.0, 1000.0) / 1000.0) * self.width).clamp(0.0, 1000.0);
        let full_y =
            (self.y0 + (crop_y.clamp(0.0, 1000.0) / 1000.0) * self.height).clamp(0.0, 1000.0);
        (full_x, full_y)
    }

    pub fn remap_bbox(&self, bbox: [f32; 4]) -> [f32; 4] {
        let (x1, y1) = self.remap_point(bbox[0], bbox[1]);
        let (x2, y2) = self.remap_point(bbox[2], bbox[3]);
        [x1, y1, x2, y2]
    }
}

pub fn norm_to_screen_px(
    norm_x: f32,
    norm_y: f32,
    orig_width: u32,
    orig_height: u32,
) -> (i32, i32) {
    let sx = ((norm_x.clamp(0.0, 1000.0) / 1000.0) * orig_width as f32).round() as i32;
    let sy = ((norm_y.clamp(0.0, 1000.0) / 1000.0) * orig_height as f32).round() as i32;
    (sx, sy)
}

pub fn to_grounded_element(
    raw: RawUiElement,
    orig_width: u32,
    orig_height: u32,
) -> GroundedElement {
    let norm_x = raw.x.clamp(0.0, 1000.0);
    let norm_y = raw.y.clamp(0.0, 1000.0);
    let (screen_x, screen_y) = norm_to_screen_px(norm_x, norm_y, orig_width, orig_height);
    let norm_bbox = raw.bbox.map(|b| {
        [
            b[0].clamp(0.0, 1000.0),
            b[1].clamp(0.0, 1000.0),
            b[2].clamp(0.0, 1000.0),
            b[3].clamp(0.0, 1000.0),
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

/// Overlays a subtle 10x10 coordinate grid (every 100 normalized units) onto a JPEG frame in RAM.
pub fn apply_coordinate_grid(jpeg_bytes: &[u8], jpeg_quality: u8) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(jpeg_bytes)
        .map_err(|e| format!("Failed to decode frame for grid overlay: {e}"))?;
    let mut rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();

    // Subtle sky-blue blend (#38BDF8 at ~22% opacity) so UI text remains readable
    let blend = |p: Rgb<u8>| -> Rgb<u8> {
        let r = ((p[0] as f32 * 0.78) + (56.0 * 0.22)).round() as u8;
        let g = ((p[1] as f32 * 0.78) + (189.0 * 0.22)).round() as u8;
        let b = ((p[2] as f32 * 0.78) + (248.0 * 0.22)).round() as u8;
        Rgb([r, g, b])
    };

    for step in 1..10 {
        let gx = (w * step) / 10;
        for y in 0..h {
            if gx < w {
                let p = *rgb.get_pixel(gx, y);
                rgb.put_pixel(gx, y, blend(p));
            }
        }

        let gy = (h * step) / 10;
        for x in 0..w {
            if gy < h {
                let p = *rgb.get_pixel(x, gy);
                rgb.put_pixel(x, gy, blend(p));
            }
        }
    }

    encode_jpeg(&DynamicImage::ImageRgb8(rgb), jpeg_quality)
}

/// Crops a 2x zoom region (50% width x 50% height) centered around `(center_norm_x, center_norm_y)`.
pub fn crop_zoom_region(
    jpeg_bytes: &[u8],
    center_norm_x: f32,
    center_norm_y: f32,
    jpeg_quality: u8,
) -> Result<(Vec<u8>, CropWindow), String> {
    let img = image::load_from_memory(jpeg_bytes)
        .map_err(|e| format!("Failed to decode frame for zoom crop: {e}"))?;
    let (img_w, img_h) = (img.width(), img.height());

    // 500x500 normalized window = 2x zoom along both axes
    let crop_x0_norm = (center_norm_x - 250.0).clamp(0.0, 500.0);
    let crop_y0_norm = (center_norm_y - 250.0).clamp(0.0, 500.0);

    let px0 = ((crop_x0_norm / 1000.0) * img_w as f32).round() as u32;
    let py0 = ((crop_y0_norm / 1000.0) * img_h as f32).round() as u32;
    let pw = ((0.5 * img_w as f32).round() as u32)
        .min(img_w.saturating_sub(px0))
        .max(1);
    let ph = ((0.5 * img_h as f32).round() as u32)
        .min(img_h.saturating_sub(py0))
        .max(1);

    let cropped = img.crop_imm(px0, py0, pw, ph);
    let bytes = encode_jpeg(&cropped, jpeg_quality)?;

    let window = CropWindow {
        x0: (px0 as f32 / img_w as f32) * 1000.0,
        y0: (py0 as f32 / img_h as f32) * 1000.0,
        width: (pw as f32 / img_w as f32) * 1000.0,
        height: (ph as f32 / img_h as f32) * 1000.0,
    };

    Ok((bytes, window))
}

pub fn jpeg_to_data_url(jpeg_bytes: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg_bytes))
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
