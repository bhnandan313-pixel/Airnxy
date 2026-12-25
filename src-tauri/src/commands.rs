use crate::history::{
    now_unix_ms, ActionHistoryEntry, ActionHistoryStore, ActionStepRecord, HistoryStatus,
    SavedWorkflow, WorkflowStore,
};
use crate::settings::{AppSettings, AppSettingsUpdate, SettingsStore, ShortcutManager};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use copilot_brain::{
    AgentEngine, AgentEvent, AgentMode, AgentRunOptions, ApprovalBroker, ApprovalDecision,
    BrowserMcpClient, OverlayEvent, OverlayShape, PerceptionRouteEvent,
};
use llm_providers::{
    DeviceCodeResponse, FailoverNotice, OllamaStatusSnapshot, ProviderHealth, ProviderKind,
    ProviderModel, ProviderRegistry, ProviderUpdateInput, ProvidersSnapshot,
};
use os_engine::{
    focus_window as os_focus_window, inspect_active_window, launch_app as os_launch_app,
    list_open_windows as os_list_open_windows, AbortReason, Actuator, KillSwitch, LaunchResult,
    MouseSpeed, OpenWindowInfo, PauseReason, ScreenCapturer, UiSnapshot,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;
use vision_router::{GroundingResult, VisionRouter};

pub const AGENT_EVENT_CHANNEL: &str = "airnxy://agent-event";
pub const OVERLAY_EVENT_CHANNEL: &str = "airnxy://overlay-event";
pub const LEGACY_OVERLAY_CHANNEL: &str = "skydive:overlay";
pub const ROUTE_EVENT_CHANNEL: &str = "perception_route_changed";
pub const KILLSWITCH_EVENT_CHANNEL: &str = "airnxy://killswitch";
pub const VISION_CALLOUT_CHANNEL: &str = "airnxy://vision-callout";
pub const VISION_SCANNING_CHANNEL: &str = "airnxy://vision-scanning";
pub const FAILOVER_EVENT_CHANNEL: &str = "airnxy://failover";
pub const AGENT_PAUSED_CHANNEL: &str = "airnxy://agent-paused";
pub const HISTORY_UPDATED_CHANNEL: &str = "airnxy://history-updated";
pub const SETTINGS_UPDATED_CHANNEL: &str = "airnxy://settings-updated";
pub const WORKSPACE_NAVIGATE_CHANNEL: &str = "airnxy://workspace-navigate";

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

#[derive(Debug, Clone, Serialize)]
pub struct VisionScanningPayload {
    pub active: bool,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PauseEventPayload {
    pub reason: PauseReason,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenCapturePreview {
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize)]
struct WorkspaceNavigatePayload {
    pub tab: String,
}

pub struct ActiveRunTask {
    pub generation: u64,
    pub handle: tauri::async_runtime::JoinHandle<()>,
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
    pub run_generation: Arc<AtomicU64>,
    pub active_run: Arc<tokio::sync::Mutex<Option<ActiveRunTask>>>,
    pub steer_lock: Arc<tokio::sync::Mutex<()>>,
    pub settings: Arc<SettingsStore>,
    pub history: Arc<ActionHistoryStore>,
    pub workflows: Arc<WorkflowStore>,
    pub shortcuts: Arc<ShortcutManager>,
    pub workspace_opened_once: Arc<AtomicBool>,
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

#[allow(clippy::too_many_arguments)]
async fn spawn_agent_run(
    app: AppHandle,
    agent: Arc<AgentEngine>,
    history: Arc<ActionHistoryStore>,
    settings_store: Arc<SettingsStore>,
    agent_running: Arc<AtomicBool>,
    run_generation: Arc<AtomicU64>,
    active_run: Arc<tokio::sync::Mutex<Option<ActiveRunTask>>>,
    prompt: String,
    mode: AgentMode,
    mouse_speed: Option<MouseSpeed>,
) -> Result<(), String> {
    let mut active_guard = active_run.lock().await;
    agent_running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| "An agent session is already running.".to_string())?;

    let app_settings = settings_store.get().unwrap_or_default();
    let speed = mouse_speed.unwrap_or(app_settings.safety.action_speed);
    let options = AgentRunOptions {
        custom_system_instructions: app_settings.safety.custom_system_instructions,
        require_high_stakes_confirmation: app_settings.safety.require_high_stakes_confirmation,
        double_esc_kill_switch: app_settings.safety.double_esc_kill_switch,
        pause_on_user_input: app_settings.safety.pause_on_user_input,
    };

    let generation = run_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let guard = AgentRunGuard(Arc::clone(&agent_running));

    let prompt_for_history = prompt.clone();
    let handle = tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let run_started = Instant::now();
        let created_at_ms = now_unix_ms();

        let steps_buf: Arc<Mutex<Vec<ActionStepRecord>>> = Arc::new(Mutex::new(Vec::new()));
        let terminal_status: Arc<Mutex<HistoryStatus>> =
            Arc::new(Mutex::new(HistoryStatus::Completed));
        let final_message: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        let app_for_events = app.clone();
        let app_for_overlay = app.clone();
        let steps_for_events = Arc::clone(&steps_buf);
        let status_for_events = Arc::clone(&terminal_status);
        let msg_for_events = Arc::clone(&final_message);
        let vision_active = Arc::new(AtomicBool::new(false));
        let vision_active_for_events = Arc::clone(&vision_active);

        agent
            .run_prompt_with_options(
                prompt,
                mode,
                speed,
                options,
                move |event| {
                    let _ = app_for_events.emit(AGENT_EVENT_CHANNEL, &event);
                    match &event {
                        AgentEvent::Status { stage, message, .. } => {
                            if stage == "vision" {
                                vision_active_for_events.store(true, Ordering::SeqCst);
                                let _ = app_for_events.emit(
                                    VISION_SCANNING_CHANNEL,
                                    VisionScanningPayload {
                                        active: true,
                                        label: Some(message.clone()),
                                    },
                                );
                            } else if vision_active_for_events.swap(false, Ordering::SeqCst) {
                                let _ = app_for_events.emit(
                                    VISION_SCANNING_CHANNEL,
                                    VisionScanningPayload {
                                        active: false,
                                        label: None,
                                    },
                                );
                            }
                        }
                        AgentEvent::RouteChanged {
                            mode,
                            target_app,
                            latency_ms,
                            active_ref_count,
                        } => {
                            if vision_active_for_events.swap(false, Ordering::SeqCst) {
                                let _ = app_for_events.emit(
                                    VISION_SCANNING_CHANNEL,
                                    VisionScanningPayload {
                                        active: false,
                                        label: None,
                                    },
                                );
                            }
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
                        AgentEvent::Paused { .. } | AgentEvent::Done => {
                            if vision_active_for_events.swap(false, Ordering::SeqCst) {
                                let _ = app_for_events.emit(
                                    VISION_SCANNING_CHANNEL,
                                    VisionScanningPayload {
                                        active: false,
                                        label: None,
                                    },
                                );
                            }
                        }
                        AgentEvent::ProviderFailover {
                            from_provider,
                            to_provider,
                            model_used,
                            reason,
                            latency_ms,
                        } => {
                            let _ = app_for_events.emit(
                                FAILOVER_EVENT_CHANNEL,
                                FailoverNotice {
                                    from_provider: *from_provider,
                                    to_provider: *to_provider,
                                    model_used: model_used.clone(),
                                    reason: reason.clone(),
                                    latency_ms: *latency_ms,
                                },
                            );
                        }
                        AgentEvent::StepCompleted { step } => {
                            if let Ok(mut buf) = steps_for_events.lock() {
                                buf.push(step.clone());
                            }
                        }
                        AgentEvent::AssistantMessage { text } => {
                            if let Ok(mut msg) = msg_for_events.lock() {
                                *msg = Some(text.clone());
                            }
                        }
                        AgentEvent::Aborted { reason } => {
                            if vision_active_for_events.swap(false, Ordering::SeqCst) {
                                let _ = app_for_events.emit(
                                    VISION_SCANNING_CHANNEL,
                                    VisionScanningPayload {
                                        active: false,
                                        label: None,
                                    },
                                );
                            }
                            if let Ok(mut st) = status_for_events.lock() {
                                *st = HistoryStatus::Aborted;
                            }
                            if let Ok(mut msg) = msg_for_events.lock() {
                                if msg.is_none() {
                                    *msg = Some(reason.clone());
                                }
                            }
                        }
                        AgentEvent::Error { message } => {
                            if vision_active_for_events.swap(false, Ordering::SeqCst) {
                                let _ = app_for_events.emit(
                                    VISION_SCANNING_CHANNEL,
                                    VisionScanningPayload {
                                        active: false,
                                        label: None,
                                    },
                                );
                            }
                            if let Ok(mut st) = status_for_events.lock() {
                                *st = HistoryStatus::Failed;
                            }
                            if let Ok(mut msg) = msg_for_events.lock() {
                                *msg = Some(message.clone());
                            }
                        }
                        _ => {}
                    }
                },
                move |overlay_evt| {
                    let _ = emit_overlay_to_window(&app_for_overlay, &overlay_evt);
                },
            )
            .await;

        if vision_active.swap(false, Ordering::SeqCst) {
            let _ = app.emit(
                VISION_SCANNING_CHANNEL,
                VisionScanningPayload {
                    active: false,
                    label: None,
                },
            );
        }

        let recorded_entry = ActionHistoryEntry {
            id: Uuid::new_v4().to_string(),
            prompt: prompt_for_history,
            mode,
            status: terminal_status
                .lock()
                .map(|g| *g)
                .unwrap_or(HistoryStatus::Completed),
            total_latency_ms: run_started.elapsed().as_millis() as u64,
            created_at_ms,
            steps: steps_buf.lock().map(|g| g.clone()).unwrap_or_default(),
            final_message: final_message.lock().ok().and_then(|g| g.clone()),
        };

        if let Ok(saved) = history.record(recorded_entry) {
            let _ = app.emit(HISTORY_UPDATED_CHANNEL, &saved);
        }
    });

    *active_guard = Some(ActiveRunTask { generation, handle });
    Ok(())
}

// ============================================================================
// Preserved 18 Existing Commands
// ============================================================================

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

    spawn_agent_run(
        app,
        Arc::clone(&state.agent),
        Arc::clone(&state.history),
        Arc::clone(&state.settings),
        Arc::clone(&state.agent_running),
        Arc::clone(&state.run_generation),
        Arc::clone(&state.active_run),
        trimmed,
        mode,
        mouse_speed,
    )
    .await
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
    let _ = app.emit(
        VISION_SCANNING_CHANNEL,
        VisionScanningPayload {
            active: false,
            label: None,
        },
    );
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
    let _ = app.emit(
        VISION_SCANNING_CHANNEL,
        VisionScanningPayload {
            active: true,
            label: Some(format!("Reading screen for '{query}'...")),
        },
    );

    let outcome: Result<GroundingResult, String> = async {
        let frame =
            tauri::async_runtime::spawn_blocking(|| ScreenCapturer::default().capture_primary())
                .await
                .map_err(|e| format!("Screen capture task failed: {e}"))??;

        state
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
            .await
    }
    .await;

    let _ = app.emit(
        VISION_SCANNING_CHANNEL,
        VisionScanningPayload {
            active: false,
            label: None,
        },
    );

    let result = outcome?;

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

// ============================================================================
// New Commands (§3.2 & §5.2)
// ============================================================================

#[tauri::command]
pub async fn list_open_windows() -> Result<Vec<OpenWindowInfo>, String> {
    tauri::async_runtime::spawn_blocking(os_list_open_windows)
        .await
        .map_err(|e| format!("Window enumeration task failed: {e}"))?
}

#[tauri::command]
pub async fn focus_window(query: String, hwnd: Option<isize>) -> Result<OpenWindowInfo, String> {
    tauri::async_runtime::spawn_blocking(move || os_focus_window(&query, hwnd))
        .await
        .map_err(|e| format!("Focus window task failed: {e}"))?
}

#[tauri::command]
pub async fn launch_app(app_name: String) -> Result<LaunchResult, String> {
    tauri::async_runtime::spawn_blocking(move || os_launch_app(&app_name))
        .await
        .map_err(|e| format!("Launch app task failed: {e}"))?
}

#[tauri::command]
pub async fn browser_list_tabs(state: State<'_, OsEngineState>) -> Result<String, String> {
    state
        .browser_mcp
        .tabs("list", None, &state.kill_switch)
        .await
}

#[tauri::command]
pub async fn browser_switch_tab(
    state: State<'_, OsEngineState>,
    target: String,
) -> Result<String, String> {
    state
        .browser_mcp
        .tabs("switch", Some(&target), &state.kill_switch)
        .await
}

#[tauri::command]
pub async fn capture_screen() -> Result<ScreenCapturePreview, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let cap = ScreenCapturer::default().capture_primary()?;
        let data_url = format!(
            "data:image/jpeg;base64,{}",
            BASE64_STANDARD.encode(&cap.jpeg_bytes)
        );
        Ok(ScreenCapturePreview {
            width: cap.scaled_width,
            height: cap.scaled_height,
            data_url,
        })
    })
    .await
    .map_err(|e| format!("Capture screen task failed: {e}"))?
}

#[tauri::command]
pub async fn test_provider_connection(
    state: State<'_, OsEngineState>,
    kind: ProviderKind,
) -> Result<ProviderHealth, String> {
    state.providers.test_connection(kind).await
}

#[tauri::command]
pub fn set_routing_config(
    state: State<'_, OsEngineState>,
    allow_paid_fallback: bool,
    auto_failover: bool,
    request_timeout_secs: u64,
    max_retries: u8,
) -> Result<ProvidersSnapshot, String> {
    state.providers.set_routing_config(
        allow_paid_fallback,
        auto_failover,
        request_timeout_secs,
        max_retries,
    )
}

#[tauri::command]
pub fn pause_agent(state: State<'_, OsEngineState>) -> Result<(), String> {
    if !state.agent_running.load(Ordering::SeqCst) {
        return Err("No active agent run to pause.".to_string());
    }
    state.kill_switch.pause(PauseReason::ManualPause);
    Ok(())
}

#[tauri::command]
pub fn resume_agent(state: State<'_, OsEngineState>) -> Result<(), String> {
    state.kill_switch.resume();
    Ok(())
}

#[tauri::command]
pub async fn cancel_agent(app: AppHandle, state: State<'_, OsEngineState>) -> Result<(), String> {
    state.kill_switch.trigger(AbortReason::ManualStop);
    state.approvals.cancel_all();
    state.browser_mcp.shutdown().await;
    let _ = app.emit(KILLSWITCH_EVENT_CHANNEL, AbortReason::ManualStop);

    let prev = { state.active_run.lock().await.take() };
    if let Some(run) = prev {
        let _ = run.handle.await;
    }
    Ok(())
}

#[tauri::command]
pub async fn interrupt_and_steer_agent(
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

    let _steer_guard = state.steer_lock.lock().await;

    let prev = { state.active_run.lock().await.take() };
    if let Some(run) = prev {
        if state.agent_running.load(Ordering::SeqCst) {
            state.kill_switch.trigger(AbortReason::ManualStop);
            state.approvals.cancel_all();
            state.browser_mcp.shutdown().await;
        }
        let _ = run.handle.await;
    } else if state.agent_running.load(Ordering::SeqCst) {
        state.kill_switch.trigger(AbortReason::ManualStop);
        state.approvals.cancel_all();
        state.browser_mcp.shutdown().await;
        for _ in 0..50 {
            if !state.agent_running.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    state.kill_switch.reset();

    spawn_agent_run(
        app,
        Arc::clone(&state.agent),
        Arc::clone(&state.history),
        Arc::clone(&state.settings),
        Arc::clone(&state.agent_running),
        Arc::clone(&state.run_generation),
        Arc::clone(&state.active_run),
        trimmed,
        mode,
        mouse_speed,
    )
    .await
}

#[tauri::command]
pub fn get_app_settings(state: State<'_, OsEngineState>) -> Result<AppSettings, String> {
    state.settings.get()
}

#[tauri::command]
pub fn update_app_settings(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    settings: AppSettingsUpdate,
) -> Result<AppSettings, String> {
    let prev = state.settings.get()?;
    let requested_shortcut = settings
        .safety
        .as_ref()
        .and_then(|s| s.global_shortcut.clone())
        .filter(|s| !s.trim().is_empty() && s.trim() != prev.safety.global_shortcut);

    let mut updated = state.settings.update(settings)?;

    if let Some(shortcut_str) = requested_shortcut {
        match state
            .shortcuts
            .update_shortcut(&app, &state.kill_switch, &shortcut_str)
        {
            Ok(canonical) => {
                updated = state.settings.set_global_shortcut_value(&canonical)?;
            }
            Err(err) => {
                // Revert persisted shortcut string to previous value so disk & OS stay consistent.
                let _ = state
                    .settings
                    .set_global_shortcut_value(&prev.safety.global_shortcut);
                return Err(err);
            }
        }
    }

    state
        .kill_switch
        .set_double_esc_enabled(updated.safety.double_esc_kill_switch);
    state
        .kill_switch
        .set_pause_on_user_input(updated.safety.pause_on_user_input);
    state.actuator.set_speed(updated.safety.action_speed);

    let _ = app.emit(SETTINGS_UPDATED_CHANNEL, &updated);
    Ok(updated)
}

#[tauri::command]
pub fn update_global_shortcut(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    shortcut: String,
) -> Result<String, String> {
    let canonical = state
        .shortcuts
        .update_shortcut(&app, &state.kill_switch, &shortcut)?;
    let updated = state.settings.set_global_shortcut_value(&canonical)?;
    let _ = app.emit(SETTINGS_UPDATED_CHANNEL, &updated);
    Ok(canonical)
}

#[tauri::command]
pub fn open_workspace_window(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    tab: Option<String>,
) -> Result<(), String> {
    let workspace = app
        .get_webview_window("workspace")
        .ok_or_else(|| "Workspace window is not registered.".to_string())?;

    let clean_tab = tab.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());

    let was_opened = state.workspace_opened_once.swap(true, Ordering::SeqCst);
    if !was_opened {
        if let Some(ref target_tab) = clean_tab {
            if let Ok(mut current_url) = workspace.url() {
                current_url
                    .query_pairs_mut()
                    .clear()
                    .append_pair("tab", target_tab);
                let _ = workspace.navigate(current_url);
            }
        }
    } else if let Some(ref target_tab) = clean_tab {
        let _ = app.emit_to(
            "workspace",
            WORKSPACE_NAVIGATE_CHANNEL,
            WorkspaceNavigatePayload {
                tab: target_tab.clone(),
            },
        );
    }

    let _ = workspace.unminimize();
    workspace
        .show()
        .map_err(|e| format!("Failed showing workspace window: {e}"))?;
    let _ = workspace.set_focus();
    Ok(())
}

#[tauri::command]
pub fn toggle_hud_visibility(app: AppHandle, visible: Option<bool>) -> Result<bool, String> {
    let hud = app
        .get_webview_window("hud")
        .ok_or_else(|| "HUD window is not registered.".to_string())?;

    let currently_visible = hud.is_visible().unwrap_or(true);
    let target = visible.unwrap_or(!currently_visible);

    if target {
        hud.show()
            .map_err(|e| format!("Failed showing HUD window: {e}"))?;
        let _ = hud.set_focus();
    } else {
        hud.hide()
            .map_err(|e| format!("Failed hiding HUD window: {e}"))?;
    }

    Ok(target)
}

#[tauri::command]
pub fn list_action_history(
    state: State<'_, OsEngineState>,
) -> Result<Vec<ActionHistoryEntry>, String> {
    state.history.list()
}

#[tauri::command]
pub fn clear_action_history(state: State<'_, OsEngineState>) -> Result<(), String> {
    state.history.clear()
}

#[tauri::command]
pub async fn rerun_history_entry(
    app: AppHandle,
    state: State<'_, OsEngineState>,
    id: String,
) -> Result<(), String> {
    let entry = state
        .history
        .get(&id)?
        .ok_or_else(|| format!("History entry `{id}` not found."))?;

    state.kill_switch.ensure_healthy()?;

    spawn_agent_run(
        app,
        Arc::clone(&state.agent),
        Arc::clone(&state.history),
        Arc::clone(&state.settings),
        Arc::clone(&state.agent_running),
        Arc::clone(&state.run_generation),
        Arc::clone(&state.active_run),
        entry.prompt,
        entry.mode,
        None,
    )
    .await
}

#[tauri::command]
pub fn list_workflows(state: State<'_, OsEngineState>) -> Result<Vec<SavedWorkflow>, String> {
    state.workflows.list()
}

#[tauri::command]
pub fn save_workflow(
    state: State<'_, OsEngineState>,
    workflow: SavedWorkflow,
) -> Result<Vec<SavedWorkflow>, String> {
    state.workflows.save(workflow)
}

#[tauri::command]
pub fn delete_workflow(
    state: State<'_, OsEngineState>,
    id: String,
) -> Result<Vec<SavedWorkflow>, String> {
    state.workflows.delete(&id)
}

#[tauri::command]
pub async fn transcribe_audio(
    state: State<'_, OsEngineState>,
    audio_base64: String,
    mime_type: String,
    engine: String,
    endpoint: Option<String>,
    language: Option<String>,
) -> Result<String, String> {
    let payload_b64 = audio_base64
        .split_once("base64,")
        .map(|(_, b)| b)
        .unwrap_or(&audio_base64)
        .trim();
    if payload_b64.is_empty() {
        return Err("Audio payload is empty.".to_string());
    }

    let bytes = BASE64_STANDARD
        .decode(payload_b64)
        .map_err(|e| format!("Invalid base64 audio payload: {e}"))?;

    let ext = mime_extension(&mime_type);
    let filename = format!("recording.{ext}");
    let clean_mime = mime_type
        .split(';')
        .next()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("audio/webm")
        .to_string();

    let settings = state.settings.get().unwrap_or_default();
    let lang = language
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| settings.voice.language.clone());
    let short_lang = lang
        .split(['-', '_'])
        .next()
        .unwrap_or("en")
        .to_ascii_lowercase();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed building STT HTTP client: {e}"))?;

    let normalized_engine = engine.trim().to_ascii_lowercase();
    let boundary = format!("airnxy-stt-{}", Uuid::new_v4().simple());

    let mut fields: Vec<(&str, String)> = Vec::new();
    if !short_lang.is_empty() {
        fields.push(("language", short_lang));
    }

    let response = match normalized_engine.as_str() {
        "whisper_api" => {
            let api_key = state.settings.load_stt_api_key().ok_or_else(|| {
                "Whisper API key is not configured. Open Settings -> Voice & Audio to add your STT API key."
                    .to_string()
            })?;
            let url = endpoint
                .map(|e| e.trim().to_string())
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| "https://api.openai.com/v1/audio/transcriptions".to_string());
            fields.push(("model", "whisper-1".to_string()));
            let body_bytes =
                build_multipart_audio_body(&boundary, &filename, &clean_mime, &bytes, &fields);
            client
                .post(&url)
                .bearer_auth(api_key.expose())
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body_bytes)
                .send()
                .await
                .map_err(|e| format!("Whisper API request failed: {e}"))?
        }
        "whisper_local" => {
            let url = endpoint
                .map(|e| e.trim().to_string())
                .filter(|e| !e.is_empty())
                .or_else(|| {
                    let configured = settings.voice.stt_endpoint.trim();
                    (!configured.is_empty()).then(|| configured.to_string())
                })
                .unwrap_or_else(|| "http://127.0.0.1:8178/inference".to_string());
            fields.push(("response_format", "json".to_string()));
            let body_bytes =
                build_multipart_audio_body(&boundary, &filename, &clean_mime, &bytes, &fields);
            client
                .post(&url)
                .header(
                    reqwest::header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body_bytes)
                .send()
                .await
                .map_err(|e| format!("Local Whisper request failed ({url}): {e}"))?
        }
        other => {
            return Err(format!(
                "Unsupported backend STT engine `{other}` (expected `whisper_api` or `whisper_local`)."
            ));
        }
    };

    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| format!("Failed reading STT response body: {e}"))?;

    if !status.is_success() {
        return Err(format!(
            "STT endpoint returned HTTP {}: {}",
            status.as_u16(),
            body.chars().take(240).collect::<String>()
        ));
    }

    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&body) {
        if let Some(text) = parsed.get("text").and_then(serde_json::Value::as_str) {
            return Ok(text.trim().to_string());
        }
    }

    Ok(body.trim().to_string())
}

fn build_multipart_audio_body(
    boundary: &str,
    filename: &str,
    mime_type: &str,
    audio_bytes: &[u8],
    fields: &[(&str, String)],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(audio_bytes.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(audio_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn mime_extension(mime: &str) -> &'static str {
    let lower = mime.to_ascii_lowercase();
    if lower.contains("wav") {
        "wav"
    } else if lower.contains("ogg") {
        "ogg"
    } else if lower.contains("mp4") || lower.contains("m4a") {
        "m4a"
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        "mp3"
    } else {
        "webm"
    }
}
