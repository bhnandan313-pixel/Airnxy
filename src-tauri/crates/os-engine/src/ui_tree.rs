use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiNode {
    pub id: usize,
    pub role: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    pub bounds: [i32; 4],
    pub center_x: i32,
    pub center_y: i32,
    pub norm_x: f32,
    pub norm_y: f32,
    pub runtime_id: Vec<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub active_app: String,
    pub window_bounds: [i32; 4],
    pub screen_width: u32,
    pub screen_height: u32,
    pub elements: Vec<UiNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptionRoute {
    BrowserCdp,
    NativeUia,
    VisionFallback,
}

impl UiSnapshot {
    pub fn recommended_route(&self) -> PerceptionRoute {
        let title = self.active_app.to_lowercase();
        let is_chromium_browser = [
            "google chrome",
            "microsoft edge",
            "brave",
            "arc",
            "chromium",
            "vivaldi",
        ]
        .iter()
        .any(|hint| title.ends_with(hint) || title.contains(&format!(" - {hint}")));

        if is_chromium_browser {
            PerceptionRoute::BrowserCdp
        } else if self.elements.len() >= 3 {
            PerceptionRoute::NativeUia
        } else {
            PerceptionRoute::VisionFallback
        }
    }

    pub fn browser_viewport_bounds(&self) -> Option<[i32; 4]> {
        self.elements
            .iter()
            .find(|element| element.role.eq_ignore_ascii_case("Document"))
            .map(|element| element.bounds)
    }

    pub fn to_llm_text(&self) -> String {
        let mut out = format!(
            "ACTIVE WINDOW: \"{}\" (screen {}x{})\nINTERACTIVE ELEMENTS ({}):\n",
            self.active_app,
            self.screen_width,
            self.screen_height,
            self.elements.len()
        );

        for element in &self.elements {
            let value = match &element.value {
                Some(value) if !value.is_empty() => {
                    format!(" value=\"{}\"", truncate_str(value, 48))
                }
                _ => String::new(),
            };
            out.push_str(&format!(
                "[{}] {} \"{}\"{} @ ({:.0}, {:.0})\n",
                element.id,
                element.role,
                truncate_str(&element.name, 64),
                value,
                element.norm_x,
                element.norm_y
            ));
        }

        if self.elements.is_empty() {
            out.push_str(
                "(No UIA elements exposed - this window may be a canvas/game; use vision if needed.)\n",
            );
        }

        out
    }

    pub fn get_by_id(&self, id: usize) -> Option<&UiNode> {
        self.elements.iter().find(|element| element.id == id)
    }
}

fn truncate_str(value: &str, max_chars: usize) -> String {
    let cleaned = value.replace(['\r', '\n', '\t'], " ");
    if cleaned.chars().count() <= max_chars {
        cleaned
    } else {
        let mut truncated: String = cleaned.chars().take(max_chars).collect();
        truncated.push('…');
        truncated
    }
}

#[cfg(windows)]
mod win_impl {
    use super::{UiNode, UiSnapshot};
    use uiautomation::patterns::{
        UIInvokePattern, UISelectionItemPattern, UITogglePattern, UIValuePattern,
    };
    use uiautomation::types::ControlType;
    use uiautomation::{UIAutomation, UIElement, UITreeWalker};

    const MAX_DEPTH: usize = 14;
    const MAX_ELEMENTS: usize = 160;

    struct ComGuard {
        should_uninitialize: bool,
    }

    impl ComGuard {
        fn new() -> Result<Self, String> {
            use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

            const S_OK: i32 = 0;
            const S_FALSE: i32 = 1;
            const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;

            let result =
                unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED as u32) };
            match result {
                S_OK | S_FALSE => Ok(Self {
                    should_uninitialize: true,
                }),
                RPC_E_CHANGED_MODE => Ok(Self {
                    should_uninitialize: false,
                }),
                error => Err(format!(
                    "CoInitializeEx failed with HRESULT: 0x{:08X}",
                    error as u32
                )),
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninitialize {
                use windows_sys::Win32::System::Com::CoUninitialize;
                unsafe { CoUninitialize() };
            }
        }
    }

    pub fn capture_ui_tree(
        screen_width: u32,
        screen_height: u32,
        window_title_filter: Option<&str>,
    ) -> Result<UiSnapshot, String> {
        let _com = ComGuard::new()?;
        let automation =
            UIAutomation::new_direct().map_err(|error| format!("UIA init failed: {error}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|error| format!("Failed to create UIA walker: {error}"))?;

        let target_window = resolve_target_window(&automation, &walker, window_title_filter)?;
        let active_app = target_window
            .get_name()
            .unwrap_or_else(|_| "Unknown Windows App".to_string());
        let window_bounds = target_window
            .get_bounding_rectangle()
            .map(|rect| {
                [
                    rect.get_left(),
                    rect.get_top(),
                    rect.get_right(),
                    rect.get_bottom(),
                ]
            })
            .unwrap_or([0, 0, screen_width as i32, screen_height as i32]);

        let mut elements = Vec::with_capacity(64);
        walk_collect(
            &walker,
            &target_window,
            0,
            screen_width.max(1),
            screen_height.max(1),
            &mut elements,
        );

        Ok(UiSnapshot {
            active_app,
            window_bounds,
            screen_width,
            screen_height,
            elements,
        })
    }

    pub fn invoke_by_runtime_id(runtime_id: &[i32]) -> Result<bool, String> {
        let _com = ComGuard::new()?;
        if runtime_id.is_empty() {
            return Ok(false);
        }

        let automation =
            UIAutomation::new_direct().map_err(|error| format!("UIA init failed: {error}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|error| format!("UIA walker failed: {error}"))?;
        let root = automation
            .get_root_element()
            .map_err(|error| format!("UIA root failed: {error}"))?;
        let Some(element) = find_by_runtime_id(&walker, &root, runtime_id, 0) else {
            return Err("UIA element is no longer available; refresh the UI tree.".to_string());
        };

        if let Ok(pattern) = element.get_pattern::<UIInvokePattern>() {
            pattern
                .invoke()
                .map_err(|error| format!("UIInvokePattern::invoke failed: {error}"))?;
            return Ok(true);
        }

        if let Ok(pattern) = element.get_pattern::<UITogglePattern>() {
            pattern
                .toggle()
                .map_err(|error| format!("UITogglePattern::toggle failed: {error}"))?;
            return Ok(true);
        }

        if let Ok(pattern) = element.get_pattern::<UISelectionItemPattern>() {
            pattern
                .select()
                .map_err(|error| format!("UISelectionItemPattern::select failed: {error}"))?;
            return Ok(true);
        }

        Ok(false)
    }

    pub fn set_value_by_runtime_id(runtime_id: &[i32], text: &str) -> Result<bool, String> {
        let _com = ComGuard::new()?;
        if runtime_id.is_empty() {
            return Ok(false);
        }

        let automation =
            UIAutomation::new_direct().map_err(|error| format!("UIA init failed: {error}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|error| format!("UIA walker failed: {error}"))?;
        let root = automation
            .get_root_element()
            .map_err(|error| format!("UIA root failed: {error}"))?;
        let Some(element) = find_by_runtime_id(&walker, &root, runtime_id, 0) else {
            return Err("UIA element is no longer available; refresh the UI tree.".to_string());
        };

        let _ = element.set_focus();
        if let Ok(pattern) = element.get_pattern::<UIValuePattern>() {
            if !pattern.is_readonly().unwrap_or(true) {
                pattern
                    .set_value(text)
                    .map_err(|error| format!("UIValuePattern::set_value failed: {error}"))?;
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn resolve_target_window(
        automation: &UIAutomation,
        walker: &UITreeWalker,
        window_title_filter: Option<&str>,
    ) -> Result<UIElement, String> {
        let own_process_id = std::process::id();
        let root = automation
            .get_root_element()
            .map_err(|error| format!("Failed to get desktop root: {error}"))?;

        if let Some(filter) = window_title_filter
            .map(str::trim)
            .filter(|filter| !filter.is_empty())
        {
            let needle = filter.to_lowercase();
            if let Ok(mut child) = walker.get_first_child(&root) {
                loop {
                    let process_id = child.get_process_id().unwrap_or(0);
                    let name = child.get_name().unwrap_or_default();
                    if process_id != own_process_id && name.to_lowercase().contains(&needle) {
                        return Ok(child);
                    }
                    match walker.get_next_sibling(&child) {
                        Ok(next) => child = next,
                        Err(_) => break,
                    }
                }
            }
            return Err(format!(
                "No non-Airnxy window matched the title filter \"{filter}\"."
            ));
        }

        if let Ok(focused) = automation.get_focused_element() {
            if focused.get_process_id().unwrap_or(0) != own_process_id {
                if let Some(top) = climb_to_top_window(walker, focused, &root) {
                    if top.get_process_id().unwrap_or(0) != own_process_id {
                        return Ok(top);
                    }
                }
            }
        }

        if let Ok(mut child) = walker.get_first_child(&root) {
            loop {
                let process_id = child.get_process_id().unwrap_or(0);
                let class_name = child.get_classname().unwrap_or_default();
                let name = child.get_name().unwrap_or_default();
                let offscreen = child.is_offscreen().unwrap_or(true);
                let is_shell_chrome = matches!(
                    class_name.as_str(),
                    "Shell_TrayWnd" | "Progman" | "WorkerW" | "Shell_SecondaryTrayWnd"
                );

                if process_id != own_process_id
                    && !offscreen
                    && !is_shell_chrome
                    && !name.is_empty()
                {
                    return Ok(child);
                }

                match walker.get_next_sibling(&child) {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }

        Err("No active non-Airnxy window found on desktop.".to_string())
    }

    fn climb_to_top_window(
        walker: &UITreeWalker,
        mut element: UIElement,
        root: &UIElement,
    ) -> Option<UIElement> {
        let root_runtime_id = root.get_runtime_id().ok();
        let mut last_window = None;

        for _ in 0..32 {
            if element.get_control_type().ok() == Some(ControlType::Window) {
                last_window = Some(element.clone());
            }
            match walker.get_parent(&element) {
                Ok(parent) => {
                    if root_runtime_id.is_some() && parent.get_runtime_id().ok() == root_runtime_id
                    {
                        return last_window.or(Some(element));
                    }
                    element = parent;
                }
                Err(_) => break,
            }
        }
        last_window
    }

    fn walk_collect(
        walker: &UITreeWalker,
        element: &UIElement,
        depth: usize,
        screen_width: u32,
        screen_height: u32,
        out: &mut Vec<UiNode>,
    ) {
        if depth > MAX_DEPTH || out.len() >= MAX_ELEMENTS {
            return;
        }
        if depth > 0 && element.is_offscreen().unwrap_or(false) {
            return;
        }

        if depth > 0 {
            if let Ok(control_type) = element.get_control_type() {
                if is_interactive_control(control_type) && element.is_enabled().unwrap_or(true) {
                    if let Ok(rect) = element.get_bounding_rectangle() {
                        let width = rect.get_width();
                        let height = rect.get_height();
                        if width >= 4 && height >= 4 {
                            let name = element.get_name().unwrap_or_default().trim().to_string();
                            let automation_id = element
                                .get_automation_id()
                                .ok()
                                .map(|value| value.trim().to_string())
                                .filter(|value| !value.is_empty());
                            let value = element
                                .get_pattern::<UIValuePattern>()
                                .ok()
                                .and_then(|pattern| pattern.get_value().ok())
                                .map(|value| value.trim().to_string())
                                .filter(|value| !value.is_empty());

                            if !name.is_empty()
                                || value.is_some()
                                || matches!(control_type, ControlType::Edit | ControlType::Document)
                            {
                                let center_x = rect.get_left() + width / 2;
                                let center_y = rect.get_top() + height / 2;
                                let norm_x = ((center_x as f32 / screen_width as f32) * 1000.0)
                                    .clamp(0.0, 1000.0);
                                let norm_y = ((center_y as f32 / screen_height as f32) * 1000.0)
                                    .clamp(0.0, 1000.0);
                                let id = out.len() + 1;
                                out.push(UiNode {
                                    id,
                                    role: format!("{control_type:?}"),
                                    name: if name.is_empty() {
                                        automation_id
                                            .clone()
                                            .unwrap_or_else(|| format!("{control_type:?}"))
                                    } else {
                                        name
                                    },
                                    value,
                                    automation_id,
                                    bounds: [
                                        rect.get_left(),
                                        rect.get_top(),
                                        rect.get_right(),
                                        rect.get_bottom(),
                                    ],
                                    center_x,
                                    center_y,
                                    norm_x,
                                    norm_y,
                                    runtime_id: element.get_runtime_id().unwrap_or_default(),
                                });
                            }
                        }
                    }
                }
            }
        }

        if let Ok(mut child) = walker.get_first_child(element) {
            loop {
                walk_collect(walker, &child, depth + 1, screen_width, screen_height, out);
                if out.len() >= MAX_ELEMENTS {
                    break;
                }
                match walker.get_next_sibling(&child) {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }
    }

    fn find_by_runtime_id(
        walker: &UITreeWalker,
        element: &UIElement,
        target_runtime_id: &[i32],
        depth: usize,
    ) -> Option<UIElement> {
        if depth > MAX_DEPTH + 2 {
            return None;
        }
        if element
            .get_runtime_id()
            .map(|runtime_id| runtime_id == target_runtime_id)
            .unwrap_or(false)
        {
            return Some(element.clone());
        }

        if let Ok(mut child) = walker.get_first_child(element) {
            loop {
                if let Some(found) =
                    find_by_runtime_id(walker, &child, target_runtime_id, depth + 1)
                {
                    return Some(found);
                }
                match walker.get_next_sibling(&child) {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }
        None
    }

    fn is_interactive_control(control_type: ControlType) -> bool {
        matches!(
            control_type,
            ControlType::Button
                | ControlType::Edit
                | ControlType::Document
                | ControlType::Hyperlink
                | ControlType::MenuItem
                | ControlType::TabItem
                | ControlType::ListItem
                | ControlType::TreeItem
                | ControlType::CheckBox
                | ControlType::RadioButton
                | ControlType::ComboBox
                | ControlType::SplitButton
                | ControlType::Slider
                | ControlType::DataItem
                | ControlType::ToolBar
        )
    }
}

#[cfg(windows)]
pub use win_impl::{capture_ui_tree, invoke_by_runtime_id, set_value_by_runtime_id};

#[cfg(not(windows))]
pub fn capture_ui_tree(
    _screen_width: u32,
    _screen_height: u32,
    _window_title_filter: Option<&str>,
) -> Result<UiSnapshot, String> {
    Err("Windows UI Automation is only available on Windows.".to_string())
}

#[cfg(not(windows))]
pub fn invoke_by_runtime_id(_runtime_id: &[i32]) -> Result<bool, String> {
    Err("Windows UI Automation is only available on Windows.".to_string())
}

#[cfg(not(windows))]
pub fn set_value_by_runtime_id(_runtime_id: &[i32], _text: &str) -> Result<bool, String> {
    Err("Windows UI Automation is only available on Windows.".to_string())
}

#[cfg(test)]
mod tests {
    use super::{PerceptionRoute, UiNode, UiSnapshot};

    fn snapshot(active_app: &str, element_count: usize) -> UiSnapshot {
        UiSnapshot {
            active_app: active_app.to_string(),
            window_bounds: [0, 0, 1000, 800],
            screen_width: 1000,
            screen_height: 800,
            elements: (0..element_count)
                .map(|index| UiNode {
                    id: index + 1,
                    role: "Button".to_string(),
                    name: format!("Button {index}"),
                    value: None,
                    automation_id: None,
                    bounds: [0, 0, 10, 10],
                    center_x: 5,
                    center_y: 5,
                    norm_x: 5.0,
                    norm_y: 5.0,
                    runtime_id: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn recommends_browser_cdp_for_chromium_windows() {
        assert_eq!(
            snapshot("Search - Google Chrome", 0).recommended_route(),
            PerceptionRoute::BrowserCdp
        );
        assert_eq!(
            snapshot("Settings - Microsoft Edge", 0).recommended_route(),
            PerceptionRoute::BrowserCdp
        );
    }

    #[test]
    fn recommends_native_uia_or_vision_for_other_windows() {
        assert_eq!(
            snapshot("File Explorer", 3).recommended_route(),
            PerceptionRoute::NativeUia
        );
        assert_eq!(
            snapshot("Canvas App", 2).recommended_route(),
            PerceptionRoute::VisionFallback
        );
    }

    #[test]
    fn snapshot_formats_elements_and_looks_them_up_by_id() {
        let snapshot = UiSnapshot {
            active_app: "Example".to_string(),
            window_bounds: [0, 0, 1000, 800],
            screen_width: 1000,
            screen_height: 800,
            elements: vec![UiNode {
                id: 1,
                role: "Edit".to_string(),
                name: "Search".to_string(),
                value: Some("query".to_string()),
                automation_id: None,
                bounds: [10, 20, 110, 50],
                center_x: 60,
                center_y: 35,
                norm_x: 60.0,
                norm_y: 44.0,
                runtime_id: vec![1, 2, 3],
            }],
        };

        assert_eq!(
            snapshot.get_by_id(1).map(|node| node.name.as_str()),
            Some("Search")
        );
        assert!(snapshot
            .to_llm_text()
            .contains("[1] Edit \"Search\" value=\"query\" @ (60, 44)"));
        assert!(snapshot.get_by_id(2).is_none());
    }
}
