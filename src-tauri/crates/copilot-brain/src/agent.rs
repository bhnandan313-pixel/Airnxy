use crate::browser_mcp::{extract_pending_confirmation, BrowserMcpClient};
use crate::safeguards::{
    evaluate_action, is_mutative_action, ApprovalBroker, ApprovalDecision, ApprovalRequest,
    RiskLevel, SafeguardDecision,
};
use crate::tools::{parse_tool_call, tool_definitions, ToolAction};
use llm_providers::{ChatRequest, ProviderRegistry};
use os_engine::{
    active_browser_document_bounds, inspect_active_window, invoke_by_runtime_id,
    project_css_box_to_norm, screen_to_norm, set_value_by_runtime_id, Actuator, KillSwitch,
    MonitorGeometry, MouseSpeed, ScreenCapturer, UiSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::sleep;
use uuid::Uuid;
use vision_router::{norm_to_screen_px, VisionRouter};

const MAX_AGENT_STEPS: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    Guide,
    Act,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptionMode {
    Browser,
    Copilot,
    Hybrid,
    VisionFallback,
    Idle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerceptionRouteEvent {
    pub mode: PerceptionMode,
    pub target_app: String,
    pub latency_ms: u64,
    pub active_ref_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlayShape {
    ArrowNote {
        id: String,
        norm_x: f32,
        norm_y: f32,
        text: String,
        color: String,
        bg_color: String,
        ttl_ms: u64,
    },
    CircleHighlight {
        id: String,
        norm_x: f32,
        norm_y: f32,
        radius_px: f32,
        label: Option<String>,
        color: String,
        ttl_ms: u64,
    },
    ToastBanner {
        id: String,
        text: String,
        color: String,
        bg_color: String,
        ttl_ms: u64,
    },
    RefBadge {
        id: String,
        norm_x: f32,
        norm_y: f32,
        ref_id: String,
        label: String,
        color: String,
        ttl_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum OverlayEvent {
    Add { shape: OverlayShape },
    Remove { id: String },
    Clear,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Status {
        stage: String,
        message: String,
    },
    AssistantMessage {
        text: String,
    },
    ApprovalRequired {
        request_id: String,
        action_summary: String,
        reason: String,
        risk_level: RiskLevel,
        norm_x: Option<f32>,
        norm_y: Option<f32>,
    },
    GhostCursor {
        x: i32,
        y: i32,
        norm_x: Option<f32>,
        norm_y: Option<f32>,
    },
    RouteChanged {
        mode: PerceptionMode,
        target_app: String,
        latency_ms: u64,
        active_ref_count: usize,
    },
    Aborted {
        reason: String,
    },
    Error {
        message: String,
    },
    Done,
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub mode: AgentMode,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            mode: AgentMode::Guide,
        }
    }
}

#[derive(Default)]
struct RunRouteTracker {
    used_browser: bool,
    used_native: bool,
    last_tool_error: Option<String>,
    evidence_guard_retried: bool,
}

impl RunRouteTracker {
    fn record_action(&mut self, action: &ToolAction) -> Option<PerceptionMode> {
        match action {
            ToolAction::BrowserOpen { .. }
            | ToolAction::BrowserSnapshot { .. }
            | ToolAction::BrowserClick { .. }
            | ToolAction::BrowserFill { .. }
            | ToolAction::BrowserPress { .. }
            | ToolAction::BrowserScroll { .. }
            | ToolAction::BrowserTabs { .. }
            | ToolAction::BrowserBack
            | ToolAction::BrowserWait { .. } => {
                self.used_browser = true;
            }
            ToolAction::InspectUiTree
            | ToolAction::ListOpenWindows
            | ToolAction::FocusWindow { .. }
            | ToolAction::LaunchApp { .. }
            | ToolAction::ClickUiElement { .. }
            | ToolAction::SetUiText { .. }
            | ToolAction::Click { .. }
            | ToolAction::DoubleClick { .. }
            | ToolAction::RightClick { .. }
            | ToolAction::TypeText { .. }
            | ToolAction::PressHotkey { .. }
            | ToolAction::Scroll { .. } => {
                self.used_native = true;
            }
            _ => {}
        }

        if self.used_browser && self.used_native {
            Some(PerceptionMode::Hybrid)
        } else if self.used_browser {
            Some(PerceptionMode::Browser)
        } else if self.used_native {
            Some(PerceptionMode::Copilot)
        } else {
            None
        }
    }
}

pub struct AgentEngine {
    providers: Arc<ProviderRegistry>,
    vision: Arc<VisionRouter>,
    browser: Arc<BrowserMcpClient>,
    actuator: Arc<Actuator>,
    killswitch: Arc<KillSwitch>,
    approvals: Arc<ApprovalBroker>,
}

impl AgentEngine {
    pub fn new(
        providers: Arc<ProviderRegistry>,
        vision: Arc<VisionRouter>,
        browser: Arc<BrowserMcpClient>,
        actuator: Arc<Actuator>,
        killswitch: Arc<KillSwitch>,
        approvals: Arc<ApprovalBroker>,
    ) -> Self {
        Self {
            providers,
            vision,
            browser,
            actuator,
            killswitch,
            approvals,
        }
    }

    pub async fn run_prompt<FE, FO>(
        &self,
        prompt: String,
        mode: AgentMode,
        mouse_speed: MouseSpeed,
        emit_event: FE,
        emit_overlay: FO,
    ) where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        FO: Fn(OverlayEvent) + Send + Sync + Clone + 'static,
    {
        if let Err(err) = self.killswitch.ensure_healthy() {
            emit_event(AgentEvent::Error { message: err });
            emit_event(AgentEvent::Done);
            return;
        }

        self.actuator.set_speed(mouse_speed);
        self.killswitch.reset();
        self.killswitch.set_agent_running(true);

        let result = self
            .run_loop(prompt, mode, emit_event.clone(), emit_overlay.clone())
            .await;

        self.killswitch.set_agent_running(false);

        if self.killswitch.is_aborted() {
            let reason = self
                .killswitch
                .abort_reason()
                .map(|r| r.description().to_string())
                .unwrap_or_else(|| "Stopped".to_string());
            emit_event(AgentEvent::Aborted { reason });
        } else if let Err(err) = result {
            emit_event(AgentEvent::Error { message: err });
        }

        emit_event(AgentEvent::Done);
    }

    async fn run_loop<FE, FO>(
        &self,
        prompt: String,
        mode: AgentMode,
        emit_event: FE,
        emit_overlay: FO,
    ) -> Result<(), String>
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        FO: Fn(OverlayEvent) + Send + Sync + Clone + 'static,
    {
        emit_event(AgentEvent::Status {
            stage: "perceiving".to_string(),
            message: "Reading active window context...".to_string(),
        });

        let geom = tokio::task::spawn_blocking(|| {
            ScreenCapturer::default()
                .primary_geometry()
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();

        let started_perceive = Instant::now();
        let mut latest_ui: Option<UiSnapshot> =
            tokio::task::spawn_blocking(move || inspect_active_window(geom).ok())
                .await
                .ok()
                .flatten();

        let open_windows_context = tokio::task::spawn_blocking(
            os_engine::window_manager::list_open_windows,
        )
        .await
        .map(|result| match result {
            Ok(windows) => format_open_windows(&windows),
            Err(error) => format!("OPEN WINDOWS (global desktop, t=0):\n(unavailable: {error})"),
        })
        .unwrap_or_else(|error| {
            format!("OPEN WINDOWS (global desktop, t=0):\n(unavailable: task join error: {error})")
        });

        let mut tracker = RunRouteTracker::default();
        let mut browser_context = String::new();
        let wants_browser = prompt_mentions_browser(&prompt)
            || latest_ui.as_ref().is_some_and(|u| u.is_browser_window);

        if wants_browser && self.browser.is_cdp_live() {
            if let Ok(snap) = self.browser.snapshot(true, &self.killswitch).await {
                tracker.used_browser = true;
                let ref_count = self.browser.active_ref_count();
                emit_event(AgentEvent::RouteChanged {
                    mode: PerceptionMode::Browser,
                    target_app: latest_ui
                        .as_ref()
                        .map(|u| u.window_title.clone())
                        .unwrap_or_else(|| "Browser".to_string()),
                    latency_ms: started_perceive.elapsed().as_millis() as u64,
                    active_ref_count: ref_count,
                });
                browser_context = format!(
                    "\nActive browser snapshot (agent-browser refs):\n{}",
                    truncate_chars(&snap, 5000)
                );
            }
        }

        if browser_context.is_empty() {
            let elem_count = latest_ui.as_ref().map(|u| u.elements.len()).unwrap_or(0);
            let initial_mode = if elem_count >= 3 {
                PerceptionMode::Copilot
            } else {
                PerceptionMode::VisionFallback
            };
            emit_event(AgentEvent::RouteChanged {
                mode: initial_mode,
                target_app: latest_ui
                    .as_ref()
                    .map(|u| u.window_title.clone())
                    .unwrap_or_else(|| "Desktop".to_string()),
                latency_ms: started_perceive.elapsed().as_millis() as u64,
                active_ref_count: elem_count,
            });
        }

        let ui_summary = latest_ui
            .as_ref()
            .map(|u| {
                let items: Vec<String> = u
                    .elements
                    .iter()
                    .take(40)
                    .map(|e| {
                        format!(
                            "- [{}] {} ({}) at ({:.0},{:.0})",
                            e.runtime_id, e.name, e.control_type, e.norm_x, e.norm_y
                        )
                    })
                    .collect();
                format!("Active window: {}\n{}", u.window_title, items.join("\n"))
            })
            .unwrap_or_else(|| {
                "Active window UIA unavailable; use locate_on_screen or browser tools.".to_string()
            });

        let system_prompt = build_system_prompt(mode);
        let tools = tool_definitions(mode == AgentMode::Act);

        let mut messages: Vec<Value> = vec![
            json!({ "role": "system", "content": system_prompt }),
            json!({
                "role": "user",
                "content": format!(
                    "User goal: {prompt}\n\n{ui_summary}{browser_context}\n\n{open_windows_context}"
                )
            }),
        ];

        for step in 1..=MAX_AGENT_STEPS {
            if self.killswitch.is_aborted() {
                return Ok(());
            }

            emit_event(AgentEvent::Status {
                stage: "thinking".to_string(),
                message: format!("Planning step {step}..."),
            });

            let response = self
                .providers
                .chat(ChatRequest {
                    messages: messages.clone(),
                    tools: tools.clone(),
                    temperature: 0.1,
                    is_vision: false,
                    prefer_precision_model: false,
                })
                .await?;

            if let Some(notice) = response.fallback_notice {
                emit_overlay(OverlayEvent::Add {
                    shape: OverlayShape::ToastBanner {
                        id: Uuid::new_v4().to_string(),
                        text: notice,
                        color: "#E0F2FE".to_string(),
                        bg_color: "rgba(15, 23, 42, 0.92)".to_string(),
                        ttl_ms: 4500,
                    },
                });
            }

            let msg = response.message;
            if msg.tool_calls.is_empty() {
                if let Some(text) = msg.content.filter(|s| !s.trim().is_empty()) {
                    // Evidence Verification Guard: prevent claiming success immediately after a failed tool call.
                    if let Some(ref last_err) = tracker.last_tool_error {
                        if !tracker.evidence_guard_retried && looks_like_false_success_claim(&text)
                        {
                            tracker.evidence_guard_retried = true;
                            messages.push(json!({
                                "role": "assistant",
                                "content": text
                            }));
                            messages.push(json!({
                                "role": "user",
                                "content": format!(
                                    "[VERIFICATION GUARD] Your previous tool call failed with `{last_err}`, so the action is NOT verified complete. Either recover using an appropriate tool or clearly report the failure to the user."
                                )
                            }));
                            continue;
                        }
                    }
                    emit_event(AgentEvent::AssistantMessage { text });
                }
                return Ok(());
            }

            messages.push(json!({
                "role": "assistant",
                "content": msg.content,
                "tool_calls": msg.tool_calls
            }));

            for tc in msg.tool_calls {
                if self.killswitch.is_aborted() {
                    return Ok(());
                }

                let tool_output = match parse_tool_call(&tc.function.name, &tc.function.arguments) {
                    Ok(action) => {
                        self.execute_tool(
                            action,
                            mode,
                            geom,
                            &mut latest_ui,
                            &mut tracker,
                            &emit_event,
                            &emit_overlay,
                        )
                        .await
                    }
                    Err(parse_err) => json!({ "ok": false, "error": parse_err }),
                };

                if tool_output.get("ok").and_then(Value::as_bool) == Some(false) {
                    let err_summary = tool_output
                        .get("error")
                        .or_else(|| tool_output.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("tool returned ok=false")
                        .to_string();
                    tracker.last_tool_error = Some(err_summary);
                } else {
                    tracker.last_tool_error = None;
                }

                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tc.id,
                    "content": truncate_chars(&tool_output.to_string(), 6500)
                }));
            }
        }

        emit_event(AgentEvent::AssistantMessage {
            text: "Reached the maximum step limit for this turn. Ask me to continue if more steps are needed."
                .to_string(),
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_tool<FE, FO>(
        &self,
        action: ToolAction,
        mode: AgentMode,
        geom: MonitorGeometry,
        latest_ui: &mut Option<UiSnapshot>,
        tracker: &mut RunRouteTracker,
        emit_event: &FE,
        emit_overlay: &FO,
    ) -> Value
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        FO: Fn(OverlayEvent) + Send + Sync + Clone + 'static,
    {
        if mode == AgentMode::Guide && is_mutative_action(&action) {
            return json!({
                "ok": false,
                "error": "Blocked: Guide mode cannot click, type, or mutate the browser. Use overlay callouts instead."
            });
        }

        let target_coords = self.resolve_action_coords(&action, geom, latest_ui).await;
        let active_title = latest_ui.as_ref().map(|u| u.window_title.as_str());

        match evaluate_action(
            &action,
            mode == AgentMode::Act,
            self.browser.allowed_domains(),
            active_title,
            target_coords,
        ) {
            SafeguardDecision::Allow => {}
            SafeguardDecision::Block(reason) => {
                return json!({ "ok": false, "blocked": true, "error": reason });
            }
            SafeguardDecision::RequireApproval(req) => {
                let decision = self
                    .request_user_approval(req, emit_event, emit_overlay)
                    .await;
                if decision != ApprovalDecision::Approved {
                    return json!({ "ok": false, "denied": true, "message": "User denied this action." });
                }
            }
        }

        let next_route_mode = tracker.record_action(&action);

        let output = match action {
            ToolAction::InspectUiTree => {
                let started = Instant::now();
                let res = tokio::task::spawn_blocking(move || inspect_active_window(geom)).await;
                match res {
                    Ok(Ok(snap)) => {
                        let count = snap.elements.len();
                        let title = snap.window_title.clone();
                        *latest_ui = Some(snap.clone());
                        emit_event(AgentEvent::RouteChanged {
                            mode: next_route_mode.unwrap_or(PerceptionMode::Copilot),
                            target_app: title.clone(),
                            latency_ms: started.elapsed().as_millis() as u64,
                            active_ref_count: count,
                        });
                        json!({ "ok": true, "window_title": title, "elements": snap.elements })
                    }
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": format!("UIA task panic: {e}") }),
                }
            }
            ToolAction::ListOpenWindows => {
                let res =
                    tokio::task::spawn_blocking(os_engine::window_manager::list_open_windows).await;
                match res {
                    Ok(Ok(windows)) => json!({ "ok": true, "windows": windows }),
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": format!("Task join error: {e}") }),
                }
            }
            ToolAction::FocusWindow { query, hwnd } => {
                emit_event(AgentEvent::Status {
                    stage: "acting".to_string(),
                    message: format!("Focusing window '{query}'..."),
                });
                let query_for_task = query.clone();
                let res = tokio::task::spawn_blocking(move || {
                    os_engine::window_manager::focus_window(&query_for_task, hwnd)
                })
                .await;
                match res {
                    Ok(Ok(window)) => {
                        sleep(Duration::from_millis(250)).await;
                        self.attach_native_observation(
                            json!({ "ok": true, "window": window }),
                            geom,
                            latest_ui,
                        )
                        .await
                    }
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": format!("Task join error: {e}") }),
                }
            }
            ToolAction::LaunchApp { app_name } => {
                emit_event(AgentEvent::Status {
                    stage: "acting".to_string(),
                    message: format!("Launching '{app_name}'..."),
                });
                let app_for_task = app_name.clone();
                let res = tokio::task::spawn_blocking(move || {
                    os_engine::window_manager::launch_app(&app_for_task)
                })
                .await;
                match res {
                    Ok(Ok(launch)) => {
                        let delay_ms = if launch.action == "launched" {
                            700
                        } else {
                            250
                        };
                        sleep(Duration::from_millis(delay_ms)).await;
                        self.attach_native_observation(
                            json!({ "ok": true, "result": launch }),
                            geom,
                            latest_ui,
                        )
                        .await
                    }
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": format!("Task join error: {e}") }),
                }
            }
            ToolAction::LocateOnScreen {
                query,
                zoom_precision,
            } => {
                emit_event(AgentEvent::Status {
                    stage: "vision".to_string(),
                    message: format!("Locating '{query}' on screen..."),
                });
                let started = Instant::now();
                let capture =
                    tokio::task::spawn_blocking(|| ScreenCapturer::default().capture_primary())
                        .await;

                let screen = match capture {
                    Ok(Ok(cap)) => cap,
                    Ok(Err(e)) => return json!({ "ok": false, "error": e }),
                    Err(e) => {
                        return json!({ "ok": false, "error": format!("Capture panic: {e}") });
                    }
                };

                let vision_fut = self.vision.locate_on_screen(
                    screen.jpeg_bytes,
                    screen.geometry.origin_x,
                    screen.geometry.origin_y,
                    screen.geometry.width,
                    screen.geometry.height,
                    &query,
                    zoom_precision,
                );
                tokio::pin!(vision_fut);

                let vision_outcome = loop {
                    if self.killswitch.is_aborted() {
                        break Err("Vision grounding aborted by kill switch".to_string());
                    }
                    tokio::select! {
                        res = &mut vision_fut => break res,
                        _ = sleep(Duration::from_millis(80)) => {
                            if self.killswitch.is_aborted() {
                                break Err("Vision grounding aborted by kill switch".to_string());
                            }
                        }
                    }
                };

                match vision_outcome {
                    Ok(res) => {
                        let target_app = if res.active_app == "Desktop" {
                            latest_ui
                                .as_ref()
                                .map(|u| u.window_title.clone())
                                .unwrap_or_else(|| res.active_app.clone())
                        } else {
                            res.active_app.clone()
                        };
                        let latency_ms = if res.latency_ms > 0 {
                            res.latency_ms
                        } else {
                            started.elapsed().as_millis() as u64
                        };
                        emit_event(AgentEvent::RouteChanged {
                            mode: PerceptionMode::VisionFallback,
                            target_app,
                            latency_ms,
                            active_ref_count: res.elements.len(),
                        });
                        json!({ "ok": true, "result": res })
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::ShowArrowNote {
                norm_x,
                norm_y,
                text,
                ttl_ms,
            } => {
                emit_overlay(OverlayEvent::Add {
                    shape: OverlayShape::ArrowNote {
                        id: Uuid::new_v4().to_string(),
                        norm_x,
                        norm_y,
                        text,
                        color: "#38BDF8".to_string(),
                        bg_color: "rgba(15, 23, 42, 0.92)".to_string(),
                        ttl_ms: ttl_ms.unwrap_or(9000),
                    },
                });
                json!({ "ok": true })
            }
            ToolAction::ShowCircleHighlight {
                norm_x,
                norm_y,
                radius_px,
                label,
                ttl_ms,
            } => {
                emit_overlay(OverlayEvent::Add {
                    shape: OverlayShape::CircleHighlight {
                        id: Uuid::new_v4().to_string(),
                        norm_x,
                        norm_y,
                        radius_px,
                        label,
                        color: "#38BDF8".to_string(),
                        ttl_ms: ttl_ms.unwrap_or(9000),
                    },
                });
                json!({ "ok": true })
            }
            ToolAction::ShowToast { text, ttl_ms } => {
                emit_overlay(OverlayEvent::Add {
                    shape: OverlayShape::ToastBanner {
                        id: Uuid::new_v4().to_string(),
                        text,
                        color: "#F8FAFC".to_string(),
                        bg_color: "rgba(15, 23, 42, 0.92)".to_string(),
                        ttl_ms: ttl_ms.unwrap_or(6000),
                    },
                });
                json!({ "ok": true })
            }
            ToolAction::ClearOverlays => {
                emit_overlay(OverlayEvent::Clear);
                json!({ "ok": true })
            }
            ToolAction::Click { norm_x, norm_y, .. } => {
                let (sx, sy) = norm_to_screen_px(
                    norm_x,
                    norm_y,
                    geom.origin_x,
                    geom.origin_y,
                    geom.width,
                    geom.height,
                );
                let res = self
                    .run_mouse_action(geom, emit_event, move |act, emit, g| {
                        act.click(sx, sy, enigo::Button::Left, |x, y| {
                            let (nx, ny) = screen_to_norm(x, y, g);
                            emit(AgentEvent::GhostCursor {
                                x,
                                y,
                                norm_x: Some(nx),
                                norm_y: Some(ny),
                            });
                        })
                    })
                    .await;
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::DoubleClick { norm_x, norm_y, .. } => {
                let (sx, sy) = norm_to_screen_px(
                    norm_x,
                    norm_y,
                    geom.origin_x,
                    geom.origin_y,
                    geom.width,
                    geom.height,
                );
                let res = self
                    .run_mouse_action(geom, emit_event, move |act, emit, g| {
                        act.double_click(sx, sy, |x, y| {
                            let (nx, ny) = screen_to_norm(x, y, g);
                            emit(AgentEvent::GhostCursor {
                                x,
                                y,
                                norm_x: Some(nx),
                                norm_y: Some(ny),
                            });
                        })
                    })
                    .await;
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::RightClick { norm_x, norm_y, .. } => {
                let (sx, sy) = norm_to_screen_px(
                    norm_x,
                    norm_y,
                    geom.origin_x,
                    geom.origin_y,
                    geom.width,
                    geom.height,
                );
                let res = self
                    .run_mouse_action(geom, emit_event, move |act, emit, g| {
                        act.click(sx, sy, enigo::Button::Right, |x, y| {
                            let (nx, ny) = screen_to_norm(x, y, g);
                            emit(AgentEvent::GhostCursor {
                                x,
                                y,
                                norm_x: Some(nx),
                                norm_y: Some(ny),
                            });
                        })
                    })
                    .await;
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::TypeText { text } => {
                let act = Arc::clone(&self.actuator);
                let res = match tokio::task::spawn_blocking(move || act.type_text(&text)).await {
                    Ok(Ok(())) => json!({ "ok": true }),
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                };
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::PressHotkey { keys } => {
                let act = Arc::clone(&self.actuator);
                let res = match tokio::task::spawn_blocking(move || act.press_hotkey(&keys)).await {
                    Ok(Ok(())) => json!({ "ok": true }),
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                };
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::Scroll { clicks } => {
                let act = Arc::clone(&self.actuator);
                match tokio::task::spawn_blocking(move || act.scroll(clicks)).await {
                    Ok(Ok(())) => json!({ "ok": true }),
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                }
            }
            ToolAction::ClickUiElement { runtime_id, .. } => {
                let res =
                    match tokio::task::spawn_blocking(move || invoke_by_runtime_id(&runtime_id))
                        .await
                    {
                        Ok(Ok(msg)) => json!({ "ok": true, "message": msg }),
                        Ok(Err(e)) => json!({ "ok": false, "error": e }),
                        Err(e) => json!({ "ok": false, "error": e.to_string() }),
                    };
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::SetUiText {
                runtime_id, text, ..
            } => {
                let res = match tokio::task::spawn_blocking(move || {
                    set_value_by_runtime_id(&runtime_id, &text)
                })
                .await
                {
                    Ok(Ok(msg)) => json!({ "ok": true, "message": msg }),
                    Ok(Err(e)) => json!({ "ok": false, "error": e }),
                    Err(e) => json!({ "ok": false, "error": e.to_string() }),
                };
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::BrowserOpen { url } => {
                emit_event(AgentEvent::Status {
                    stage: "browser".to_string(),
                    message: format!("Opening {url}..."),
                });
                let started = Instant::now();
                match self.browser.open_url(&url, &self.killswitch).await {
                    Ok(snap) => {
                        self.emit_browser_route(
                            emit_event,
                            next_route_mode.unwrap_or(PerceptionMode::Browser),
                            &url,
                            started.elapsed().as_millis() as u64,
                        );
                        json!({ "ok": true, "snapshot": truncate_chars(&snap, 5000) })
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserSnapshot { interactive } => {
                let started = Instant::now();
                match self.browser.snapshot(interactive, &self.killswitch).await {
                    Ok(snap) => {
                        self.emit_browser_route(
                            emit_event,
                            next_route_mode.unwrap_or(PerceptionMode::Browser),
                            "Browser",
                            started.elapsed().as_millis() as u64,
                        );
                        json!({ "ok": true, "snapshot": truncate_chars(&snap, 5500) })
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserClick { ref_id, label } => {
                if let Some((nx, ny)) = target_coords {
                    emit_overlay(OverlayEvent::Add {
                        shape: OverlayShape::RefBadge {
                            id: Uuid::new_v4().to_string(),
                            norm_x: nx,
                            norm_y: ny,
                            ref_id: ref_id.clone(),
                            label: if label.is_empty() {
                                ref_id.clone()
                            } else {
                                label
                            },
                            color: "#38BDF8".to_string(),
                            ttl_ms: 2800,
                        },
                    });
                }
                match self.browser.click_ref(&ref_id, &self.killswitch).await {
                    Ok(raw) => {
                        self.finish_browser_action(
                            raw,
                            target_coords,
                            next_route_mode.unwrap_or(PerceptionMode::Browser),
                            emit_event,
                            emit_overlay,
                        )
                        .await
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserFill { ref_id, value, .. } => {
                match self
                    .browser
                    .fill_ref(&ref_id, &value, &self.killswitch)
                    .await
                {
                    Ok(raw) => {
                        self.finish_browser_action(
                            raw,
                            target_coords,
                            next_route_mode.unwrap_or(PerceptionMode::Browser),
                            emit_event,
                            emit_overlay,
                        )
                        .await
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserPress { key } => {
                match self.browser.press_key(&key, &self.killswitch).await {
                    Ok(raw) => {
                        self.finish_browser_action(
                            raw,
                            None,
                            next_route_mode.unwrap_or(PerceptionMode::Browser),
                            emit_event,
                            emit_overlay,
                        )
                        .await
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserScroll { direction, pixels } => {
                match self
                    .browser
                    .scroll(&direction, pixels, &self.killswitch)
                    .await
                {
                    Ok(msg) => json!({ "ok": true, "result": msg }),
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserTabs { action, target } => {
                match self
                    .browser
                    .tabs(&action, target.as_deref(), &self.killswitch)
                    .await
                {
                    Ok(msg) => json!({ "ok": true, "result": msg }),
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            ToolAction::BrowserBack => match self.browser.back(&self.killswitch).await {
                Ok(raw) => {
                    self.finish_browser_action(
                        raw,
                        None,
                        next_route_mode.unwrap_or(PerceptionMode::Browser),
                        emit_event,
                        emit_overlay,
                    )
                    .await
                }
                Err(e) => json!({ "ok": false, "error": e }),
            },
            ToolAction::BrowserWait { ms } => {
                sleep(Duration::from_millis(ms.min(5000))).await;
                json!({ "ok": true })
            }
        };

        if let Some(mode_override) = next_route_mode {
            if mode_override == PerceptionMode::Hybrid {
                emit_event(AgentEvent::RouteChanged {
                    mode: PerceptionMode::Hybrid,
                    target_app: latest_ui
                        .as_ref()
                        .map(|u| u.window_title.clone())
                        .unwrap_or_else(|| "Browser + Desktop".to_string()),
                    latency_ms: 0,
                    active_ref_count: self.browser.active_ref_count(),
                });
            }
        }

        output
    }

    async fn attach_native_observation(
        &self,
        mut base: Value,
        geom: MonitorGeometry,
        latest_ui: &mut Option<UiSnapshot>,
    ) -> Value {
        if base.get("ok").and_then(Value::as_bool) != Some(true) {
            return base;
        }
        let prev_title = latest_ui.as_ref().map(|u| u.window_title.clone());
        let prev_count = latest_ui.as_ref().map(|u| u.elements.len()).unwrap_or(0);

        sleep(Duration::from_millis(120)).await;
        if let Ok(Ok(snap)) = tokio::task::spawn_blocking(move || inspect_active_window(geom)).await
        {
            let window_changed = prev_title
                .as_deref()
                .is_some_and(|prev| prev != snap.window_title);
            let new_count = snap.elements.len();
            let delta = new_count as isize - prev_count as isize;
            if let Some(obj) = base.as_object_mut() {
                obj.insert(
                    "post_action_observation".to_string(),
                    json!({
                        "window_title": snap.window_title,
                        "window_changed": window_changed,
                        "element_count": new_count,
                        "element_delta": delta,
                    }),
                );
            }
            *latest_ui = Some(snap);
        }
        base
    }

    async fn finish_browser_action<FE, FO>(
        &self,
        raw_result: String,
        coords: Option<(f32, f32)>,
        route_mode: PerceptionMode,
        emit_event: &FE,
        emit_overlay: &FO,
    ) -> Value
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        FO: Fn(OverlayEvent) + Send + Sync + Clone + 'static,
    {
        if let Some(pending) = extract_pending_confirmation(&raw_result) {
            let req = ApprovalRequest {
                request_id: Uuid::new_v4().to_string(),
                action_summary: pending.summary.clone(),
                reason:
                    "Vercel Labs agent-browser paused this sensitive action for your confirmation."
                        .to_string(),
                risk_level: RiskLevel::High,
                norm_x: coords.map(|(x, _)| x),
                norm_y: coords.map(|(_, y)| y),
            };
            let decision = self
                .request_user_approval(req, emit_event, emit_overlay)
                .await;
            let approved = decision == ApprovalDecision::Approved;
            match self
                .browser
                .confirm_pending(&pending.confirmation_id, approved, &self.killswitch)
                .await
            {
                Ok(confirmed_text) => {
                    if !approved {
                        return json!({ "ok": false, "denied": true, "result": confirmed_text });
                    }
                    sleep(Duration::from_millis(250)).await;
                    let snap = self.browser.snapshot(true, &self.killswitch).await.ok();
                    return json!({
                        "ok": true,
                        "confirmed": true,
                        "result": confirmed_text,
                        "snapshot": snap.map(|s| truncate_chars(&s, 4500))
                    });
                }
                Err(e) => return json!({ "ok": false, "error": e }),
            }
        }

        sleep(Duration::from_millis(220)).await;
        let started = Instant::now();
        let snapshot = self.browser.snapshot(true, &self.killswitch).await.ok();
        self.emit_browser_route(
            emit_event,
            route_mode,
            "Browser",
            started.elapsed().as_millis() as u64,
        );
        json!({
            "ok": true,
            "result": raw_result,
            "snapshot": snapshot.map(|s| truncate_chars(&s, 4500))
        })
    }

    async fn request_user_approval<FE, FO>(
        &self,
        req: ApprovalRequest,
        emit_event: &FE,
        emit_overlay: &FO,
    ) -> ApprovalDecision
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        FO: Fn(OverlayEvent) + Send + Sync + Clone + 'static,
    {
        let rx = self.approvals.register(&req.request_id);
        let circle_id = format!("approve-{}", req.request_id);

        if let (Some(nx), Some(ny)) = (req.norm_x, req.norm_y) {
            emit_overlay(OverlayEvent::Add {
                shape: OverlayShape::CircleHighlight {
                    id: circle_id.clone(),
                    norm_x: nx,
                    norm_y: ny,
                    radius_px: 44.0,
                    label: Some("Approve?".to_string()),
                    color: "#F59E0B".to_string(),
                    ttl_ms: 60_000,
                },
            });
        }

        emit_event(AgentEvent::Status {
            stage: "awaiting_approval".to_string(),
            message: format!("Approval needed: {}", req.action_summary),
        });
        emit_event(AgentEvent::ApprovalRequired {
            request_id: req.request_id.clone(),
            action_summary: req.action_summary,
            reason: req.reason,
            risk_level: req.risk_level,
            norm_x: req.norm_x,
            norm_y: req.norm_y,
        });

        let decision = tokio::select! {
            res = rx => res.unwrap_or(ApprovalDecision::Denied),
            _ = async {
                loop {
                    if self.killswitch.is_aborted() {
                        break;
                    }
                    sleep(Duration::from_millis(80)).await;
                }
            } => ApprovalDecision::Denied,
        };

        emit_overlay(OverlayEvent::Remove { id: circle_id });
        decision
    }

    async fn resolve_action_coords(
        &self,
        action: &ToolAction,
        geom: MonitorGeometry,
        latest_ui: &Option<UiSnapshot>,
    ) -> Option<(f32, f32)> {
        match action {
            ToolAction::Click { norm_x, norm_y, .. }
            | ToolAction::DoubleClick { norm_x, norm_y, .. }
            | ToolAction::RightClick { norm_x, norm_y, .. } => Some((*norm_x, *norm_y)),
            ToolAction::ClickUiElement { runtime_id, .. }
            | ToolAction::SetUiText { runtime_id, .. } => latest_ui.as_ref().and_then(|snap| {
                snap.elements
                    .iter()
                    .find(|e| e.runtime_id == *runtime_id)
                    .map(|e| (e.norm_x, e.norm_y))
            }),
            ToolAction::BrowserClick { ref_id, .. } | ToolAction::BrowserFill { ref_id, .. } => {
                let b = self.browser.get_box(ref_id, &self.killswitch).await?;
                let doc_bounds = latest_ui
                    .as_ref()
                    .and_then(|u| u.document_bounds)
                    .or_else(|| tokio::task::block_in_place(active_browser_document_bounds));
                let dpr = b.dpr.unwrap_or(1.0);
                project_css_box_to_norm(b.x, b.y, b.width, b.height, dpr, doc_bounds, geom)
            }
            _ => None,
        }
    }

    async fn run_mouse_action<FE, F>(
        &self,
        geom: MonitorGeometry,
        emit_event: &FE,
        work: F,
    ) -> Value
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        F: FnOnce(&Actuator, &FE, MonitorGeometry) -> Result<(), String> + Send + 'static,
    {
        let act = Arc::clone(&self.actuator);
        let emit = emit_event.clone();
        match tokio::task::spawn_blocking(move || work(&act, &emit, geom)).await {
            Ok(Ok(())) => json!({ "ok": true }),
            Ok(Err(e)) => json!({ "ok": false, "error": e }),
            Err(e) => json!({ "ok": false, "error": e.to_string() }),
        }
    }

    fn emit_browser_route<FE>(
        &self,
        emit_event: &FE,
        mode: PerceptionMode,
        target: &str,
        latency_ms: u64,
    ) where
        FE: Fn(AgentEvent),
    {
        emit_event(AgentEvent::RouteChanged {
            mode,
            target_app: target.to_string(),
            latency_ms,
            active_ref_count: self.browser.active_ref_count(),
        });
    }
}

/// Heuristic guard catching responses that claim an action succeeded right after a tool
/// returned `ok: false`, without acknowledging any failure or block.
pub fn looks_like_false_success_claim(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let acknowledges_failure = [
        "failed",
        "couldn't",
        "could not",
        "unable",
        "blocked",
        "denied",
        "error",
        "cannot",
        "can't",
        "not found",
    ]
    .iter()
    .any(|w| lower.contains(w));

    if acknowledges_failure {
        return false;
    }

    [
        "successfully",
        "i have clicked",
        "i clicked",
        "i opened",
        "i have opened",
        "submitted",
        "completed",
        "done!",
        "filled in",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

fn prompt_mentions_browser(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("browser")
        || lower.contains("website")
        || lower.contains("webpage")
        || lower.contains("chrome")
        || lower.contains("tab")
        || lower.contains(".com")
        || lower.contains(".org")
        || lower.contains(".io")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    format!("{truncated}\n...[truncated]")
}

fn format_open_windows(windows: &[os_engine::OpenWindowInfo]) -> String {
    if windows.is_empty() {
        return "OPEN WINDOWS (global desktop, t=0):\n(none reported)".to_string();
    }
    let mut lines = vec!["OPEN WINDOWS (global desktop, t=0):".to_string()];
    for window in windows.iter().take(20) {
        if window.process_name.is_empty() {
            lines.push(format!("- {} (hwnd={})", window.title, window.hwnd));
        } else {
            lines.push(format!(
                "- [{}] {} (hwnd={})",
                window.process_name, window.title, window.hwnd
            ));
        }
    }
    lines.join("\n")
}

const SMART_MULTI_STEP_PLANNING_RULES: &str = "SMART MULTI-STEP PLANNING RULES (FOLLOW IN STRICT ORDER):\n\
1. NEVER type a website URL or app name into an unrelated search bar on the currently focused screen.\n\
2. FOR WEBSITES & WEB APPS (e.g., YouTube, Gmail, GitHub, ChatGPT, Google):\n\
   - First check `open_windows` (or active browser tabs).\n\
   - If the site is already open in a browser window, call `focus_window` or switch to that tab.\n\
   - Otherwise, call `browser_open` with the direct URL (e.g., \"https://www.youtube.com\"). Do NOT hunt for a Chrome icon or use the Start menu—`browser_open` automatically attaches to Chrome or launches a browser.\n\
3. FOR DESKTOP APPS (e.g., Chrome, VS Code, Notepad, Spotify, File Explorer):\n\
   - Check `open_windows` first. If already running, call `focus_window`.\n\
   - If not running, call `launch_app(app_name)` directly. Never click the Windows Start button to search for apps.\n\
4. FOR MULTI-STEP GOALS (e.g., \"open YouTube and play lofi\"):\n\
   - Step 1: Complete navigation or app launch first (`browser_open` / `launch_app` / `focus_window`).\n\
   - Step 2: Read the fresh post-action snapshot.\n\
   - Step 3: Execute the follow-up actions (search, fill, click) until the entire user goal is verified complete.";

fn build_system_prompt(mode: AgentMode) -> String {
    let base = match mode {
        AgentMode::Guide => concat!(
            "You are Airnxy in GUIDE mode (read-only visual coach).\n",
            "Inspect the screen using inspect_ui_tree, browser_snapshot, or locate_on_screen, ",
            "then highlight where the user should click using show_arrow_note or show_circle_highlight.\n",
            "Never claim you clicked or typed anything in Guide mode. Keep final replies concise (1-2 sentences)."
        )
        .to_string(),
        AgentMode::Act => concat!(
            "You are Airnxy in ACT mode (precision Windows desktop & web agent).\n",
            "Routing priority:\n",
            "1. For web tasks, prefer Vercel Labs agent-browser tools (browser_open, browser_snapshot, browser_click, browser_fill, browser_press, browser_tabs).\n",
            "2. For native Windows apps, prefer inspect_ui_tree + click_ui_element / set_ui_text.\n",
            "3. Fall back to locate_on_screen + click / type_text when accessibility refs are unavailable.\n",
            "Verify your action succeeded from tool output before declaring completion. Keep final replies concise."
        )
        .to_string(),
    };
    format!("{base}\n{SMART_MULTI_STEP_PLANNING_RULES}")
}

#[cfg(test)]
mod tests {
    use super::{
        build_system_prompt, format_open_windows, looks_like_false_success_claim, AgentMode,
    };

    #[test]
    fn open_windows_context_and_planner_rules_are_present() {
        let windows = vec![os_engine::OpenWindowInfo {
            hwnd: 12345,
            pid: 42,
            title: "YouTube - Google Chrome".to_string(),
            process_name: "chrome.exe".to_string(),
        }];
        let formatted = format_open_windows(&windows);
        assert!(formatted.contains("- [chrome.exe] YouTube - Google Chrome (hwnd=12345)"));

        let prompt = build_system_prompt(AgentMode::Act);
        assert!(prompt.contains("SMART MULTI-STEP PLANNING RULES (FOLLOW IN STRICT ORDER):"));
        assert!(
            prompt.contains("NEVER type a website URL or app name into an unrelated search bar")
        );
        assert!(prompt.contains("launch_app(app_name)"));
    }

    #[test]
    fn detects_unverified_success_claims_without_flagging_honest_failure_reports() {
        assert!(looks_like_false_success_claim(
            "I clicked the Submit button and completed your checkout!"
        ));
        assert!(!looks_like_false_success_claim(
            "I tried to open that URL, but navigation was blocked by Airnxy's security policy."
        ));
    }
}
