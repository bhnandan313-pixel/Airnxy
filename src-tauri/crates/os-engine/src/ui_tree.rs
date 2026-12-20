use crate::capture::MonitorGeometry;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiElementInfo {
    pub runtime_id: String,
    pub name: String,
    pub control_type: String,
    pub enabled: bool,
    pub norm_x: f32,
    pub norm_y: f32,
    pub screen_x: i32,
    pub screen_y: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub window_title: String,
    pub process_id: u32,
    pub is_browser_window: bool,
    pub elements: Vec<UiElementInfo>,
}

pub fn format_runtime_id(ids: &[i32]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

pub fn parse_runtime_id(raw: &str) -> Result<Vec<i32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Runtime ID cannot be empty".to_string());
    }
    trimmed
        .split('.')
        .map(|part| {
            part.trim()
                .parse::<i32>()
                .map_err(|_| format!("Invalid runtime_id segment: '{part}'"))
        })
        .collect()
}

pub fn is_browser_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.contains("chrome")
        || lower.contains("edge")
        || lower.contains("brave")
        || lower.contains("firefox")
        || lower.contains("arc")
        || lower.contains("opera")
        || lower.contains("vivaldi")
}

pub fn screen_to_norm(screen_x: i32, screen_y: i32, geom: MonitorGeometry) -> (f32, f32) {
    let w = geom.width.max(1) as f32;
    let h = geom.height.max(1) as f32;
    let nx = (((screen_x - geom.origin_x) as f32 / w) * 1000.0).clamp(0.0, 1000.0);
    let ny = (((screen_y - geom.origin_y) as f32 / h) * 1000.0).clamp(0.0, 1000.0);
    (nx, ny)
}

#[cfg(windows)]
mod platform {
    use super::{
        format_runtime_id, is_browser_title, parse_runtime_id, screen_to_norm, UiElementInfo,
        UiSnapshot,
    };
    use crate::capture::MonitorGeometry;
    use uiautomation::controls::ControlType;
    use uiautomation::patterns::{UIInvokePattern, UIValuePattern};
    use uiautomation::{UIAutomation, UIElement, UITreeWalker};

    const MAX_TREE_DEPTH: usize = 9;
    const MAX_ELEMENTS: usize = 120;
    const MAX_VISITED_NODES: usize = 450;

    fn resolve_active_window(
        automation: &UIAutomation,
        walker: &UITreeWalker,
    ) -> Result<UIElement, String> {
        let root = automation
            .get_root_element()
            .map_err(|e| format!("UIA root lookup failed: {e}"))?;
        let root_id = root.get_runtime_id().unwrap_or_default();

        let Ok(mut cur) = automation.get_focused_element() else {
            return Ok(root);
        };

        for _ in 0..24 {
            let Ok(parent) = walker.get_parent(&cur) else {
                break;
            };
            let parent_id = parent.get_runtime_id().unwrap_or_default();
            if parent_id == root_id || parent_id.is_empty() {
                return Ok(cur);
            }
            cur = parent;
        }
        Ok(cur)
    }

    pub fn inspect_active_window(geom: MonitorGeometry) -> Result<UiSnapshot, String> {
        let automation =
            UIAutomation::new().map_err(|e| format!("Failed initializing Windows UIA: {e}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("Failed creating UIA control walker: {e}"))?;

        let window = resolve_active_window(&automation, &walker)?;
        let window_title = window.get_name().unwrap_or_else(|_| "Desktop".to_string());
        let process_id = window.get_process_id().unwrap_or(0);
        let is_browser_window = is_browser_title(&window_title);

        let mut elements = Vec::new();
        let mut visited = 0usize;
        collect_elements(
            &walker,
            &window,
            geom,
            0,
            &mut visited,
            &mut elements,
        );

        Ok(UiSnapshot {
            window_title,
            process_id,
            is_browser_window,
            elements,
        })
    }

    fn collect_elements(
        walker: &UITreeWalker,
        node: &UIElement,
        geom: MonitorGeometry,
        depth: usize,
        visited: &mut usize,
        out: &mut Vec<UiElementInfo>,
    ) {
        if depth > MAX_TREE_DEPTH || out.len() >= MAX_ELEMENTS || *visited >= MAX_VISITED_NODES {
            return;
        }
        *visited += 1;

        if depth > 0 {
            let offscreen = node.is_offscreen().unwrap_or(false);
            if !offscreen {
                if let Ok(ct) = node.get_control_type() {
                    if is_interactive_control(ct) {
                        let name = node.get_name().unwrap_or_default().trim().to_string();
                        if !name.is_empty() {
                            if let Ok(rect) = node.get_bounding_rectangle() {
                                let w = rect.get_right() - rect.get_left();
                                let h = rect.get_bottom() - rect.get_top();
                                if w > 2 && h > 2 {
                                    let cx = rect.get_left() + w / 2;
                                    let cy = rect.get_top() + h / 2;
                                    let (norm_x, norm_y) = screen_to_norm(cx, cy, geom);
                                    let rid = node
                                        .get_runtime_id()
                                        .map(|ids| format_runtime_id(&ids))
                                        .unwrap_or_default();
                                    if !rid.is_empty() {
                                        out.push(UiElementInfo {
                                            runtime_id: rid,
                                            name,
                                            control_type: format!("{ct:?}"),
                                            enabled: node.is_enabled().unwrap_or(true),
                                            norm_x,
                                            norm_y,
                                            screen_x: cx,
                                            screen_y: cy,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Ok(mut child) = walker.get_first_child(node) {
            loop {
                collect_elements(walker, &child, geom, depth + 1, visited, out);
                if out.len() >= MAX_ELEMENTS || *visited >= MAX_VISITED_NODES {
                    break;
                }
                match walker.get_next_sibling(&child) {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }
    }

    fn is_interactive_control(ct: ControlType) -> bool {
        matches!(
            ct,
            ControlType::Button
                | ControlType::Edit
                | ControlType::Hyperlink
                | ControlType::MenuItem
                | ControlType::TabItem
                | ControlType::CheckBox
                | ControlType::RadioButton
                | ControlType::ComboBox
                | ControlType::ListItem
                | ControlType::TreeItem
                | ControlType::Slider
        )
    }

    /// Searches ONLY the active window first (preventing full-desktop DFS hangs),
    /// with a tight node budget.
    fn find_by_runtime_id_scoped(
        automation: &UIAutomation,
        walker: &UITreeWalker,
        target: &[i32],
    ) -> Result<UIElement, String> {
        let active_window = resolve_active_window(automation, walker)?;
        let mut visited = 0usize;
        if let Some(found) =
            dfs_runtime_id(walker, &active_window, target, 0, MAX_TREE_DEPTH, &mut visited)
        {
            return Ok(found);
        }
        Err(format!(
            "UI element {} not found in active window (searched {visited} nodes). Refresh the UI tree first.",
            format_runtime_id(target)
        ))
    }

    fn dfs_runtime_id(
        walker: &UITreeWalker,
        node: &UIElement,
        target: &[i32],
        depth: usize,
        max_depth: usize,
        visited: &mut usize,
    ) -> Option<UIElement> {
        if depth > max_depth || *visited >= MAX_VISITED_NODES {
            return None;
        }
        *visited += 1;
        if let Ok(rid) = node.get_runtime_id() {
            if rid == target {
                return Some(node.clone());
            }
        }
        if let Ok(mut child) = walker.get_first_child(node) {
            loop {
                if let Some(found) =
                    dfs_runtime_id(walker, &child, target, depth + 1, max_depth, visited)
                {
                    return Some(found);
                }
                if *visited >= MAX_VISITED_NODES {
                    break;
                }
                match walker.get_next_sibling(&child) {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }
        None
    }

    pub fn invoke_by_runtime_id(runtime_id: &str) -> Result<String, String> {
        let target = parse_runtime_id(runtime_id)?;
        let automation =
            UIAutomation::new().map_err(|e| format!("Failed initializing Windows UIA: {e}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("Failed creating UIA control walker: {e}"))?;
        let elem = find_by_runtime_id_scoped(&automation, &walker, &target)?;
        let name = elem.get_name().unwrap_or_else(|_| runtime_id.to_string());

        if let Ok(pattern) = elem.get_pattern::<UIInvokePattern>() {
            pattern
                .invoke()
                .map_err(|e| format!("UIA InvokePattern failed for '{name}': {e}"))?;
            return Ok(format!("Invoked UI element '{name}'"));
        }

        elem.click()
            .map_err(|e| format!("UIA click fallback failed for '{name}': {e}"))?;
        Ok(format!("Clicked UI element '{name}'"))
    }

    pub fn set_value_by_runtime_id(runtime_id: &str, value: &str) -> Result<String, String> {
        let target = parse_runtime_id(runtime_id)?;
        let automation =
            UIAutomation::new().map_err(|e| format!("Failed initializing Windows UIA: {e}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("Failed creating UIA control walker: {e}"))?;
        let elem = find_by_runtime_id_scoped(&automation, &walker, &target)?;
        let name = elem.get_name().unwrap_or_else(|_| runtime_id.to_string());

        let _ = elem.set_focus();
        let pattern = elem
            .get_pattern::<UIValuePattern>()
            .map_err(|e| format!("Element '{name}' does not support direct text value input: {e}"))?;
        pattern
            .set_value(value)
            .map_err(|e| format!("Failed setting value on '{name}': {e}"))?;
        Ok(format!("Updated value on '{name}'"))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::UiSnapshot;
    use crate::capture::MonitorGeometry;

    pub fn inspect_active_window(_geom: MonitorGeometry) -> Result<UiSnapshot, String> {
        Err("Windows UI Automation is only available on Windows hosts.".to_string())
    }

    pub fn invoke_by_runtime_id(_runtime_id: &str) -> Result<String, String> {
        Err("Windows UI Automation is only available on Windows hosts.".to_string())
    }

    pub fn set_value_by_runtime_id(_runtime_id: &str, _value: &str) -> Result<String, String> {
        Err("Windows UI Automation is only available on Windows hosts.".to_string())
    }
}

pub use platform::{inspect_active_window, invoke_by_runtime_id, set_value_by_runtime_id};

#[cfg(test)]
mod tests {
    use super::{format_runtime_id, parse_runtime_id, screen_to_norm};
    use crate::capture::MonitorGeometry;

    #[test]
    fn roundtrips_runtime_ids() {
        let formatted = format_runtime_id(&[42, 1024, 7]);
        assert_eq!(formatted, "42.1024.7");
        assert_eq!(parse_runtime_id(&formatted).unwrap(), vec![42, 1024, 7]);
    }

    #[test]
    fn normalizes_negative_monitor_origins_accurately() {
        let left_monitor = MonitorGeometry {
            origin_x: -1920,
            origin_y: 0,
            width: 1920,
            height: 1080,
        };
        let (nx, ny) = screen_to_norm(-960, 540, left_monitor);
        assert!((nx - 500.0).abs() < 0.1);
        assert!((ny - 500.0).abs() < 0.1);
    }
}