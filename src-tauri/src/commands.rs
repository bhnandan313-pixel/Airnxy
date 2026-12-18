use crate::overlay::{OverlayEvent, OverlayShape, OverlayTheme, new_shape_id};
use os_engine::{Actuator, CaptureMeta, KillReason, KillSwitch, MouseSpeed, ScreenCapturer};
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use vision_router::{GroundingResult, VisionRouter};

const OVERLAY_EVENT_NAME: &str = "skydive:overlay";

fn emit_overlay(app: &AppHandle, event: OverlayEvent) -> Result<(), String> {
    app.emit_to("overlay", OVERLAY_EVENT_NAME, event)
        .map_err(|e| format!("Failed to emit overlay event: {e}"))
}

#[tauri::command]
pub fn draw_arrow_note(
    app: AppHandle,
    x: f32,
    y: f32,
    text: String,
    theme: Option<OverlayTheme>,
    ttl_ms: Option<u64>,
) -> Result<(), String> {
    let t = theme.unwrap_or_default();
    emit_overlay(
        &app,
        OverlayEvent::Add {
            shape: OverlayShape::ArrowNote {
                id: new_shape_id("arrow"),
                x: x.clamp(40.0, 960.0),
                y: y.clamp(40.0, 960.0),
                text,
                accent_color: t.accent_color,
                text_color: t.text_color,
                bg_color: t.bg_color,
                animate_typewriter: true,
                ttl_ms,
            },
        },
    )
}

#[tauri::command]
pub fn draw_circle_highlight(
    app: AppHandle,
    x: f32,
    y: f32,
    radius_px: f32,
    label: Option<String>,
    theme: Option<OverlayTheme>,
    ttl_ms: Option<u64>,
) -> Result<(), String> {
    let t = theme.unwrap_or_default();
    emit_overlay(
        &app,
        OverlayEvent::Add {
            shape: OverlayShape::CircleHighlight {
                id: new_shape_id("circle"),
                x: x.clamp(40.0, 960.0),
                y: y.clamp(40.0, 960.0),
                radius_px: radius_px.clamp(22.0, 180.0),
                label,
                accent_color: t.accent_color,
                text_color: t.text_color,
                bg_color: t.bg_color,
                ttl_ms,
            },
        },
    )
}

#[tauri::command]
pub fn clear_overlay(app: AppHandle) -> Result<(), String> {
    emit_overlay(&app, OverlayEvent::ClearAll)
}

/// Simulates a multi-step Skydive "Guide Mode" walkthrough right over your real desktop.
#[tauri::command]
pub fn run_guide_demo(app: AppHandle, prompt: String, theme: Option<OverlayTheme>) -> Result<(), String> {
    let t = theme.unwrap_or_default();
    let user_goal = if prompt.trim().is_empty() {
        "Guide me through this screen".to_string()
    } else {
        prompt.trim().to_string()
    };

    emit_overlay(&app, OverlayEvent::ClearAll)?;

    // Spawn async walkthrough so arrows & circles draw sequentially like real Skydive.
    tauri::async_runtime::spawn(async move {
        let _ = emit_overlay(
            &app,
            OverlayEvent::Add {
                shape: OverlayShape::ToastBanner {
                    id: new_shape_id("toast"),
                    text: format!("Skydive Guide: \"{user_goal}\""),
                    accent_color: t.accent_color.clone(),
                    text_color: t.text_color.clone(),
                    bg_color: t.bg_color.clone(),
                    ttl_ms: Some(9000),
                },
            },
        );

        tokio::time::sleep(Duration::from_millis(350)).await;
        let _ = emit_overlay(
            &app,
            OverlayEvent::Add {
                shape: OverlayShape::ArrowNote {
                    id: new_shape_id("arrow"),
                    x: 240.0,
                    y: 340.0,
                    text: "Step 1: Start here — notice you can still click right through this overlay!".into(),
                    accent_color: t.accent_color.clone(),
                    text_color: t.text_color.clone(),
                    bg_color: t.bg_color.clone(),
                    animate_typewriter: true,
                    ttl_ms: Some(15000),
                },
            },
        );

        tokio::time::sleep(Duration::from_millis(1200)).await;
        let _ = emit_overlay(
            &app,
            OverlayEvent::Add {
                shape: OverlayShape::CircleHighlight {
                    id: new_shape_id("circle"),
                    x: 680.0,
                    y: 520.0,
                    radius_px: 56.0,
                    label: Some("Step 2: Target area highlighted".into()),
                    accent_color: "#f59e0b".into(),
                    text_color: t.text_color.clone(),
                    bg_color: t.bg_color.clone(),
                    ttl_ms: Some(15000),
                },
            },
        );
    });

    Ok(())
}

pub struct OsEngineState {
    pub kill_switch: KillSwitch,
    pub capturer: Mutex<ScreenCapturer>,
}

#[derive(Clone, Serialize)]
pub struct GhostCursorEvent {
    pub x: i32,
    pub y: i32,
}

#[tauri::command]
pub async fn capture_screen_meta(state: State<'_, OsEngineState>) -> Result<CaptureMeta, String> {
    let mut capturer = state
        .capturer
        .lock()
        .map_err(|_| "Capturer mutex poisoned".to_string())?;

    let frame = capturer.capture_primary()?;
    Ok(CaptureMeta {
        width: frame.width,
        height: frame.height,
        orig_width: frame.orig_width,
        orig_height: frame.orig_height,
        jpeg_bytes_len: frame.jpeg_bytes.len(),
        diff_score: frame.diff_score,
        changed: frame.changed,
    })
}

#[tauri::command]
pub async fn test_smooth_move(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    x: i32,
    y: i32,
    speed: MouseSpeed,
) -> Result<(), String> {
    let ks = state.kill_switch.clone();
    ks.reset();

    tauri::async_runtime::spawn_blocking(move || {
        let actuator = Actuator::new(ks);
        actuator.move_mouse_smooth(x, y, speed, |px, py| {
            let _ = app.emit("airnxy://ghost-cursor", GhostCursorEvent { x: px, y: py });
        })
    })
    .await
    .map_err(|e| format!("Actuator thread panicked: {e}"))?
}

#[tauri::command]
pub fn emergency_stop(app: AppHandle, state: State<'_, OsEngineState>) {
    state.kill_switch.trigger_abort();
    let _ = app.emit("airnxy://killswitch", KillReason::ManualStop);
}

#[derive(Clone, Serialize)]
pub struct VisionCalloutPayload {
    pub label: String,
    pub norm_x: f32,
    pub norm_y: f32,
    pub screen_x: i32,
    pub screen_y: i32,
    pub active_app: String,
}

#[tauri::command]
pub async fn locate_ui_element(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    query: String,
    zoom_precision: Option<bool>,
    draw_overlay: Option<bool>,
) -> Result<GroundingResult, String> {
    // 1. Capture live desktop frame strictly in RAM (unlock mutex before awaiting HTTP)
    let frame = {
        let mut capturer = state
            .capturer
            .lock()
            .map_err(|_| "Capturer mutex poisoned".to_string())?;
        capturer.capture_primary()?
    };

    // 2. Ground target via OpenRouter Vision
    let router = VisionRouter::from_env()?;
    let result = router
        .locate_on_screen(
            &frame.jpeg_bytes,
            frame.orig_width,
            frame.orig_height,
            &query,
            zoom_precision.unwrap_or(false),
        )
        .await?;

    // 3. Optionally point to the top match directly on the transparent overlay
    if draw_overlay.unwrap_or(true) {
        if let Some(hit) = result.elements.first() {
            let _ = app.emit(
                "airnxy://vision-callout",
                VisionCalloutPayload {
                    label: hit.label.clone(),
                    norm_x: hit.norm_x,
                    norm_y: hit.norm_y,
                    screen_x: hit.screen_x,
                    screen_y: hit.screen_y,
                    active_app: result.active_app.clone(),
                },
            );
        }
    }

    Ok(result)
}
