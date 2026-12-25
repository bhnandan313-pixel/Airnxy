use crate::browser_mcp::{extract_pending_confirmation, BrowserMcpClient};
use crate::safeguards::{
    evaluate_action_with_options, is_mutative_action, ApprovalBroker, ApprovalDecision,
    ApprovalRequest, RiskLevel, SafeguardDecision,
};
use crate::tools::{parse_tool_call, tool_definitions, ToolAction};
use llm_providers::{ChatRequest, ChatResponse, ProviderKind, ProviderRegistry};
use os_engine::{
    active_browser_document_bounds, encode_thumbnail_data_url, encode_thumbnail_jpeg,
    inspect_active_window, invoke_by_runtime_id, project_css_box_to_norm, screen_to_norm,
    set_value_by_runtime_id, Actuator, ActuatorError, KillSwitch, MonitorGeometry, MouseSpeed,
    PauseReason, ScreenCapturer, UiSnapshot, DEFAULT_THUMBNAIL_MAX_DIM,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::time::sleep;
use uuid::Uuid;
use vision_router::{norm_to_screen_px, VisionRouter};

const MAX_AGENT_STEPS: usize = 14;
const MAX_TOOL_RESULT_CHARS: usize = 3800;
const NORMAL_HISTORY_CHAR_BUDGET: usize = 14_000;
const AGGRESSIVE_HISTORY_CHAR_BUDGET: usize = 7_500;

fn default_true() -> bool {
    true
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionStepRecord {
    pub step_index: usize,
    pub tool_name: String,
    pub summary: String,
    pub provider: ProviderKind,
    pub model: String,
    pub latency_ms: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_data_url: Option<String>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunOptions {
    #[serde(default)]
    pub custom_system_instructions: String,
    #[serde(default = "default_true")]
    pub require_high_stakes_confirmation: bool,
    #[serde(default = "default_true")]
    pub double_esc_kill_switch: bool,
    #[serde(default = "default_true")]
    pub pause_on_user_input: bool,
}

impl Default for AgentRunOptions {
    fn default() -> Self {
        Self {
            custom_system_instructions: String::new(),
            require_high_stakes_confirmation: true,
            double_esc_kill_switch: true,
            pause_on_user_input: true,
        }
    }
}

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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<ProviderKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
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
    Paused {
        reason: PauseReason,
        message: String,
    },
    Resumed,
    ProviderFailover {
        from_provider: ProviderKind,
        to_provider: ProviderKind,
        model_used: String,
        reason: String,
        #[serde(default)]
        latency_ms: u64,
    },
    StepCompleted {
        step: ActionStepRecord,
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
        self.run_prompt_with_options(
            prompt,
            mode,
            mouse_speed,
            AgentRunOptions::default(),
            emit_event,
            emit_overlay,
        )
        .await;
    }

    pub async fn run_prompt_with_options<FE, FO>(
        &self,
        prompt: String,
        mode: AgentMode,
        mouse_speed: MouseSpeed,
        options: AgentRunOptions,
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

        self.killswitch
            .set_double_esc_enabled(options.double_esc_kill_switch);
        self.killswitch
            .set_pause_on_user_input(options.pause_on_user_input);
        self.actuator.set_speed(mouse_speed);
        self.killswitch.reset();
        self.killswitch.set_agent_running(true);

        let result = self
            .run_loop(
                prompt,
                mode,
                mouse_speed,
                options,
                emit_event.clone(),
                emit_overlay.clone(),
            )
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

    fn initial_active_provider(&self) -> (Option<ProviderKind>, Option<String>) {
        let Ok(snap) = self.providers.snapshot() else {
            return (None, None);
        };
        if let Some(primary) = snap
            .providers
            .into_iter()
            .find(|p| p.enabled && p.connected)
        {
            return (Some(primary.id), Some(primary.selected_model));
        }
        (None, None)
    }

    async fn wait_while_paused<FE>(
        &self,
        active_provider: Option<ProviderKind>,
        active_model: &Option<String>,
        emit_event: &FE,
    ) -> bool
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
    {
        if !self.killswitch.is_paused() {
            return !self.killswitch.is_aborted();
        }
        let reason = self
            .killswitch
            .pause_reason()
            .unwrap_or(PauseReason::ManualPause);
        let msg = reason.description().to_string();
        emit_event(AgentEvent::Paused {
            reason,
            message: msg.clone(),
        });
        emit_event(AgentEvent::Status {
            stage: "paused".to_string(),
            message: msg,
            provider: active_provider,
            model: active_model.clone(),
        });

        loop {
            if self.killswitch.is_aborted() {
                return false;
            }
            if !self.killswitch.is_paused() {
                emit_event(AgentEvent::Resumed);
                return true;
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn sleep_with_pause_and_abort<FE>(
        &self,
        duration: Duration,
        active_provider: Option<ProviderKind>,
        active_model: &Option<String>,
        emit_event: &FE,
    ) -> bool
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
    {
        let mut remaining = duration;
        while !remaining.is_zero() {
            if self.killswitch.is_aborted() {
                return false;
            }
            if !self
                .wait_while_paused(active_provider, active_model, emit_event)
                .await
            {
                return false;
            }
            let slice = remaining.min(Duration::from_millis(30));
            sleep(slice).await;
            remaining = remaining.saturating_sub(slice);
        }
        !self.killswitch.is_aborted()
    }

    async fn run_loop<FE, FO>(
        &self,
        prompt: String,
        mode: AgentMode,
        mouse_speed: MouseSpeed,
        options: AgentRunOptions,
        emit_event: FE,
        emit_overlay: FO,
    ) -> Result<(), String>
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        FO: Fn(OverlayEvent) + Send + Sync + Clone + 'static,
    {
        let (mut active_provider, mut active_model) = self.initial_active_provider();

        emit_event(AgentEvent::Status {
            stage: "perceiving".to_string(),
            message: "Reading active window context...".to_string(),
            provider: active_provider,
            model: active_model.clone(),
        });

        let initial_capture = tokio::task::spawn_blocking(|| {
            let capturer = ScreenCapturer::default();
            match capturer.capture_primary() {
                Ok(cap) => {
                    let downscaled_ok =
                        encode_thumbnail_jpeg(&cap.jpeg_bytes, DEFAULT_THUMBNAIL_MAX_DIM).is_ok();
                    let thumb_url = if downscaled_ok {
                        encode_thumbnail_data_url(&cap.jpeg_bytes, DEFAULT_THUMBNAIL_MAX_DIM).ok()
                    } else {
                        None
                    };
                    (
                        cap.geometry,
                        Some((cap.scaled_width, cap.scaled_height)),
                        thumb_url,
                    )
                }
                Err(_) => (capturer.primary_geometry().unwrap_or_default(), None, None),
            }
        })
        .await
        .unwrap_or_else(|_| (MonitorGeometry::default(), None, None));

        let geom = initial_capture.0;
        let initial_screen_summary = initial_capture
            .1
            .map(|(w, h)| {
                format!(
                    "Initial screen capture (t=0): {w}x{h} downscaled JPEG (monitor {}x{} at ({}, {}))",
                    geom.width, geom.height, geom.origin_x, geom.origin_y
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "Primary monitor geometry: {}x{} at ({}, {})",
                    geom.width, geom.height, geom.origin_x, geom.origin_y
                )
            });
        let initial_thumb_url = initial_capture.2;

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

        if self.browser.is_cdp_live() {
            if let Ok(tabs_list) = self.browser.tabs("list", None, &self.killswitch).await {
                browser_context.push_str(&format!(
                    "\nOpen browser tabs (CDP t=0):\n{}",
                    truncate_chars(&tabs_list, 2000)
                ));
            }
            if wants_browser {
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
                    browser_context.push_str(&format!(
                        "\nActive browser snapshot (agent-browser refs):\n{}",
                        truncate_chars(&snap, 5000)
                    ));
                }
            }
        }

        if !tracker.used_browser {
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

        let system_prompt =
            build_system_prompt_with_instructions(mode, &options.custom_system_instructions);
        let tools = tool_definitions(mode == AgentMode::Act);

        let mut messages: Vec<Value> = vec![
            json!({ "role": "system", "content": system_prompt }),
            json!({
                "role": "user",
                "content": format!(
                    "User goal: {prompt}\n\n{initial_screen_summary}\n{ui_summary}{browser_context}\n\n{open_windows_context}"
                )
            }),
        ];

        let mut step_counter = 0usize;

        for step in 1..=MAX_AGENT_STEPS {
            if self.killswitch.is_aborted() {
                return Ok(());
            }
            if !self
                .wait_while_paused(active_provider, &active_model, &emit_event)
                .await
            {
                return Ok(());
            }

            emit_event(AgentEvent::Status {
                stage: "thinking".to_string(),
                message: format!("Planning step {step}..."),
                provider: active_provider,
                model: active_model.clone(),
            });

            let compacted = compact_messages_for_budget(&messages, NORMAL_HISTORY_CHAR_BUDGET, 2);
            let response = match self
                .providers
                .chat(ChatRequest {
                    messages: compacted,
                    tools: tools.clone(),
                    temperature: 0.1,
                    is_vision: false,
                    prefer_precision_model: false,
                })
                .await
            {
                Ok(resp) => resp,
                Err(first_err) if is_context_length_error(&first_err) => {
                    let aggressive =
                        compact_messages_for_budget(&messages, AGGRESSIVE_HISTORY_CHAR_BUDGET, 1);
                    let resp = self
                        .providers
                        .chat(ChatRequest {
                            messages: aggressive.clone(),
                            tools: tools.clone(),
                            temperature: 0.1,
                            is_vision: false,
                            prefer_precision_model: false,
                        })
                        .await?;
                    messages = aggressive;
                    resp
                }
                Err(err) => return Err(err),
            };

            if self.killswitch.is_aborted() {
                return Ok(());
            }
            if !self
                .wait_while_paused(active_provider, &active_model, &emit_event)
                .await
            {
                return Ok(());
            }

            let prev_provider = active_provider;
            if let Some(failover_evt) = build_failover_event(&response, prev_provider) {
                emit_event(failover_evt);
            }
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
            active_provider = Some(response.provider_used);
            active_model = Some(response.model_used.clone());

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
                if !self
                    .wait_while_paused(active_provider, &active_model, &emit_event)
                    .await
                {
                    return Ok(());
                }

                let tool_started = Instant::now();
                let parsed_action = parse_tool_call(&tc.function.name, &tc.function.arguments);
                let tool_summary = parsed_action
                    .as_ref()
                    .map(summarize_tool_action)
                    .unwrap_or_else(|_| tc.function.name.clone());

                emit_event(AgentEvent::Status {
                    stage: "acting".to_string(),
                    message: tool_summary.clone(),
                    provider: active_provider,
                    model: active_model.clone(),
                });

                let tool_output = match parsed_action {
                    Ok(action) => {
                        self.execute_tool(
                            action,
                            mode,
                            geom,
                            options.require_high_stakes_confirmation,
                            active_provider,
                            &active_model,
                            &mut latest_ui,
                            &mut tracker,
                            &emit_event,
                            &emit_overlay,
                        )
                        .await
                    }
                    Err(parse_err) => json!({ "ok": false, "error": parse_err }),
                };

                if self.killswitch.is_aborted() {
                    return Ok(());
                }

                let ok = tool_output.get("ok").and_then(Value::as_bool) == Some(true);
                if !ok {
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

                step_counter += 1;
                let step_thumb = if step_counter == 1 {
                    initial_thumb_url.clone()
                } else {
                    capture_step_thumbnail().await
                };

                emit_event(AgentEvent::StepCompleted {
                    step: ActionStepRecord {
                        step_index: step_counter,
                        tool_name: tc.function.name.clone(),
                        summary: tool_summary,
                        provider: active_provider.unwrap_or(ProviderKind::OllamaLocal),
                        model: active_model
                            .clone()
                            .unwrap_or_else(|| "unknown".to_string()),
                        latency_ms: tool_started.elapsed().as_millis() as u64,
                        ok,
                        thumbnail_data_url: step_thumb,
                        timestamp_ms: now_epoch_ms(),
                    },
                });

                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tc.id,
                    "content": truncate_chars(&tool_output.to_string(), MAX_TOOL_RESULT_CHARS)
                }));

                if !self
                    .sleep_with_pause_and_abort(
                        mouse_speed.inter_action_delay(),
                        active_provider,
                        &active_model,
                        &emit_event,
                    )
                    .await
                {
                    return Ok(());
                }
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
        require_high_stakes_confirmation: bool,
        active_provider: Option<ProviderKind>,
        active_model: &Option<String>,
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

        match evaluate_action_with_options(
            &action,
            mode == AgentMode::Act,
            self.browser.allowed_domains(),
            active_title,
            target_coords,
            require_high_stakes_confirmation,
        ) {
            SafeguardDecision::Allow => {}
            SafeguardDecision::Block(reason) => {
                return json!({ "ok": false, "blocked": true, "error": reason });
            }
            SafeguardDecision::RequireApproval(req) => {
                let decision = self
                    .request_user_approval(
                        req,
                        active_provider,
                        active_model,
                        emit_event,
                        emit_overlay,
                    )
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
                    provider: active_provider,
                    model: active_model.clone(),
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
                    provider: active_provider,
                    model: active_model.clone(),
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
                    provider: active_provider,
                    model: active_model.clone(),
                });
                let started = Instant::now();
                let capture =
                    tokio::task::spawn_blocking(|| ScreenCapturer::default().capture_primary())
                        .await;

                let screen = match capture {
                    Ok(Ok(cap)) => cap,
                    Ok(Err(e)) => {
                        emit_event(AgentEvent::Status {
                            stage: "thinking".to_string(),
                            message: "Vision scan ended; continuing...".to_string(),
                            provider: active_provider,
                            model: active_model.clone(),
                        });
                        return json!({ "ok": false, "error": e });
                    }
                    Err(e) => {
                        emit_event(AgentEvent::Status {
                            stage: "thinking".to_string(),
                            message: "Vision scan ended; continuing...".to_string(),
                            provider: active_provider,
                            model: active_model.clone(),
                        });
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
                    Err(e) => {
                        emit_event(AgentEvent::Status {
                            stage: "thinking".to_string(),
                            message: "Vision scan ended; continuing...".to_string(),
                            provider: active_provider,
                            model: active_model.clone(),
                        });
                        json!({ "ok": false, "error": e })
                    }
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
                    .run_actuator_with_pause(
                        geom,
                        active_provider,
                        active_model,
                        emit_event,
                        move |act, emit, g| {
                            act.click(sx, sy, enigo::Button::Left, |x, y| {
                                let (nx, ny) = screen_to_norm(x, y, g);
                                emit(AgentEvent::GhostCursor {
                                    x,
                                    y,
                                    norm_x: Some(nx),
                                    norm_y: Some(ny),
                                });
                            })
                        },
                    )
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
                    .run_actuator_with_pause(
                        geom,
                        active_provider,
                        active_model,
                        emit_event,
                        move |act, emit, g| {
                            act.double_click(sx, sy, |x, y| {
                                let (nx, ny) = screen_to_norm(x, y, g);
                                emit(AgentEvent::GhostCursor {
                                    x,
                                    y,
                                    norm_x: Some(nx),
                                    norm_y: Some(ny),
                                });
                            })
                        },
                    )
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
                    .run_actuator_with_pause(
                        geom,
                        active_provider,
                        active_model,
                        emit_event,
                        move |act, emit, g| {
                            act.click(sx, sy, enigo::Button::Right, |x, y| {
                                let (nx, ny) = screen_to_norm(x, y, g);
                                emit(AgentEvent::GhostCursor {
                                    x,
                                    y,
                                    norm_x: Some(nx),
                                    norm_y: Some(ny),
                                });
                            })
                        },
                    )
                    .await;
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::TypeText { text } => {
                let res = self
                    .run_actuator_with_pause(
                        geom,
                        active_provider,
                        active_model,
                        emit_event,
                        move |act, _, _| act.type_text(&text),
                    )
                    .await;
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::PressHotkey { keys } => {
                let res = self
                    .run_actuator_with_pause(
                        geom,
                        active_provider,
                        active_model,
                        emit_event,
                        move |act, _, _| act.press_hotkey(&keys),
                    )
                    .await;
                self.attach_native_observation(res, geom, latest_ui).await
            }
            ToolAction::Scroll { clicks } => {
                self.run_actuator_with_pause(
                    geom,
                    active_provider,
                    active_model,
                    emit_event,
                    move |act, _, _| act.scroll(clicks),
                )
                .await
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
                    provider: active_provider,
                    model: active_model.clone(),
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
                            active_provider,
                            active_model,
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
                            active_provider,
                            active_model,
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
                            active_provider,
                            active_model,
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
                        active_provider,
                        active_model,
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

    #[allow(clippy::too_many_arguments)]
    async fn finish_browser_action<FE, FO>(
        &self,
        raw_result: String,
        coords: Option<(f32, f32)>,
        route_mode: PerceptionMode,
        active_provider: Option<ProviderKind>,
        active_model: &Option<String>,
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
                .request_user_approval(req, active_provider, active_model, emit_event, emit_overlay)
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
        active_provider: Option<ProviderKind>,
        active_model: &Option<String>,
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
            provider: active_provider,
            model: active_model.clone(),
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

    async fn run_actuator_with_pause<FE, F>(
        &self,
        geom: MonitorGeometry,
        active_provider: Option<ProviderKind>,
        active_model: &Option<String>,
        emit_event: &FE,
        work: F,
    ) -> Value
    where
        FE: Fn(AgentEvent) + Send + Sync + Clone + 'static,
        F: FnOnce(&Actuator, &FE, MonitorGeometry) -> Result<(), ActuatorError> + Send + 'static,
    {
        let act = Arc::clone(&self.actuator);
        let emit = emit_event.clone();
        match tokio::task::spawn_blocking(move || work(&act, &emit, geom)).await {
            Ok(Ok(())) => json!({ "ok": true }),
            Ok(Err(ActuatorError::Paused(_))) => {
                if self
                    .wait_while_paused(active_provider, active_model, emit_event)
                    .await
                {
                    json!({
                        "ok": true,
                        "resumed_after_pause": true,
                        "note": "Action paused on user input and resumed cleanly; verify current state."
                    })
                } else {
                    json!({ "ok": false, "aborted": true })
                }
            }
            Ok(Err(ActuatorError::Aborted(e))) => {
                json!({ "ok": false, "aborted": true, "error": e })
            }
            Ok(Err(ActuatorError::Failed(e))) => json!({ "ok": false, "error": e }),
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

fn build_failover_event(
    response: &ChatResponse,
    prev_provider: Option<ProviderKind>,
) -> Option<AgentEvent> {
    if let Some(notice) = &response.failover_notice {
        let latency_ms = if notice.latency_ms > 0 {
            notice.latency_ms
        } else {
            response.latency_ms
        };
        return Some(AgentEvent::ProviderFailover {
            from_provider: notice.from_provider,
            to_provider: notice.to_provider,
            model_used: notice.model_used.clone(),
            reason: notice.reason.clone(),
            latency_ms,
        });
    }
    if let Some(reason) = &response.fallback_notice {
        if let Some(prev) = prev_provider.filter(|&p| p != response.provider_used) {
            return Some(AgentEvent::ProviderFailover {
                from_provider: prev,
                to_provider: response.provider_used,
                model_used: response.model_used.clone(),
                reason: reason.clone(),
                latency_ms: response.latency_ms,
            });
        }
    }
    None
}

async fn capture_step_thumbnail() -> Option<String> {
    tokio::task::spawn_blocking(|| {
        let cap = ScreenCapturer::default().capture_primary().ok()?;
        encode_thumbnail_data_url(&cap.jpeg_bytes, DEFAULT_THUMBNAIL_MAX_DIM).ok()
    })
    .await
    .ok()
    .flatten()
}

fn summarize_tool_action(action: &ToolAction) -> String {
    match action {
        ToolAction::InspectUiTree => "Inspect active window UI tree".to_string(),
        ToolAction::ListOpenWindows => "List open desktop windows".to_string(),
        ToolAction::FocusWindow { query, .. } => format!("Focus window '{query}'"),
        ToolAction::LaunchApp { app_name } => format!("Launch app '{app_name}'"),
        ToolAction::LocateOnScreen { query, .. } => format!("Locate '{query}' on screen"),
        ToolAction::Click {
            label,
            norm_x,
            norm_y,
        } => {
            if label.is_empty() {
                format!("Click ({norm_x:.0}, {norm_y:.0})")
            } else {
                format!("Click '{label}'")
            }
        }
        ToolAction::DoubleClick {
            label,
            norm_x,
            norm_y,
        } => {
            if label.is_empty() {
                format!("Double-click ({norm_x:.0}, {norm_y:.0})")
            } else {
                format!("Double-click '{label}'")
            }
        }
        ToolAction::RightClick {
            label,
            norm_x,
            norm_y,
        } => {
            if label.is_empty() {
                format!("Right-click ({norm_x:.0}, {norm_y:.0})")
            } else {
                format!("Right-click '{label}'")
            }
        }
        ToolAction::TypeText { text } => format!("Type '{}'", truncate_chars(text, 32)),
        ToolAction::PressHotkey { keys } => format!("Press {}", keys.join("+")),
        ToolAction::Scroll { clicks } => format!("Scroll ({clicks})"),
        ToolAction::ClickUiElement { label, runtime_id } => {
            if label.is_empty() {
                format!("Invoke UI element {runtime_id}")
            } else {
                format!("Invoke '{label}'")
            }
        }
        ToolAction::SetUiText {
            label, runtime_id, ..
        } => {
            if label.is_empty() {
                format!("Set text on {runtime_id}")
            } else {
                format!("Set text in '{label}'")
            }
        }
        ToolAction::ShowArrowNote { text, .. } => format!("Arrow note: {text}"),
        ToolAction::ShowCircleHighlight { label, .. } => {
            format!("Highlight '{}'", label.as_deref().unwrap_or("target"))
        }
        ToolAction::ShowToast { text, .. } => format!("Toast: {text}"),
        ToolAction::ClearOverlays => "Clear overlays".to_string(),
        ToolAction::BrowserOpen { url } => format!("Open {url}"),
        ToolAction::BrowserSnapshot { .. } => "Read browser snapshot".to_string(),
        ToolAction::BrowserClick { ref_id, label } => {
            if label.is_empty() {
                format!("Browser click @{ref_id}")
            } else {
                format!("Browser click '{label}'")
            }
        }
        ToolAction::BrowserFill { ref_id, label, .. } => {
            if label.is_empty() {
                format!("Browser fill @{ref_id}")
            } else {
                format!("Browser fill '{label}'")
            }
        }
        ToolAction::BrowserPress { key } => format!("Browser press {key}"),
        ToolAction::BrowserScroll { direction, .. } => format!("Browser scroll {direction}"),
        ToolAction::BrowserTabs { action, target } => match target {
            Some(t) => format!("Browser tabs {action} ({t})"),
            None => format!("Browser tabs {action}"),
        },
        ToolAction::BrowserBack => "Browser back".to_string(),
        ToolAction::BrowserWait { ms } => format!("Wait {ms}ms"),
    }
}

fn build_system_prompt_with_instructions(
    mode: AgentMode,
    custom_system_instructions: &str,
) -> String {
    let base = build_system_prompt(mode);
    let trimmed = custom_system_instructions.trim();
    if trimmed.is_empty() {
        base
    } else {
        format!("{base}\n\nUSER CUSTOM INSTRUCTIONS:\n{trimmed}")
    }
}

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

fn is_context_length_error(err: &str) -> bool {
    let lower = err.to_lowercase();
    [
        "longer than",
        "context length",
        "context_length",
        "too many tokens",
        "maximum context",
        "prompt is too long",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn compact_tool_content(raw: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
        let ok = parsed.get("ok").and_then(Value::as_bool);
        let err_opt = parsed
            .get("error")
            .or_else(|| parsed.get("message"))
            .and_then(Value::as_str);
        if ok == Some(false) || err_opt.is_some() {
            let err_summary = err_opt.unwrap_or("tool returned ok=false");
            return json!({
                "ok": false,
                "pruned": true,
                "error": truncate_chars(err_summary, 180)
            })
            .to_string();
        }
    }
    json!({
        "ok": true,
        "pruned": true,
        "note": "older observation omitted to fit context window"
    })
    .to_string()
}

fn trim_initial_user_context(content: &str, max_chars: usize) -> String {
    if content.chars().count() <= max_chars {
        return content.to_string();
    }
    let suffix = "\n[initial screen snapshot pruned; rely on latest tool observations]";
    let first_line_end = content.find('\n').unwrap_or(content.len());
    let first_line = &content[..first_line_end];
    let first_len = first_line.chars().count();
    let suffix_len = suffix.chars().count();

    if first_len + suffix_len >= max_chars {
        let mut trimmed: String = content
            .chars()
            .take(max_chars.saturating_sub(suffix_len))
            .collect();
        trimmed.push_str(suffix);
        return trimmed;
    }

    let remaining = max_chars - suffix_len;
    let mut trimmed: String = content.chars().take(remaining).collect();
    trimmed.push_str(suffix);
    trimmed
}

fn estimate_messages_chars(messages: &[Value]) -> usize {
    messages
        .iter()
        .map(|m| {
            let content_len = m
                .get("content")
                .and_then(Value::as_str)
                .map(|s| s.chars().count())
                .unwrap_or(0);
            let tool_calls_len = m
                .get("tool_calls")
                .filter(|v| !v.is_null())
                .map(|v| v.to_string().chars().count())
                .unwrap_or(0);
            content_len + tool_calls_len
        })
        .sum()
}

fn compact_messages_for_budget(
    messages: &[Value],
    max_total_chars: usize,
    keep_full_tool_results: usize,
) -> Vec<Value> {
    let mut out = messages.to_vec();

    // 1. Prune older tool observations while preserving the latest `keep_full_tool_results`.
    let tool_indices: Vec<usize> = out
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (m.get("role").and_then(Value::as_str) == Some("tool")).then_some(i))
        .collect();

    if tool_indices.len() > keep_full_tool_results {
        let cutoff = tool_indices.len() - keep_full_tool_results;
        for &idx in &tool_indices[..cutoff] {
            let compacted = out[idx]
                .get("content")
                .and_then(Value::as_str)
                .map(compact_tool_content)
                .unwrap_or_else(|| compact_tool_content(""));
            if let Some(obj) = out[idx].as_object_mut() {
                obj.insert("content".to_string(), Value::String(compacted));
            }
        }
    }

    // 2. Trim verbose initial screen/UIA context on the first user message if still over budget.
    if estimate_messages_chars(&out) > max_total_chars && out.len() > 2 {
        let initial_cap = if max_total_chars <= AGGRESSIVE_HISTORY_CHAR_BUDGET {
            500
        } else {
            1200
        };
        if let Some(content) = out[1].get("content").and_then(Value::as_str) {
            let trimmed = trim_initial_user_context(content, initial_cap);
            if let Some(obj) = out[1].as_object_mut() {
                obj.insert("content".to_string(), Value::String(trimmed));
            }
        }
    }

    // 3. Drop the oldest turn groups (assistant + its following tool messages) starting at index 2.
    while estimate_messages_chars(&out) > max_total_chars && out.len() > 4 {
        let mut group_end = 3; // Remove out[2] at minimum.
        while group_end < out.len()
            && out[group_end].get("role").and_then(Value::as_str) == Some("tool")
        {
            group_end += 1;
        }
        // Always keep system prompt, user goal, and at least the latest turn.
        if out.len().saturating_sub(group_end - 2) <= 2 {
            break;
        }
        out.drain(2..group_end);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{
        build_failover_event, build_system_prompt, build_system_prompt_with_instructions,
        compact_messages_for_budget, estimate_messages_chars, format_open_windows,
        is_context_length_error, looks_like_false_success_claim, ActionStepRecord, AgentEngine,
        AgentEvent, AgentMode, AgentRunOptions, AGGRESSIVE_HISTORY_CHAR_BUDGET,
        NORMAL_HISTORY_CHAR_BUDGET,
    };
    use crate::browser_mcp::BrowserMcpClient;
    use crate::safeguards::ApprovalBroker;
    use llm_providers::{
        ChatMessage, ChatResponse, FailoverNotice, ProviderKind, ProviderRegistry,
    };
    use os_engine::{Actuator, KillSwitch, MonitorGeometry, PauseReason};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use vision_router::VisionRouter;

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

        let custom = build_system_prompt_with_instructions(
            AgentMode::Act,
            "Always prefer dark mode settings.",
        );
        assert!(custom.contains("USER CUSTOM INSTRUCTIONS:\nAlways prefer dark mode settings."));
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

    #[test]
    fn serializes_new_agent_events_and_mouse_speed_aliases() {
        assert_eq!(
            serde_json::from_str::<os_engine::MouseSpeed>("\"slow\"").unwrap(),
            os_engine::MouseSpeed::Deliberate
        );
        assert_eq!(
            serde_json::from_str::<os_engine::MouseSpeed>("\"normal\"").unwrap(),
            os_engine::MouseSpeed::Default
        );
        assert_eq!(
            serde_json::from_str::<os_engine::MouseSpeed>("\"deliberate\"").unwrap(),
            os_engine::MouseSpeed::Deliberate
        );
        assert_eq!(
            serde_json::from_str::<os_engine::MouseSpeed>("\"default\"").unwrap(),
            os_engine::MouseSpeed::Default
        );
        assert_eq!(
            serde_json::from_str::<os_engine::MouseSpeed>("\"fast\"").unwrap(),
            os_engine::MouseSpeed::Fast
        );

        let step = ActionStepRecord {
            step_index: 1,
            tool_name: "browser_open".to_string(),
            summary: "Open https://example.com".to_string(),
            provider: ProviderKind::OllamaLocal,
            model: "qwen3.5:4b".to_string(),
            latency_ms: 42,
            ok: true,
            thumbnail_data_url: None,
            timestamp_ms: 1_700_000_000_000,
        };
        let evt = AgentEvent::StepCompleted { step };
        let val = serde_json::to_value(&evt).unwrap();
        assert_eq!(val["type"], "step_completed");
        assert_eq!(val["step"]["provider"], "ollama_local");
        assert_eq!(val["step"]["latency_ms"], 42);

        let paused = AgentEvent::Paused {
            reason: PauseReason::UserKeyboardOverride,
            message: "Paused because you pressed a key".to_string(),
        };
        let paused_val = serde_json::to_value(&paused).unwrap();
        assert_eq!(paused_val["type"], "paused");
        assert_eq!(paused_val["reason"], "user_keyboard_override");
    }

    #[tokio::test]
    async fn pause_mid_action_waits_cleanly_and_resumes_without_tool_failure() {
        let providers = Arc::new(ProviderRegistry::from_env().unwrap());
        let vision = Arc::new(VisionRouter::new(Arc::clone(&providers)));
        let browser = Arc::new(BrowserMcpClient::from_env());
        let killswitch = Arc::new(KillSwitch::new());
        let actuator = Arc::new(Actuator::new(Arc::clone(&killswitch)));
        let approvals = Arc::new(ApprovalBroker::new());

        let engine = AgentEngine::new(
            providers,
            vision,
            browser,
            actuator,
            Arc::clone(&killswitch),
            approvals,
        );

        let events: Arc<Mutex<Vec<AgentEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);
        let emit = move |evt: AgentEvent| {
            events_cb.lock().unwrap().push(evt);
        };

        killswitch.set_agent_running(true);
        killswitch.pause(PauseReason::UserMouseOverride);

        let ks_for_resume = Arc::clone(&killswitch);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            ks_for_resume.resume();
        });

        let out = engine
            .run_actuator_with_pause(
                MonitorGeometry::default(),
                Some(ProviderKind::OllamaLocal),
                &Some("qwen3.5:4b".to_string()),
                &emit,
                |act, _, _| act.type_text("should pause before typing"),
            )
            .await;

        assert_eq!(out["ok"], true);
        assert_eq!(out["resumed_after_pause"], true);

        let recorded = events.lock().unwrap();
        assert!(recorded.iter().any(|e| matches!(
            e,
            AgentEvent::Paused {
                reason: PauseReason::UserMouseOverride,
                ..
            }
        )));
        assert!(recorded.iter().any(|e| matches!(e, AgentEvent::Resumed)));
    }

    #[test]
    fn agent_run_options_defaults_enable_all_safety_controls() {
        let opts = AgentRunOptions::default();
        assert!(opts.require_high_stakes_confirmation);
        assert!(opts.double_esc_kill_switch);
        assert!(opts.pause_on_user_input);
        assert!(opts.custom_system_instructions.is_empty());
    }

    #[test]
    fn failover_event_uses_failover_notice_even_when_prev_provider_matches_fallback() {
        let response = ChatResponse {
            message: ChatMessage {
                content: Some("ok".to_string()),
                tool_calls: Vec::new(),
            },
            provider_used: ProviderKind::Openrouter,
            model_used: "openrouter/free".to_string(),
            fallback_notice: Some(
                "Ollama (Local GPU) unavailable; routed via OpenRouter (openrouter/free)."
                    .to_string(),
            ),
            failover_notice: Some(FailoverNotice {
                from_provider: ProviderKind::OllamaLocal,
                to_provider: ProviderKind::Openrouter,
                model_used: "openrouter/free".to_string(),
                reason: "Ollama (Local GPU) (qwen3.5:4b): on cooldown".to_string(),
                latency_ms: 145,
            }),
            latency_ms: 145,
        };

        // Step 2: prev_provider is already OpenRouter because Step 1 failed over,
        // and Primary is in cooldown — must still report OllamaLocal -> Openrouter.
        let evt = build_failover_event(&response, Some(ProviderKind::Openrouter))
            .expect("expected failover event");
        match evt {
            AgentEvent::ProviderFailover {
                from_provider,
                to_provider,
                model_used,
                reason,
                latency_ms,
            } => {
                assert_eq!(from_provider, ProviderKind::OllamaLocal);
                assert_eq!(to_provider, ProviderKind::Openrouter);
                assert_ne!(from_provider, to_provider);
                assert_eq!(model_used, "openrouter/free");
                assert!(reason.contains("cooldown"));
                assert_eq!(latency_ms, 145);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Legacy fallback when failover_notice is None: only emit if prev != current.
        let legacy_same = ChatResponse {
            failover_notice: None,
            ..response.clone()
        };
        assert!(build_failover_event(&legacy_same, Some(ProviderKind::Openrouter)).is_none());

        let legacy_switched = build_failover_event(&legacy_same, Some(ProviderKind::OllamaLocal))
            .expect("expected fallback failover event when provider switched");
        match legacy_switched {
            AgentEvent::ProviderFailover {
                from_provider,
                to_provider,
                latency_ms,
                ..
            } => {
                assert_eq!(from_provider, ProviderKind::OllamaLocal);
                assert_eq!(to_provider, ProviderKind::Openrouter);
                assert_eq!(latency_ms, 145);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn compacts_stale_tool_snapshots_while_keeping_recent_observations() {
        let big_payload = json!({
            "ok": true,
            "snapshot": "button ".repeat(550)
        })
        .to_string();

        let mut msgs = vec![
            json!({ "role": "system", "content": "system prompt" }),
            json!({ "role": "user", "content": "User goal: open youtube and play lofi\n\ninitial ui" }),
        ];

        for i in 1..=6 {
            msgs.push(json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": format!("call_{i}"),
                    "type": "function",
                    "function": { "name": "browser_snapshot", "arguments": "{}" }
                }]
            }));
            msgs.push(json!({
                "role": "tool",
                "tool_call_id": format!("call_{i}"),
                "content": big_payload.clone()
            }));
        }

        let compacted = compact_messages_for_budget(&msgs, NORMAL_HISTORY_CHAR_BUDGET, 2);
        assert_eq!(compacted[0]["role"], "system");
        assert!(compacted[1]["content"]
            .as_str()
            .unwrap()
            .starts_with("User goal: open youtube and play lofi"));

        let tool_msgs: Vec<&Value> = compacted
            .iter()
            .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
            .collect();
        assert!(tool_msgs.len() >= 2);
        // Latest 2 tool results stay intact.
        for recent in tool_msgs.iter().rev().take(2) {
            let parsed: Value = serde_json::from_str(recent["content"].as_str().unwrap()).unwrap();
            assert!(parsed.get("snapshot").is_some());
            assert!(parsed.get("pruned").is_none());
        }
        // Older tool results are pruned.
        for older in tool_msgs.iter().take(tool_msgs.len() - 2) {
            let parsed: Value = serde_json::from_str(older["content"].as_str().unwrap()).unwrap();
            assert_eq!(parsed["pruned"], true);
        }
        assert!(estimate_messages_chars(&compacted) <= NORMAL_HISTORY_CHAR_BUDGET);
    }

    #[test]
    fn aggressive_compaction_drops_oldest_turns_without_orphaning_tool_messages() {
        let big_payload = json!({
            "ok": true,
            "snapshot": "node ".repeat(700)
        })
        .to_string();

        let mut msgs = vec![
            json!({ "role": "system", "content": "sys" }),
            json!({
                "role": "user",
                "content": format!("User goal: click play\n\n{}", "ui line\n".repeat(400))
            }),
        ];

        for i in 1..=8 {
            msgs.push(json!({
                "role": "assistant",
                "content": format!("step {i} reasoning {}", "x".repeat(400)),
                "tool_calls": [{
                    "id": format!("call_{i}a"),
                    "type": "function",
                    "function": { "name": "browser_click", "arguments": "{}" }
                }, {
                    "id": format!("call_{i}b"),
                    "type": "function",
                    "function": { "name": "browser_snapshot", "arguments": "{}" }
                }]
            }));
            msgs.push(json!({
                "role": "tool",
                "tool_call_id": format!("call_{i}a"),
                "content": big_payload.clone()
            }));
            msgs.push(json!({
                "role": "tool",
                "tool_call_id": format!("call_{i}b"),
                "content": big_payload.clone()
            }));
        }

        let compacted = compact_messages_for_budget(&msgs, AGGRESSIVE_HISTORY_CHAR_BUDGET, 1);
        assert!(compacted.len() >= 3);
        assert_eq!(compacted[0]["role"], "system");
        assert_eq!(compacted[1]["role"], "user");

        // Ensure no orphaned tool message exists after dropping oldest turn groups.
        for idx in 1..compacted.len() {
            if compacted[idx].get("role").and_then(Value::as_str) == Some("tool") {
                let prev_role = compacted[idx - 1].get("role").and_then(Value::as_str);
                assert!(
                    matches!(prev_role, Some("assistant") | Some("tool")),
                    "orphaned tool message at index {idx} preceded by {prev_role:?}"
                );
            }
        }
        assert!(estimate_messages_chars(&compacted) <= AGGRESSIVE_HISTORY_CHAR_BUDGET);
    }

    #[test]
    fn detects_ollama_context_length_errors() {
        assert!(is_context_length_error(
            "Ollama HTTP 400 Bad Request: {\"error\":\"the prompt is longer than the context length\"}"
        ));
        assert!(is_context_length_error(
            "HTTP 400: maximum context length exceeded"
        ));
        assert!(!is_context_length_error(
            "Ollama local server unreachable: connection refused"
        ));
    }
}
