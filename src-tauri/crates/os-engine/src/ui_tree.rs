use crate::capture::MonitorGeometry;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewportBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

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
    pub document_bounds: Option<ViewportBounds>,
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

/// Projects a CSS viewport bounding box `(x, y, width, height)` into `[0..1000]`
/// monitor coordinates using the browser's physical `Document` bounds and `devicePixelRatio`.
/// Returns `None` if the element center is scrolled offscreen outside the document viewport.
pub fn project_css_box_to_norm(
    css_x: f32,
    css_y: f32,
    css_width: f32,
    css_height: f32,
    dpr: f32,
    document_bounds: Option<ViewportBounds>,
    geom: MonitorGeometry,
) -> Option<(f32, f32)> {
    if !css_x.is_finite()
        || !css_y.is_finite()
        || !css_width.is_finite()
        || !css_height.is_finite()
        || css_width <= 0.0
        || css_height <= 0.0
    {
        return None;
    }

    let safe_dpr = if dpr.is_finite() && dpr > 0.25 {
        dpr
    } else {
        1.0
    };
    let center_phys_dx = ((css_x + css_width * 0.5) * safe_dpr).round() as i32;
    let center_phys_dy = ((css_y + css_height * 0.5) * safe_dpr).round() as i32;

    if let Some(doc) = document_bounds {
        if center_phys_dx < 0
            || center_phys_dy < 0
            || center_phys_dx > doc.width
            || center_phys_dy > doc.height
        {
            return None;
        }
        let sx = doc.left + center_phys_dx;
        let sy = doc.top + center_phys_dy;
        Some(screen_to_norm(sx, sy, geom))
    } else {
        let sx = geom.origin_x + center_phys_dx;
        let sy = geom.origin_y + center_phys_dy;
        if center_phys_dx < 0
            || center_phys_dy < 0
            || center_phys_dx > geom.width as i32
            || center_phys_dy > geom.height as i32
        {
            return None;
        }
        Some(screen_to_norm(sx, sy, geom))
    }
}

#[cfg(windows)]
mod platform {
    use super::{
        format_runtime_id, is_browser_title, parse_runtime_id, screen_to_norm, UiElementInfo,
        UiSnapshot, ViewportBounds,
    };
    use crate::capture::MonitorGeometry;
    use std::ptr::null_mut;
    use uiautomation::controls::ControlType;
    use uiautomation::patterns::{
        UIInvokePattern, UISelectionItemPattern, UITogglePattern, UIValuePattern,
    };
    use uiautomation::{UIAutomation, UIElement, UITreeWalker};
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    const MAX_TREE_DEPTH: usize = 14;
    const MAX_ELEMENTS: usize = 160;
    const MAX_VISITED_NODES: usize = 600;
    const RPC_E_CHANGED_MODE_HRESULT: i32 = -2147417850; // 0x80010106

    /// Apartment-aware RAII COM initializer per Tokio blocking thread.
    /// Calls `CoUninitialize` only on `S_OK` (0) or `S_FALSE` (1), avoiding mismatched
    /// uninitialization when `RPC_E_CHANGED_MODE` indicates STA is already active.
    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Self {
            // SAFETY: Thread-local COM initialization with null reserved pointer.
            let hr = unsafe { CoInitializeEx(null_mut(), COINIT_MULTITHREADED as u32) };
            let should_uninit = hr == 0 || hr == 1;
            if hr < 0 && hr != RPC_E_CHANGED_MODE_HRESULT {
                eprintln!("[os-engine] CoInitializeEx returned HRESULT {hr:#x}");
            }
            Self { should_uninit }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Paired strictly with a successful S_OK / S_FALSE CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    fn resolve_target_window(
        automation: &UIAutomation,
        walker: &UITreeWalker,
    ) -> Result<UIElement, String> {
        let own_pid = std::process::id();
        let root = automation
            .get_root_element()
            .map_err(|e| format!("UIA root lookup failed: {e}"))?;
        let root_id = root.get_runtime_id().unwrap_or_default();

        // 1. Check the currently focused window; use it immediately if it isn't Airnxy itself.
        if let Ok(mut cur) = automation.get_focused_element() {
            for _ in 0..24 {
                let Ok(parent) = walker.get_parent(&cur) else {
                    break;
                };
                let parent_id = parent.get_runtime_id().unwrap_or_default();
                if parent_id == root_id || parent_id.is_empty() {
                    break;
                }
                cur = parent;
            }
            let pid = cur.get_process_id().unwrap_or(0);
            if pid != 0 && pid != own_pid {
                return Ok(cur);
            }
        }

        // 2. Focused window was Airnxy HUD — walk top-level windows in Z-order and select
        //    the topmost visible non-Airnxy application window behind the HUD.
        if let Ok(mut child) = walker.get_first_child(&root) {
            for _ in 0..96 {
                let pid = child.get_process_id().unwrap_or(0);
                let offscreen = child.is_offscreen().unwrap_or(false);
                if pid != 0 && pid != own_pid && !offscreen {
                    let title = child.get_name().unwrap_or_default();
                    let trimmed = title.trim();
                    if !trimmed.is_empty() && trimmed != "Program Manager" {
                        if let Ok(rect) = child.get_bounding_rectangle() {
                            let w = rect.get_right() - rect.get_left();
                            let h = rect.get_bottom() - rect.get_top();
                            if w >= 120 && h >= 80 {
                                return Ok(child);
                            }
                        }
                    }
                }
                match walker.get_next_sibling(&child) {
                    Ok(next) => child = next,
                    Err(_) => break,
                }
            }
        }

        Ok(root)
    }

    pub fn inspect_active_window(geom: MonitorGeometry) -> Result<UiSnapshot, String> {
        let _com = ComGuard::init();
        let automation =
            UIAutomation::new().map_err(|e| format!("Failed initializing Windows UIA: {e}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("Failed creating UIA control walker: {e}"))?;

        let window = resolve_target_window(&automation, &walker)?;
        let window_title = window.get_name().unwrap_or_else(|_| "Desktop".to_string());
        let process_id = window.get_process_id().unwrap_or(0);
        let is_browser_window = is_browser_title(&window_title);

        let mut elements = Vec::new();
        let mut document_bounds = None;
        let mut visited = 0usize;
        collect_elements(
            &walker,
            &window,
            geom,
            0,
            &mut visited,
            &mut document_bounds,
            &mut elements,
        );

        Ok(UiSnapshot {
            window_title,
            process_id,
            is_browser_window,
            document_bounds,
            elements,
        })
    }

    pub fn active_browser_document_bounds() -> Option<ViewportBounds> {
        let _com = ComGuard::init();
        let automation = UIAutomation::new().ok()?;
        let walker = automation.get_control_view_walker().ok()?;
        let window = resolve_target_window(&automation, &walker).ok()?;
        let mut visited = 0usize;
        find_document_bounds(&walker, &window, 0, &mut visited)
    }

    fn find_document_bounds(
        walker: &UITreeWalker,
        node: &UIElement,
        depth: usize,
        visited: &mut usize,
    ) -> Option<ViewportBounds> {
        if depth > 10 || *visited >= 300 {
            return None;
        }
        *visited += 1;

        if let Ok(ControlType::Document) = node.get_control_type() {
            if let Ok(rect) = node.get_bounding_rectangle() {
                let w = rect.get_right() - rect.get_left();
                let h = rect.get_bottom() - rect.get_top();
                if w > 80 && h > 80 {
                    return Some(ViewportBounds {
                        left: rect.get_left(),
                        top: rect.get_top(),
                        width: w,
                        height: h,
                    });
                }
            }
        }

        if let Ok(mut child) = walker.get_first_child(node) {
            loop {
                if let Some(found) = find_document_bounds(walker, &child, depth + 1, visited) {
                    return Some(found);
                }
                if *visited >= 300 {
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

    fn collect_elements(
        walker: &UITreeWalker,
        node: &UIElement,
        geom: MonitorGeometry,
        depth: usize,
        visited: &mut usize,
        doc_bounds: &mut Option<ViewportBounds>,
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
                    if ct == ControlType::Document && doc_bounds.is_none() {
                        if let Ok(rect) = node.get_bounding_rectangle() {
                            let w = rect.get_right() - rect.get_left();
                            let h = rect.get_bottom() - rect.get_top();
                            if w > 80 && h > 80 {
                                *doc_bounds = Some(ViewportBounds {
                                    left: rect.get_left(),
                                    top: rect.get_top(),
                                    width: w,
                                    height: h,
                                });
                            }
                        }
                    }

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
                collect_elements(walker, &child, geom, depth + 1, visited, doc_bounds, out);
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

    fn find_by_runtime_id_scoped(
        automation: &UIAutomation,
        walker: &UITreeWalker,
        target: &[i32],
    ) -> Result<UIElement, String> {
        let active_window = resolve_target_window(automation, walker)?;
        let mut visited = 0usize;
        if let Some(found) = dfs_runtime_id(
            walker,
            &active_window,
            target,
            0,
            MAX_TREE_DEPTH,
            &mut visited,
        ) {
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
        let _com = ComGuard::init();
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

        if let Ok(toggle) = elem.get_pattern::<UITogglePattern>() {
            toggle
                .toggle()
                .map_err(|e| format!("UIA TogglePattern failed for '{name}': {e}"))?;
            return Ok(format!("Toggled UI element '{name}'"));
        }

        if let Ok(selection) = elem.get_pattern::<UISelectionItemPattern>() {
            selection
                .select()
                .map_err(|e| format!("UIA SelectionItemPattern failed for '{name}': {e}"))?;
            return Ok(format!("Selected UI element '{name}'"));
        }

        elem.click()
            .map_err(|e| format!("UIA click fallback failed for '{name}': {e}"))?;
        Ok(format!("Clicked UI element '{name}'"))
    }

    pub fn set_value_by_runtime_id(runtime_id: &str, value: &str) -> Result<String, String> {
        let _com = ComGuard::init();
        let target = parse_runtime_id(runtime_id)?;
        let automation =
            UIAutomation::new().map_err(|e| format!("Failed initializing Windows UIA: {e}"))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("Failed creating UIA control walker: {e}"))?;
        let elem = find_by_runtime_id_scoped(&automation, &walker, &target)?;
        let name = elem.get_name().unwrap_or_else(|_| runtime_id.to_string());

        let _ = elem.set_focus();
        let pattern = elem.get_pattern::<UIValuePattern>().map_err(|e| {
            format!("Element '{name}' does not support direct text value input: {e}")
        })?;
        pattern
            .set_value(value)
            .map_err(|e| format!("Failed setting value on '{name}': {e}"))?;
        Ok(format!("Updated value on '{name}'"))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{UiSnapshot, ViewportBounds};
    use crate::capture::MonitorGeometry;

    pub fn inspect_active_window(_geom: MonitorGeometry) -> Result<UiSnapshot, String> {
        Err("Windows UI Automation is only available on Windows hosts.".to_string())
    }

    pub fn active_browser_document_bounds() -> Option<ViewportBounds> {
        None
    }

    pub fn invoke_by_runtime_id(_runtime_id: &str) -> Result<String, String> {
        Err("Windows UI Automation is only available on Windows hosts.".to_string())
    }

    pub fn set_value_by_runtime_id(_runtime_id: &str, _value: &str) -> Result<String, String> {
        Err("Windows UI Automation is only available on Windows hosts.".to_string())
    }
}

pub use platform::{
    active_browser_document_bounds, inspect_active_window, invoke_by_runtime_id,
    set_value_by_runtime_id,
};

#[cfg(test)]
mod tests {
    use super::{
        format_runtime_id, parse_runtime_id, project_css_box_to_norm, screen_to_norm,
        ViewportBounds,
    };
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

    #[test]
    fn projects_dpi_scaled_dom_boxes_and_clips_offscreen_elements() {
        let geom = MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            width: 1920,
            height: 1080,
        };
        // Browser Document starts below 120px tab+URL chrome at 150% DPI (dpr = 1.5)
        let doc = ViewportBounds {
            left: 0,
            top: 120,
            width: 1920,
            height: 960,
        };

        // CSS center (640, 280) * 1.5 = physical (960, 420) inside doc -> screen (960, 540) -> norm (500, 500)
        let projected =
            project_css_box_to_norm(600.0, 260.0, 80.0, 40.0, 1.5, Some(doc), geom).unwrap();
        assert!((projected.0 - 500.0).abs() < 0.5);
        assert!((projected.1 - 500.0).abs() < 0.5);

        // Offscreen scrolled element below document viewport returns None
        assert!(project_css_box_to_norm(100.0, 900.0, 50.0, 30.0, 1.5, Some(doc), geom).is_none());
    }
}
