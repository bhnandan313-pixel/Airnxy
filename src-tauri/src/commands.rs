use copilot_brain::{
    AgentEngine, AgentEvent, AgentMode, ApprovalBroker, ApprovalDecision, BrowserMcpClient,
    OverlayEvent, OverlayShape, PerceptionRouteEvent,
};
use llm_providers::{
    DeviceCodeResponse, OllamaStatusSnapshot, ProviderKind, ProviderModel, ProviderRegistry,
    ProviderUpdateInput, ProvidersSnapshot,
};
use os_engine::{
    inspect_active_window, AbortReason, Actuator, KillSwitch, MouseSpeed, ScreenCapturer,
    UiSnapshot,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;
use vision_router::{GroundingResult, VisionRouter};

pub const AGENT_EVENT_CHANNEL: &str = "airnxy://agent-event";
pub const OVERLAY_EVENT_CHANNEL: &str = "airnxy://overlay-event";
pub const LEGACY_OVERLAY_CHANNEL: &str = "skydive:overlay";
pub const ROUTE_EVENT_CHANNEL: &str = "perception_route_changed";
pub const KILLSWITCH_EVENT_CHANNEL: &str = "airnxy://killswitch";
pub const VISION_CALLOUT_CHANNEL: &str = "airnxy://vision-callout";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlayTheme {
    pub accent_color: String,
    pub text_color: String,
    pub bg_color: String,
}

impl Default for OverlayTheme {
    fn default() -> Self {
        Self {
            accent_color: "#22d3ee".to_string(),
            text_color: "#f8fafc".to_string(),
            bg_color: "rgba(9, 13, 22, 0.92)".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VisionCalloutPayload {
    pub label: String,
    pub norm_x: f32,
    pub norm_y: f32,
    pub screen_x: i32,
    pub screen_y: i32,
    pub active_app: String,
}

pub struct OsEngineState {
    pub providers: Arc<ProviderRegistry>,
    pub vision: Arc<VisionRouter>,
    pub browser_mcp: Arc<BrowserMcpClient>,
    pub actuator: Arc<Actuator>,
    pub kill_switch: Arc<KillSwitch>,
    pub approvals: Arc<ApprovalBroker>,
    pub agent: Arc<AgentEngine>,
    pub agent_running: Arc<AtomicBool>,
}

struct AgentRunGuard(Arc<AtomicBool>);

impl Drop for AgentRunGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn emit_overlay_to_window(app: &AppHandle, event: &OverlayEvent) -> Result<(), String> {
    let _ = app.emit_to("overlay", LEGACY_OVERLAY_CHANNEL, event);
    app.emit_to("overlay", OVERLAY_EVENT_CHANNEL, event)
        .map_err(|e| format!("Failed emitting overlay event: {e}"))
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
    let event = OverlayEvent::Add {
        shape: OverlayShape::ArrowNote {
            id: format!("arrow-{}", Uuid::new_v4()),
            norm_x: x.clamp(30.0, 970.0),
            norm_y: y.clamp(30.0, 970.0),
            text,
            color: t.accent_color,
            bg_color: t.bg_color,
            ttl_ms: ttl_ms.unwrap_or(10_000),
        },
    };
    emit_overlay_to_window(&app, &event)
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
    let event = OverlayEvent::Add {
        shape: OverlayShape::CircleHighlight {
            id: format!("circle-{}", Uuid::new_v4()),
            norm_x: x.clamp(30.0, 970.0),
            norm_y: y.clamp(30.0, 970.0),
            radius_px: radius_px.clamp(16.0, 220.0),
            label,
            color: t.accent_color,
            ttl_ms: ttl_ms.unwrap_or(10_000),
        },
    };
    emit_overlay_to_window(&app, &event)
}

#[tauri::command]
pub fn clear_overlay(app: AppHandle) -> Result<(), String> {
    emit_overlay_to_window(&app, &OverlayEvent::Clear)
}

#[tauri::command]
pub async fn run_agent_prompt(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    prompt: String,
    mode: AgentMode,
    mouse_speed: Option<MouseSpeed>,
) -> Result<(), String> {
    let trimmed = prompt.trim().to_string();
    if trimmed.is_empty() {
        return Err("Prompt cannot be empty.".to_string());
    }

    state.kill_switch.ensure_healthy()?;

    let running = Arc::clone(&state.agent_running);
    running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| "An agent session is already running.".to_string())?;

    let guard = AgentRunGuard(running);
    let agent = Arc::clone(&state.agent);
    let speed = mouse_speed.unwrap_or_default();

    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let app_for_events = app.clone();
        let app_for_overlay = app.clone();

        agent
            .run_prompt(
                trimmed,
                mode,
                speed,
                move |event| {
                    let _ = app_for_events.emit(AGENT_EVENT_CHANNEL, &event);
                    if let AgentEvent::RouteChanged {
                        mode,
                        target_app,
                        latency_ms,
                        active_ref_count,
                    } = &event
                    {
                        let _ = app_for_events.emit(
                            ROUTE_EVENT_CHANNEL,
                            PerceptionRouteEvent {
                                mode: *mode,
                                target_app: target_app.clone(),
                                latency_ms: *latency_ms,
                                active_ref_count: *active_ref_count,
                            },
                        );
                    }
                },
                move |overlay_evt| {
                    let _ = emit_overlay_to_window(&app_for_overlay, &overlay_evt);
                },
            )
            .await;
    });

    Ok(())
}

#[tauri::command]
pub fn resolve_approval(
    state: State<'_, OsEngineState>,
    request_id: String,
    approved: bool,
) -> bool {
    let decision = if approved {
        ApprovalDecision::Approved
    } else {
        ApprovalDecision::Denied
    };
    state.approvals.resolve(&request_id, decision)
}

#[tauri::command]
pub fn emergency_stop(app: AppHandle, state: State<'_, OsEngineState>) {
    state.kill_switch.trigger(AbortReason::ManualStop);
    state.approvals.cancel_all();
    let browser = Arc::clone(&state.browser_mcp);
    tauri::async_runtime::spawn(async move {
        browser.shutdown().await;
    });
    let _ = app.emit(KILLSWITCH_EVENT_CHANNEL, AbortReason::ManualStop);
}

#[tauri::command]
pub async fn inspect_ui_tree() -> Result<UiSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let geom = ScreenCapturer::default()
            .primary_geometry()
            .unwrap_or_default();
        inspect_active_window(geom)
    })
    .await
    .map_err(|e| format!("UIA inspection task failed: {e}"))?
}

#[tauri::command]
pub async fn locate_ui_element(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    query: String,
    zoom_precision: Option<bool>,
    draw_overlay: Option<bool>,
) -> Result<GroundingResult, String> {
    let frame =
        tauri::async_runtime::spawn_blocking(|| ScreenCapturer::default().capture_primary())
            .await
            .map_err(|e| format!("Screen capture task failed: {e}"))??;

    let result = state
        .vision
        .locate_on_screen(
            frame.jpeg_bytes,
            frame.geometry.origin_x,
            frame.geometry.origin_y,
            frame.geometry.width,
            frame.geometry.height,
            &query,
            zoom_precision.unwrap_or(false),
        )
        .await?;

    if draw_overlay.unwrap_or(true) {
        if let Some(hit) = result.elements.first() {
            let _ = app.emit(
                VISION_CALLOUT_CHANNEL,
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

#[tauri::command]
pub fn get_providers_snapshot(
    state: State<'_, OsEngineState>,
) -> Result<ProvidersSnapshot, String> {
    state.providers.snapshot()
}

#[tauri::command]
pub fn set_routing_flags(
    state: State<'_, OsEngineState>,
    allow_paid_fallback: bool,
    auto_failover: bool,
) -> Result<ProvidersSnapshot, String> {
    state
        .providers
        .set_routing_flags(allow_paid_fallback, auto_failover)
}

#[tauri::command]
pub async fn update_provider(
    state: State<'_, OsEngineState>,
    input: ProviderUpdateInput,
) -> Result<ProvidersSnapshot, String> {
    state.providers.update_provider(input).await
}

#[tauri::command]
pub fn remove_provider_secret(
    state: State<'_, OsEngineState>,
    kind: ProviderKind,
) -> Result<ProvidersSnapshot, String> {
    state.providers.remove_provider_secret(kind)
}

#[tauri::command]
pub async fn list_provider_models(
    state: State<'_, OsEngineState>,
    kind: ProviderKind,
) -> Result<Vec<ProviderModel>, String> {
    state.providers.list_models(kind).await
}

#[tauri::command]
pub async fn copilot_start_login(
    state: State<'_, OsEngineState>,
) -> Result<DeviceCodeResponse, String> {
    state.providers.start_copilot_login().await
}

#[tauri::command]
pub async fn copilot_complete_login(
    state: State<'_, OsEngineState>,
    device_code: String,
    interval: u64,
    expires_in: u64,
) -> Result<ProvidersSnapshot, String> {
    state
        .providers
        .complete_copilot_login(&device_code, interval, expires_in)
        .await
}

#[tauri::command]
pub fn copilot_logout(state: State<'_, OsEngineState>) -> Result<ProvidersSnapshot, String> {
    state
        .providers
        .remove_provider_secret(ProviderKind::GithubCopilot)
}

#[tauri::command]
pub fn reset_model_cooldowns(state: State<'_, OsEngineState>) -> Result<(), String> {
    state.providers.clear_cooldowns()
}

#[tauri::command]
pub async fn ollama_status(
    state: State<'_, OsEngineState>,
) -> Result<OllamaStatusSnapshot, String> {
    state.providers.ollama_status().await
}
