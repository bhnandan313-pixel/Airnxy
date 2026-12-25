use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};
use serde::{Deserialize, Serialize};
use xcap::Monitor;

const MAX_CAPTURE_WIDTH: u32 = 1280;
const MAX_CAPTURE_HEIGHT: u32 = 720;
pub const DEFAULT_THUMBNAIL_MAX_DIM: u32 = 320;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MonitorGeometry {
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
}

impl Default for MonitorGeometry {
    fn default() -> Self {
        Self {
            origin_x: 0,
            origin_y: 0,
            width: 1920,
            height: 1080,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScreenCapture {
    pub geometry: MonitorGeometry,
    pub scaled_width: u32,
    pub scaled_height: u32,
    pub jpeg_bytes: Vec<u8>,
}

pub struct ScreenCapturer {
    jpeg_quality: u8,
}

impl Default for ScreenCapturer {
    fn default() -> Self {
        Self { jpeg_quality: 78 }
    }
}

impl ScreenCapturer {
    pub fn new(jpeg_quality: u8) -> Self {
        Self {
            jpeg_quality: jpeg_quality.clamp(40, 95),
        }
    }

    pub fn primary_geometry(&self) -> Result<MonitorGeometry, String> {
        let monitor = primary_monitor()?;
        Ok(MonitorGeometry {
            origin_x: monitor.x(),
            origin_y: monitor.y(),
            width: monitor.width().max(1),
            height: monitor.height().max(1),
        })
    }

    pub fn capture_primary(&self) -> Result<ScreenCapture, String> {
        let monitor = primary_monitor()?;
        let geometry = MonitorGeometry {
            origin_x: monitor.x(),
            origin_y: monitor.y(),
            width: monitor.width().max(1),
            height: monitor.height().max(1),
        };

        let raw_capture = monitor
            .capture_image()
            .map_err(|e| format!("Screen capture failed: {e}"))?;
        let (cap_w, cap_h) = (raw_capture.width(), raw_capture.height());
        let rgba = RgbaImage::from_raw(cap_w, cap_h, raw_capture.into_raw())
            .ok_or_else(|| "Failed converting captured frame into RGBA buffer".to_string())?;

        let dynamic = DynamicImage::ImageRgba8(rgba);
        let resized = if cap_w > MAX_CAPTURE_WIDTH || cap_h > MAX_CAPTURE_HEIGHT {
            dynamic.resize(MAX_CAPTURE_WIDTH, MAX_CAPTURE_HEIGHT, FilterType::Triangle)
        } else {
            dynamic
        };

        let rgb = resized.to_rgb8();
        let (scaled_width, scaled_height) = rgb.dimensions();

        let mut jpeg_bytes = Vec::with_capacity(96 * 1024);
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, self.jpeg_quality);
        encoder
            .encode(
                rgb.as_raw(),
                scaled_width,
                scaled_height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|e| format!("JPEG encode failed: {e}"))?;

        Ok(ScreenCapture {
            geometry,
            scaled_width,
            scaled_height,
            jpeg_bytes,
        })
    }
}

fn primary_monitor() -> Result<Monitor, String> {
    let monitors = Monitor::all().map_err(|e| format!("Failed enumerating monitors: {e}"))?;
    monitors
        .iter()
        .find(|m| m.is_primary())
        .cloned()
        .or_else(|| monitors.into_iter().next())
        .ok_or_else(|| "No active display monitor detected".to_string())
}

pub fn encode_thumbnail_jpeg(bytes: &[u8], max_dim: u32) -> Result<Vec<u8>, String> {
    let bound = max_dim.max(32);
    let img = image::load_from_memory(bytes)
        .map_err(|e| format!("Failed decoding screenshot for thumbnail: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let resized = if w > bound || h > bound {
        img.resize(bound, bound, FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let (rw, rh) = rgb.dimensions();

    let mut out = Vec::with_capacity(16 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 70);
    encoder
        .encode(rgb.as_raw(), rw, rh, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("Thumbnail JPEG encode failed: {e}"))?;
    Ok(out)
}

pub fn encode_thumbnail_data_url(bytes: &[u8], max_dim: u32) -> Result<String, String> {
    let jpeg = encode_thumbnail_jpeg(bytes, max_dim)?;
    Ok(format!("data:image/jpeg;base64,{}", encode_base64(&jpeg)))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{encode_thumbnail_data_url, encode_thumbnail_jpeg};
    use image::codecs::jpeg::JpegEncoder;
    use image::RgbImage;

    #[test]
    fn downscales_thumbnail_to_max_dim_preserving_aspect_ratio() {
        let img = RgbImage::new(1280, 720);
        let mut raw_jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut raw_jpeg, 80)
            .encode(img.as_raw(), 1280, 720, image::ExtendedColorType::Rgb8)
            .unwrap();

        let thumb_bytes = encode_thumbnail_jpeg(&raw_jpeg, 320).unwrap();
        let decoded = image::load_from_memory(&thumb_bytes).unwrap();
        assert!(decoded.width() <= 320);
        assert!(decoded.height() <= 320);
        assert_eq!(decoded.width(), 320);
        assert_eq!(decoded.height(), 180);

        let data_url = encode_thumbnail_data_url(&raw_jpeg, 320).unwrap();
        assert!(data_url.starts_with("data:image/jpeg;base64,"));
    }
}
