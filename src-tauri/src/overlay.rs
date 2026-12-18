use serde::{Deserialize, Serialize};

/// Normalized screen coordinates use 0..1000 on both axes so AI Vision and
/// multi-DPI Windows monitors (1080p, 1440p, 4K) stay resolution-independent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlayShape {
    ArrowNote {
        id: String,
        /// Tip of the arrow (0..1000 normalized screen space)
        x: f32,
        y: f32,
        text: String,
        accent_color: String,
        text_color: String,
        bg_color: String,
        animate_typewriter: bool,
        ttl_ms: Option<u64>,
    },
    CircleHighlight {
        id: String,
        /// Center of the hand-drawn circle (0..1000 normalized)
        x: f32,
        y: f32,
        /// Radius in CSS pixels
        radius_px: f32,
        label: Option<String>,
        accent_color: String,
        text_color: String,
        bg_color: String,
        ttl_ms: Option<u64>,
    },
    ToastBanner {
        id: String,
        text: String,
        accent_color: String,
        text_color: String,
        bg_color: String,
        ttl_ms: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum OverlayEvent {
    Add { shape: OverlayShape },
    ClearAll,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlayTheme {
    pub accent_color: String,
    pub text_color: String,
    pub bg_color: String,
}

impl Default for OverlayTheme {
    fn default() -> Self {
        Self {
            accent_color: "#22d3ee".into(), // Crisp Skydive cyan
            text_color: "#f8fafc".into(),
            bg_color: "#090d16".into(),
        }
    }
}

pub fn new_shape_id(prefix: &str) -> String {
    let short = &uuid::Uuid::new_v4().simple().to_string()[..8];
    format!("{prefix}_{short}")
}
