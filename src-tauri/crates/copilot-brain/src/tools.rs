use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum ToolAction {
    // Perception
    InspectUiTree,
    ListOpenWindows,
    FocusWindow {
        #[serde(default)]
        query: String,
        #[serde(default)]
        hwnd: Option<isize>,
    },
    LaunchApp {
        app_name: String,
    },
    LocateOnScreen {
        query: String,
        #[serde(default)]
        zoom_precision: bool,
    },

    // Desktop OS Actions (Act mode)
    Click {
        norm_x: f32,
        norm_y: f32,
        #[serde(default)]
        label: String,
    },
    DoubleClick {
        norm_x: f32,
        norm_y: f32,
        #[serde(default)]
        label: String,
    },
    RightClick {
        norm_x: f32,
        norm_y: f32,
        #[serde(default)]
        label: String,
    },
    TypeText {
        text: String,
    },
    PressHotkey {
        keys: Vec<String>,
    },
    Scroll {
        clicks: i32,
    },
    ClickUiElement {
        runtime_id: String,
        #[serde(default)]
        label: String,
    },
    SetUiText {
        runtime_id: String,
        text: String,
        #[serde(default)]
        label: String,
    },

    // Overlay Callouts (Guide & Act)
    ShowArrowNote {
        norm_x: f32,
        norm_y: f32,
        text: String,
        #[serde(default)]
        ttl_ms: Option<u64>,
    },
    ShowCircleHighlight {
        norm_x: f32,
        norm_y: f32,
        #[serde(default = "default_radius")]
        radius_px: f32,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        ttl_ms: Option<u64>,
    },
    ShowToast {
        text: String,
        #[serde(default)]
        ttl_ms: Option<u64>,
    },
    ClearOverlays,

    // Vercel Labs agent-browser MCP tools
    BrowserOpen {
        url: String,
    },
    BrowserSnapshot {
        #[serde(default = "default_true")]
        interactive: bool,
    },
    BrowserClick {
        ref_id: String,
        #[serde(default)]
        label: String,
    },
    BrowserFill {
        ref_id: String,
        value: String,
        #[serde(default)]
        label: String,
    },
    BrowserPress {
        key: String,
    },
    BrowserScroll {
        direction: String,
        #[serde(default = "default_scroll_px")]
        pixels: i32,
    },
    BrowserTabs {
        action: String,
        #[serde(default)]
        target: Option<String>,
    },
    BrowserBack,
    BrowserWait {
        #[serde(default = "default_wait_ms")]
        ms: u64,
    },
}

fn default_radius() -> f32 {
    38.0
}
fn default_true() -> bool {
    true
}
fn default_scroll_px() -> i32 {
    500
}
fn default_wait_ms() -> u64 {
    1000
}

pub fn parse_tool_call(name: &str, raw_args: &str) -> Result<ToolAction, String> {
    let mut obj: serde_json::Map<String, Value> = if raw_args.trim().is_empty() {
        serde_json::Map::new()
    } else {
        serde_json::from_str(raw_args)
            .map_err(|e| format!("Invalid JSON arguments for tool `{name}`: {e}"))?
    };
    obj.insert("tool".to_string(), Value::String(name.to_string()));
    serde_json::from_value(Value::Object(obj))
        .map_err(|e| format!("Failed parsing arguments for tool `{name}`: {e}"))
}

pub fn tool_definitions(is_act_mode: bool) -> Vec<Value> {
    let mut tools = vec![
        fn_schema(
            "inspect_ui_tree",
            "Read interactive controls (buttons, inputs, menus) from the active Windows application via UI Automation.",
            json!({ "type": "object", "properties": {} }),
        ),
        fn_schema(
            "locate_on_screen",
            "Visually locate a UI element on screen using the vision model when UIA or browser refs are unavailable. Returns normalized [0..1000] coordinates.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Description of the target button, icon, or input." },
                    "zoom_precision": { "type": "boolean", "description": "Set true for small icons/buttons requiring 2x zoom refinement." }
                },
                "required": ["query"]
            }),
        ),
        fn_schema(
            "show_arrow_note",
            "Draw a visual arrow and note on the transparent overlay pointing at [norm_x, norm_y] in 0..1000 coordinates.",
            json!({
                "type": "object",
                "properties": {
                    "norm_x": { "type": "number" },
                    "norm_y": { "type": "number" },
                    "text": { "type": "string" },
                    "ttl_ms": { "type": "integer" }
                },
                "required": ["norm_x", "norm_y", "text"]
            }),
        ),
        fn_schema(
            "show_circle_highlight",
            "Draw a glowing circle highlight on the transparent overlay around [norm_x, norm_y] in 0..1000 coordinates.",
            json!({
                "type": "object",
                "properties": {
                    "norm_x": { "type": "number" },
                    "norm_y": { "type": "number" },
                    "radius_px": { "type": "number" },
                    "label": { "type": "string" },
                    "ttl_ms": { "type": "integer" }
                },
                "required": ["norm_x", "norm_y"]
            }),
        ),
        fn_schema(
            "show_toast",
            "Show a concise status banner at the top of the screen overlay.",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "ttl_ms": { "type": "integer" }
                },
                "required": ["text"]
            }),
        ),
        fn_schema(
            "clear_overlays",
            "Remove all active overlay callouts and highlights.",
            json!({ "type": "object", "properties": {} }),
        ),
        fn_schema(
            "list_open_windows",
            "List all currently open visible desktop windows (title, process_name, hwnd). Use this to check if an app or browser is already running.",
            json!({ "type": "object", "properties": {} }),
        ),
        fn_schema(
            "browser_snapshot",
            "Read the current webpage accessibility snapshot with interactive element refs (e.g., e1, e2) via Vercel Labs agent-browser.",
            json!({
                "type": "object",
                "properties": {
                    "interactive": { "type": "boolean", "default": true }
                }
            }),
        ),
    ];

    if is_act_mode {
        tools.extend(vec![
            fn_schema(
                "focus_window",
                "Bring an already-open desktop window to the foreground by title, process name, or hwnd.",
                json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Window title or process name substring to match (e.g. 'YouTube' or 'chrome.exe')." },
                        "hwnd": { "type": "integer", "description": "Optional window handle from list_open_windows; takes precedence over query." }
                    },
                    "required": ["query"]
                }),
            ),
            fn_schema(
                "launch_app",
                "Focus an app if already running, or launch it directly (e.g. 'chrome', 'vscode', 'notepad', 'spotify'). Never click the Start menu to open apps.",
                json!({
                    "type": "object",
                    "properties": {
                        "app_name": { "type": "string", "description": "App name or alias to focus or launch (e.g. 'chrome', 'vscode', 'notepad', 'spotify')." }
                    },
                    "required": ["app_name"]
                }),
            ),
            fn_schema(
                "browser_open",
                "Navigate the browser to a URL via agent-browser and return the interactive snapshot.",
                json!({
                    "type": "object",
                    "properties": { "url": { "type": "string" } },
                    "required": ["url"]
                }),
            ),
            fn_schema(
                "browser_click",
                "Click a webpage element by its agent-browser ref (e.g. 'e12' or '@e12').",
                json!({
                    "type": "object",
                    "properties": {
                        "ref_id": { "type": "string" },
                        "label": { "type": "string", "description": "Human-readable label of the element." }
                    },
                    "required": ["ref_id"]
                }),
            ),
            fn_schema(
                "browser_fill",
                "Fill text into a webpage input by its agent-browser ref.",
                json!({
                    "type": "object",
                    "properties": {
                        "ref_id": { "type": "string" },
                        "value": { "type": "string" },
                        "label": { "type": "string" }
                    },
                    "required": ["ref_id", "value"]
                }),
            ),
            fn_schema(
                "browser_press",
                "Press a keyboard key in the active browser page (e.g. 'Enter', 'Tab', 'Escape').",
                json!({
                    "type": "object",
                    "properties": { "key": { "type": "string" } },
                    "required": ["key"]
                }),
            ),
            fn_schema(
                "browser_scroll",
                "Scroll the active webpage 'up' or 'down'.",
                json!({
                    "type": "object",
                    "properties": {
                        "direction": { "type": "string", "enum": ["up", "down"] },
                        "pixels": { "type": "integer", "default": 500 }
                    },
                    "required": ["direction"]
                }),
            ),
            fn_schema(
                "browser_tabs",
                "Manage browser tabs via agent-browser: action is 'list', 'new', 'switch', or 'close'.",
                json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "new", "switch", "close"] },
                        "target": { "type": "string", "description": "URL for 'new' or tab index/id for 'switch'/'close'." }
                    },
                    "required": ["action"]
                }),
            ),
            fn_schema(
                "browser_back",
                "Navigate back in browser history.",
                json!({ "type": "object", "properties": {} }),
            ),
            fn_schema(
                "browser_wait",
                "Wait briefly for page loads or animations (milliseconds, max 5000).",
                json!({
                    "type": "object",
                    "properties": { "ms": { "type": "integer", "default": 1000 } }
                }),
            ),
            fn_schema(
                "click_ui_element",
                "Invoke/click a native Windows UI element by runtime_id returned from inspect_ui_tree.",
                json!({
                    "type": "object",
                    "properties": {
                        "runtime_id": { "type": "string" },
                        "label": { "type": "string" }
                    },
                    "required": ["runtime_id"]
                }),
            ),
            fn_schema(
                "set_ui_text",
                "Set text inside a native Windows UI input by runtime_id returned from inspect_ui_tree.",
                json!({
                    "type": "object",
                    "properties": {
                        "runtime_id": { "type": "string" },
                        "text": { "type": "string" },
                        "label": { "type": "string" }
                    },
                    "required": ["runtime_id", "text"]
                }),
            ),
            fn_schema(
                "click",
                "Move the cursor and left-click normalized [0..1000] screen coordinates.",
                json!({
                    "type": "object",
                    "properties": {
                        "norm_x": { "type": "number" },
                        "norm_y": { "type": "number" },
                        "label": { "type": "string" }
                    },
                    "required": ["norm_x", "norm_y"]
                }),
            ),
            fn_schema(
                "double_click",
                "Move the cursor and double-click normalized [0..1000] screen coordinates.",
                json!({
                    "type": "object",
                    "properties": {
                        "norm_x": { "type": "number" },
                        "norm_y": { "type": "number" },
                        "label": { "type": "string" }
                    },
                    "required": ["norm_x", "norm_y"]
                }),
            ),
            fn_schema(
                "right_click",
                "Move the cursor and right-click normalized [0..1000] screen coordinates.",
                json!({
                    "type": "object",
                    "properties": {
                        "norm_x": { "type": "number" },
                        "norm_y": { "type": "number" },
                        "label": { "type": "string" }
                    },
                    "required": ["norm_x", "norm_y"]
                }),
            ),
            fn_schema(
                "type_text",
                "Type text at the currently focused OS cursor.",
                json!({
                    "type": "object",
                    "properties": { "text": { "type": "string" } },
                    "required": ["text"]
                }),
            ),
            fn_schema(
                "press_hotkey",
                "Press a keyboard shortcut combination (e.g. ['ctrl', 'c']).",
                json!({
                    "type": "object",
                    "properties": {
                        "keys": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["keys"]
                }),
            ),
            fn_schema(
                "scroll",
                "Scroll vertically at the current cursor position (negative = down, positive = up).",
                json!({
                    "type": "object",
                    "properties": { "clicks": { "type": "integer" } },
                    "required": ["clicks"]
                }),
            ),
        ]);
    }

    tools
}

fn fn_schema(name: &str, description: &str, parameters: Value) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{parse_tool_call, tool_definitions, ToolAction};
    use serde_json::Value;

    #[test]
    fn parses_browser_and_os_tool_calls() {
        let click =
            parse_tool_call("browser_click", r#"{"ref_id":"e12","label":"Sign in"}"#).unwrap();
        assert!(matches!(click, ToolAction::BrowserClick { ref_id, .. } if ref_id == "e12"));

        let guide_tools = tool_definitions(false);
        let act_tools = tool_definitions(true);
        assert!(act_tools.len() > guide_tools.len());
    }

    fn has_tool(tools: &[Value], name: &str) -> bool {
        tools.iter().any(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|tool_name| tool_name == name)
        })
    }

    #[test]
    fn window_tools_parse_and_are_classified_by_mode() {
        let list = parse_tool_call("list_open_windows", "").unwrap();
        assert!(matches!(list, ToolAction::ListOpenWindows));

        let focus = parse_tool_call("focus_window", r#"{"query":"chrome"}"#).unwrap();
        assert!(matches!(focus, ToolAction::FocusWindow { .. }));

        let launch = parse_tool_call("launch_app", r#"{"app_name":"vscode"}"#).unwrap();
        assert!(matches!(launch, ToolAction::LaunchApp { .. }));

        let guide_tools = tool_definitions(false);
        assert!(has_tool(&guide_tools, "list_open_windows"));
        assert!(!has_tool(&guide_tools, "focus_window"));
        assert!(!has_tool(&guide_tools, "launch_app"));

        let act_tools = tool_definitions(true);
        assert!(has_tool(&act_tools, "list_open_windows"));
        assert!(has_tool(&act_tools, "focus_window"));
        assert!(has_tool(&act_tools, "launch_app"));
    }
}
