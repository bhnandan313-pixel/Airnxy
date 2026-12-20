use os_engine::ClickButton;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    /// Draws arrows, circles, and notes on the overlay; OS actions are blocked.
    #[default]
    Guide,
    /// Full autonomous mouse & keyboard control (gated by 2-Tier Safeguards).
    Act,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "tool", content = "args", rename_all = "snake_case")]
pub enum AgentToolCall {
    // --- Perception (Path B) ---
    LocateOnScreen {
        query: String,
        #[serde(default)]
        zoom_precision: bool,
    },

    // --- Overlay / Teach Tools ---
    DrawArrowNote {
        x: f32,
        y: f32,
        text: String,
        #[serde(default = "default_accent_color")]
        color: String,
        #[serde(default = "default_bg_color")]
        bg_color: String,
        #[serde(default = "default_duration_sec")]
        duration_sec: u32,
    },
    DrawCircle {
        x: f32,
        y: f32,
        #[serde(default = "default_circle_radius")]
        radius: f32,
        #[serde(default)]
        label: Option<String>,
        #[serde(default = "default_accent_color")]
        color: String,
    },
    ShowToastText {
        text: String,
        #[serde(default = "default_text_color")]
        color: String,
        #[serde(default = "default_bg_color")]
        bg_color: String,
    },
    ClearOverlay,

    // --- Desktop Action Tools (Act Mode + 2-Tier Safeguards) ---
    Click {
        x: f32,
        y: f32,
        #[serde(default = "default_click_button")]
        button: ClickButton,
        #[serde(default)]
        double_click: bool,
        /// Optional description of the UI target to aid Tier-1 safeguard checks.
        #[serde(default)]
        target_label: Option<String>,
    },
    TypeText {
        text: String,
        #[serde(default)]
        press_enter: bool,
    },
    ReadUiTree {
        #[serde(default)]
        window_title: Option<String>,
    },
    BrowserSnapshot {
        #[serde(default)]
        delta: bool,
    },
    BrowserOpen {
        url: String,
    },
    BrowserClick {
        element_ref: String,
        #[serde(default)]
        target_label: Option<String>,
    },
    BrowserFill {
        element_ref: String,
        value: String,
        #[serde(default)]
        target_label: Option<String>,
    },
    BrowserAuthLogin {
        #[serde(alias = "profile_name")]
        profile: String,
    },
    BrowserClickRef {
        selector: String,
        target_label: String,
    },
    BrowserFillRef {
        selector: String,
        value: String,
        target_label: String,
    },
    ClickUiElement {
        element_id: usize,
        #[serde(default)]
        double_click: bool,
        #[serde(default = "default_true")]
        prefer_semantic: bool,
    },
    SetUiText {
        element_id: usize,
        text: String,
        #[serde(default)]
        press_enter: bool,
    },
    PressHotkey {
        keys: Vec<String>,
    },
    Scroll {
        x: f32,
        y: f32,
        delta_y: i32,
    },
    Wait {
        ms: u64,
    },
}

fn default_accent_color() -> String {
    "#38BDF8".to_string()
}
fn default_text_color() -> String {
    "#F8FAFC".to_string()
}
fn default_bg_color() -> String {
    "#0F172A".to_string()
}
fn default_duration_sec() -> u32 {
    8
}
fn default_circle_radius() -> f32 {
    28.0
}
fn default_click_button() -> ClickButton {
    ClickButton::Left
}
fn default_true() -> bool {
    true
}

/// Overlay drawing directives pushed to Window 2 (`overlay`).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OverlayCommand {
    ArrowNote {
        id: String,
        norm_x: f32,
        norm_y: f32,
        text: String,
        color: String,
        bg_color: String,
        duration_sec: u32,
    },
    Circle {
        id: String,
        norm_x: f32,
        norm_y: f32,
        radius: f32,
        label: Option<String>,
        color: String,
    },
    RefBadge {
        id: String,
        norm_x: f32,
        norm_y: f32,
        ref_id: String,
        label: String,
        color: String,
    },
    Toast {
        id: String,
        text: String,
        color: String,
        bg_color: String,
    },
    Clear,
}

/// Tier-2 Human-in-the-Loop approval prompt sent to Window 1 (`hud`).
#[derive(Debug, Clone, Serialize)]
pub struct ApprovalRequest {
    pub request_id: String,
    pub action_summary: String,
    pub reason: String,
    pub risk_level: String,
    pub norm_x: Option<f32>,
    pub norm_y: Option<f32>,
}

/// Real-time events emitted by the agent loop to Tauri / React.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Status {
        stage: String,
        message: String,
    },
    Overlay(OverlayCommand),
    GhostCursor {
        x: i32,
        y: i32,
    },
    ApprovalRequired(ApprovalRequest),
    AssistantMessage {
        text: String,
    },
    RouteChanged {
        mode: String, // "browser" | "copilot" | "hybrid" | "vision_fallback"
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

impl AgentToolCall {
    pub fn parse(name: &str, raw_args: &str) -> Result<Self, String> {
        let args_val: Value = if raw_args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(raw_args)
                .map_err(|e| format!("Invalid JSON arguments for tool '{name}': {e}"))?
        };

        let tagged = match name {
            "clear_overlay" => json!({ "tool": "clear_overlay" }),
            other => json!({ "tool": other, "args": args_val }),
        };

        serde_json::from_value(tagged)
            .map_err(|e| format!("Failed to deserialize tool '{name}': {e}"))
    }

    pub fn is_desktop_action(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::TypeText { .. }
                | Self::ClickUiElement { .. }
                | Self::SetUiText { .. }
                | Self::PressHotkey { .. }
                | Self::Scroll { .. }
                | Self::BrowserOpen { .. }
                | Self::BrowserClick { .. }
                | Self::BrowserFill { .. }
                | Self::BrowserAuthLogin { .. }
                | Self::BrowserClickRef { .. }
                | Self::BrowserFillRef { .. }
        )
    }
}

/// OpenAI / OpenRouter tool definitions sent to the brain model.
/// In `Guide` mode, desktop control tools are withheld from the schema entirely.
pub fn tool_definitions(mode: AgentMode) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "type": "function",
            "function": {
                "name": "locate_on_screen",
                "description": "Uses live-screen vision to find exact normalized [0..1000] coordinates for visual targets not exposed by read_ui_tree, such as icons, canvas controls, or game UI.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Specific visual description of the target UI element (e.g. 'Settings gear icon at bottom-left of VS Code')." },
                        "zoom_precision": { "type": "boolean", "description": "Set true for tiny icons or dense toolbars (Excel, VS Code, Photoshop) to trigger a 2x zoom refinement." }
                    },
                    "required": ["query"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "draw_arrow_note",
                "description": "Draws an animated arrow pointing to normalized screen coordinates (x, y) in [0..1000] with a live typewriter note beside it.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "x": { "type": "number", "description": "Normalized X coordinate in 0..1000." },
                        "y": { "type": "number", "description": "Normalized Y coordinate in 0..1000." },
                        "text": { "type": "string", "description": "Short, clear instruction shown beside the arrow." },
                        "color": { "type": "string", "description": "Hex accent color for arrow and border (default #38BDF8)." },
                        "bg_color": { "type": "string", "description": "Hex background color for note pill (default #0F172A)." },
                        "duration_sec": { "type": "integer", "description": "Seconds to keep the callout visible (default 8)." }
                    },
                    "required": ["x", "y", "text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "draw_circle",
                "description": "Draws a hand-drawn style animated highlight circle around a target at normalized (x, y) in [0..1000].",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "x": { "type": "number" },
                        "y": { "type": "number" },
                        "radius": { "type": "number", "description": "Circle radius in pixels (default 28)." },
                        "label": { "type": "string", "description": "Optional short tag near the circle." },
                        "color": { "type": "string", "description": "Hex stroke color (default #38BDF8)." }
                    },
                    "required": ["x", "y"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "show_toast_text",
                "description": "Shows a clean floating guidance message on the overlay without pointing to a specific button.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string" },
                        "color": { "type": "string" },
                        "bg_color": { "type": "string" }
                    },
                    "required": ["text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "clear_overlay",
                "description": "Erases all current arrows, circles, and notes from the transparent overlay.",
                "parameters": { "type": "object", "properties": {} }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "wait",
                "description": "Pauses for a short duration in milliseconds (max 5000ms) while an app or menu finishes loading.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "ms": { "type": "integer" }
                    },
                    "required": ["ms"]
                }
            }
        }),
    ];

    tools.push(json!({
        "type": "function",
        "function": {
            "name": "read_ui_tree",
            "description": "Reads the active Windows application's interactive UI elements as a compact text map. Call again after navigation or UI changes; element IDs only apply to the latest snapshot.",
            "parameters": {
                "type": "object",
                "properties": {
                    "window_title": { "type": "string", "description": "Optional case-insensitive window title substring to inspect." }
                }
            }
        }
    }));

    tools.push(json!({
        "type": "function",
        "function": {
            "name": "browser_snapshot",
            "description": "Reads the active browser page's interactive accessibility tree. Use delta=true after the first snapshot to retrieve changes only.",
            "parameters": {
                "type": "object",
                "properties": {
                    "delta": { "type": "boolean" }
                }
            }
        }
    }));

    if mode == AgentMode::Act {
        tools.extend([
            json!({
                "type": "function",
                "function": {
                    "name": "browser_open",
                    "description": "Opens a URL in the connected browser. The browser sidecar's domain restrictions still apply.",
                    "parameters": {
                        "type": "object",
                        "properties": { "url": { "type": "string" } },
                        "required": ["url"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "browser_click",
                    "description": "Clicks an interactive browser element reference such as @e1.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "element_ref": { "type": "string" },
                            "target_label": { "type": "string", "description": "Accessible name of the target." }
                        },
                        "required": ["element_ref"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "browser_fill",
                    "description": "Fills an interactive browser input reference.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "element_ref": { "type": "string" },
                            "value": { "type": "string" },
                            "target_label": { "type": "string", "description": "Accessible name of the target." }
                        },
                        "required": ["element_ref", "value"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "browser_auth_login",
                    "description": "Uses a named local saved-credential profile on the current login page. Credentials are never returned to the model.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "profile": { "type": "string", "description": "Saved agent-browser auth profile name." }
                        },
                        "required": ["profile"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "browser_click_ref",
                    "description": "Clicks an interactive browser element reference such as @e1.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "selector": { "type": "string" },
                            "target_label": { "type": "string", "description": "Accessible name of the target; used by Airnxy safety checks." }
                        },
                        "required": ["selector", "target_label"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "browser_fill_ref",
                    "description": "Fills a browser input reference such as @e1.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "selector": { "type": "string" },
                            "value": { "type": "string" },
                            "target_label": { "type": "string", "description": "Accessible name of the target." }
                        },
                        "required": ["selector", "value", "target_label"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "click",
                    "description": "Smoothly moves the mouse to normalized (x, y) in [0..1000] and clicks.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "button": { "type": "string", "enum": ["left", "right", "middle"] },
                            "double_click": { "type": "boolean" },
                            "target_label": { "type": "string", "description": "Name of the button or element being clicked (required for safety auditing)." }
                        },
                        "required": ["x", "y", "target_label"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "type_text",
                    "description": "Types text into the currently focused input or editor.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string" },
                            "press_enter": { "type": "boolean" }
                        },
                        "required": ["text"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "press_hotkey",
                    "description": "Presses a keyboard shortcut such as ['ctrl', 's'] or ['win', 'r'].",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "keys": {
                                "type": "array",
                                "items": { "type": "string" }
                            }
                        },
                        "required": ["keys"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "scroll",
                    "description": "Moves cursor to normalized (x, y) and scrolls vertically (positive = down, negative = up).",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "delta_y": { "type": "integer" }
                        },
                        "required": ["x", "y", "delta_y"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "click_ui_element",
                    "description": "Clicks an element ID from the latest read_ui_tree result, preferring native UI Automation patterns when available.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "element_id": { "type": "integer" },
                            "double_click": { "type": "boolean" },
                            "prefer_semantic": { "type": "boolean", "description": "Try UI Automation Invoke/Toggle/Select before a mouse click (default true)." }
                        },
                        "required": ["element_id"]
                    }
                }
            }),
            json!({
                "type": "function",
                "function": {
                    "name": "set_ui_text",
                    "description": "Sets text in an input element from the latest read_ui_tree result, using UI Automation ValuePattern where supported.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "element_id": { "type": "integer" },
                            "text": { "type": "string" },
                            "press_enter": { "type": "boolean" }
                        },
                        "required": ["element_id", "text"]
                    }
                }
            }),
        ]);
    }

    tools
}

#[cfg(test)]
mod tests {
    use super::{tool_definitions, AgentMode, AgentToolCall};
    use serde_json::Value;

    fn has_tool(tools: &[Value], name: &str) -> bool {
        tools.iter().any(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|tool_name| tool_name == name)
        })
    }

    #[test]
    fn ui_tree_is_available_in_both_modes_but_actions_only_in_act_mode() {
        let guide_tools = tool_definitions(AgentMode::Guide);
        assert!(has_tool(&guide_tools, "read_ui_tree"));
        assert!(has_tool(&guide_tools, "browser_snapshot"));
        assert!(!has_tool(&guide_tools, "browser_click_ref"));
        assert!(!has_tool(&guide_tools, "click_ui_element"));
        assert!(!has_tool(&guide_tools, "set_ui_text"));

        let act_tools = tool_definitions(AgentMode::Act);
        assert!(has_tool(&act_tools, "read_ui_tree"));
        assert!(has_tool(&act_tools, "browser_click_ref"));
        assert!(has_tool(&act_tools, "browser_auth_login"));
        assert!(has_tool(&act_tools, "click_ui_element"));
        assert!(has_tool(&act_tools, "set_ui_text"));
    }

    #[test]
    fn ui_actions_are_desktop_actions_and_semantic_click_defaults_true() {
        let click = AgentToolCall::parse("click_ui_element", r#"{"element_id":1}"#).unwrap();
        assert!(click.is_desktop_action());
        assert!(matches!(
            click,
            AgentToolCall::ClickUiElement {
                prefer_semantic: true,
                ..
            }
        ));

        let set_text =
            AgentToolCall::parse("set_ui_text", r#"{"element_id":1,"text":"hello"}"#).unwrap();
        assert!(set_text.is_desktop_action());

        let auth_login =
            AgentToolCall::parse("browser_auth_login", r#"{"profile_name":"work"}"#).unwrap();
        assert!(auth_login.is_desktop_action());
    }
}
