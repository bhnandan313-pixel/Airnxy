use crate::overlay::{OverlayEvent, OverlayShape, OverlayTheme, new_shape_id};
use copilot_brain::{
    AgentMode, AgentProviderMode, ApprovalBroker, BrowserMcpClient, CopilotAgent, CopilotModel,
    CopilotStatus, DeviceCodeResponse, GitHubCopilotAuth, ModelCooldowns, clear_model_cooldowns,
};
use os_engine::{Actuator, CaptureMeta, KillReason, KillSwitch, MouseSpeed, ScreenCapturer};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use vision_router::{GroundingResult, VisionModel, VisionRouter, VisionSettings};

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
pub fn run_guide_demo(
    app: AppHandle,
    prompt: String,
    theme: Option<OverlayTheme>,
) -> Result<(), String> {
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
    pub capturer: Arc<Mutex<ScreenCapturer>>,
    pub approvals: ApprovalBroker,
    pub browser_mcp: Arc<BrowserMcpClient>,
    pub agent_running: Arc<AtomicBool>,
    pub vision_router: Result<Arc<VisionRouter>, String>,
    pub brain_cooldowns: ModelCooldowns,
    pub copilot_auth: Result<Arc<GitHubCopilotAuth>, String>,
}

fn clear_all_model_cooldowns(state: &OsEngineState) -> Result<(), String> {
    clear_model_cooldowns(&state.brain_cooldowns)?;
    if let Ok(vision_router) = &state.vision_router {
        vision_router.clear_cooldowns()?;
    }
    Ok(())
}

struct AgentRunGuard(Arc<AtomicBool>);

impl Drop for AgentRunGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
pub async fn run_agent_prompt(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    prompt: String,
    mode: AgentMode,
    provider_mode: AgentProviderMode,
    mouse_speed: Option<MouseSpeed>,
) -> Result<(), String> {
    let (vision_router, openrouter_api_key) = match provider_mode {
        AgentProviderMode::CopilotOnly => (None, None),
        AgentProviderMode::Hybrid => {
            let vision_router = state
                .vision_router
                .as_ref()
                .map_err(Clone::clone)
                .map(Arc::clone)?;
            let api_key = vision_router.configured_api_key()?;
            (Some(vision_router), api_key)
        }
    };
    let copilot_auth = match &state.copilot_auth {
        Ok(auth) => Some(Arc::clone(auth)),
        Err(error) if provider_mode == AgentProviderMode::CopilotOnly => {
            return Err(error.clone());
        }
        Err(_) => None,
    };
    if provider_mode == AgentProviderMode::CopilotOnly
        && !copilot_auth
            .as_ref()
            .ok_or_else(|| "Connect GitHub Copilot before using Copilot-only mode.".to_string())?
            .is_connected()?
    {
        return Err("Connect GitHub Copilot before using Copilot-only mode.".to_string());
    }
    let copilot_auth_error = state.copilot_auth.as_ref().err().cloned();
    let agent = CopilotAgent::from_env(
        Arc::clone(&state.capturer),
        state.kill_switch.clone(),
        state.approvals.clone(),
        Arc::clone(&state.browser_mcp),
        vision_router,
        Arc::clone(&state.brain_cooldowns),
        openrouter_api_key,
        copilot_auth,
        copilot_auth_error,
        provider_mode,
    )?;
    let running = Arc::clone(&state.agent_running);
    running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| "An agent run is already active".to_string())?;
    state.kill_switch.reset();

    let speed = mouse_speed.unwrap_or_default();
    let run_guard = AgentRunGuard(running);

    tauri::async_runtime::spawn(async move {
        let _run_guard = run_guard;
        let app_for_emit = app.clone();
        agent
            .run_prompt(prompt, mode, speed, move |event| {
                let _ = app_for_emit.emit("airnxy://agent-event", &event);
                if let copilot_brain::AgentEvent::RouteChanged {
                    mode,
                    target_app,
                    latency_ms,
                    active_ref_count,
                } = &event
                {
                    let _ = app_for_emit.emit(
                        "perception_route_changed",
                        serde_json::json!({
                            "mode": mode,
                            "target_app": target_app,
                            "latency_ms": latency_ms,
                            "active_ref_count": active_ref_count,
                        }),
                    );
                }
            })
            .await;
    });

    Ok(())
}

#[tauri::command]
pub fn vision_settings(state: State<'_, OsEngineState>) -> Result<VisionSettings, String> {
    state
        .vision_router
        .as_ref()
        .map_err(Clone::clone)?
        .settings()
}

#[tauri::command]
pub async fn vision_list_models(
    state: State<'_, OsEngineState>,
) -> Result<Vec<VisionModel>, String> {
    state
        .vision_router
        .as_ref()
        .map_err(Clone::clone)?
        .list_vision_models()
        .await
}

#[tauri::command]
pub async fn vision_save_api_key(
    state: State<'_, OsEngineState>,
    api_key: String,
) -> Result<Vec<VisionModel>, String> {
    let models = state
        .vision_router
        .as_ref()
        .map_err(Clone::clone)?
        .save_api_key(api_key)
        .await?;
    clear_all_model_cooldowns(&state)?;
    Ok(models)
}

#[tauri::command]
pub fn vision_select_model(
    state: State<'_, OsEngineState>,
    model_id: String,
) -> Result<(), String> {
    state
        .vision_router
        .as_ref()
        .map_err(Clone::clone)?
        .select_model(model_id)?;
    clear_all_model_cooldowns(&state)
}

#[tauri::command]
pub fn copilot_status(state: State<'_, OsEngineState>) -> Result<CopilotStatus, String> {
    state.copilot_auth.as_ref().map_err(Clone::clone)?.status()
}

#[tauri::command]
pub async fn copilot_start_login(
    state: State<'_, OsEngineState>,
) -> Result<DeviceCodeResponse, String> {
    state
        .copilot_auth
        .as_ref()
        .map_err(Clone::clone)?
        .start_device_flow()
        .await
}

#[tauri::command]
pub async fn copilot_complete_login(
    state: State<'_, OsEngineState>,
    device_code: String,
    initial_interval_secs: u64,
    expires_in_secs: u64,
) -> Result<CopilotStatus, String> {
    let status = state
        .copilot_auth
        .as_ref()
        .map_err(Clone::clone)?
        .poll_until_authorized(&device_code, initial_interval_secs, expires_in_secs)
        .await?;
    clear_all_model_cooldowns(&state)?;
    Ok(status)
}

#[tauri::command]
pub async fn copilot_list_models(
    state: State<'_, OsEngineState>,
) -> Result<Vec<CopilotModel>, String> {
    state
        .copilot_auth
        .as_ref()
        .map_err(Clone::clone)?
        .list_models()
        .await
}

#[tauri::command]
pub fn copilot_set_model(state: State<'_, OsEngineState>, model_id: String) -> Result<(), String> {
    state
        .copilot_auth
        .as_ref()
        .map_err(Clone::clone)?
        .set_selected_model(model_id)?;
    clear_all_model_cooldowns(&state)
}

#[tauri::command]
pub fn reset_model_cooldowns(state: State<'_, OsEngineState>) -> Result<(), String> {
    clear_all_model_cooldowns(&state)
}

#[tauri::command]
pub fn copilot_logout(state: State<'_, OsEngineState>) -> Result<(), String> {
    state.copilot_auth.as_ref().map_err(Clone::clone)?.logout()
}

#[tauri::command]
pub fn resolve_approval(
    state: State<'_, OsEngineState>,
    request_id: String,
    approved: bool,
) -> bool {
    state.approvals.resolve(&request_id, approved)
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
pub async fn inspect_ui_tree(
    window_title: Option<String>,
) -> Result<os_engine::UiSnapshot, String> {
    let (screen_width, screen_height) = os_engine::primary_monitor_size();
    tauri::async_runtime::spawn_blocking(move || {
        os_engine::capture_ui_tree(screen_width, screen_height, window_title.as_deref())
    })
    .await
    .map_err(|error| format!("UIA task failed: {error}"))?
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
    state.approvals.cancel_all();
    let browser_mcp = Arc::clone(&state.browser_mcp);
    tauri::async_runtime::spawn(async move {
        browser_mcp.shutdown().await;
    });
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
    let router = state.vision_router.as_ref().map_err(Clone::clone)?;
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
    if draw_overlay.unwrap_or(true)
        && let Some(hit) = result.elements.first()
    {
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

    Ok(result)
}
