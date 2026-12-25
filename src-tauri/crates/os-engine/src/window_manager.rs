use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenWindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub process_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LaunchResult {
    pub action: String, // "focused_existing" | "launched"
    pub target: String,
    pub detail: String,
}

/// Validates that an app launch target contains no shell metacharacters or flag smuggling.
pub fn validate_app_target(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("app name cannot be empty".to_string());
    }
    if trimmed.starts_with('-') {
        return Err("app name cannot start with '-'".to_string());
    }
    const FORBIDDEN: &[char] = &[
        '&', '|', ';', '>', '<', '`', '$', '^', '\n', '\r', '"', '\'',
    ];
    if trimmed.chars().any(|c| FORBIDDEN.contains(&c)) {
        return Err("app name contains forbidden shell characters".to_string());
    }
    Ok(trimmed.to_string())
}

/// Maps friendly app names to canonical Windows launch targets and process hints.
pub fn resolve_app_alias(input: &str) -> (&'static str, &'static str) {
    match input.trim().to_lowercase().as_str() {
        "chrome" | "google chrome" => ("chrome", "chrome.exe"),
        "edge" | "microsoft edge" => ("msedge", "msedge.exe"),
        "brave" => ("brave", "brave.exe"),
        "firefox" => ("firefox", "firefox.exe"),
        "vscode" | "vs code" | "code" | "visual studio code" => ("code", "code.exe"),
        "notepad" => ("notepad", "notepad.exe"),
        "explorer" | "file explorer" | "files" => ("explorer", "explorer.exe"),
        "calculator" | "calc" => ("calc", "calculatorapp.exe"),
        "terminal" | "windows terminal" | "wt" => ("wt", "windowsterminal.exe"),
        "spotify" => ("spotify:", "spotify.exe"),
        "discord" => ("discord:", "discord.exe"),
        "settings" | "windows settings" => ("ms-settings:", "systemsettings.exe"),
        _ => ("", ""),
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, MAX_PATH};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    struct EnumState {
        self_pid: u32,
        windows: Vec<OpenWindowInfo>,
    }

    unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut EnumState);

        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }

        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return 1;
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == state.self_pid {
            return 1;
        }

        let mut title_buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
        if copied <= 0 {
            return 1;
        }

        let title = OsString::from_wide(&title_buf[..copied as usize])
            .to_string_lossy()
            .trim()
            .to_string();

        if title.is_empty() || title == "Program Manager" {
            return 1;
        }

        let process_name = query_process_name(pid).unwrap_or_default();

        state.windows.push(OpenWindowInfo {
            hwnd: hwnd as isize,
            pid,
            title,
            process_name,
        });

        1
    }

    unsafe fn query_process_name(pid: u32) -> Option<String> {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }

        let mut buf = vec![0u16; MAX_PATH as usize];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);

        if ok == 0 || size == 0 {
            return None;
        }

        let full = OsString::from_wide(&buf[..size as usize])
            .to_string_lossy()
            .to_string();
        full.rsplit('\\').next().map(|s| s.to_string())
    }

    pub fn list_open_windows() -> Result<Vec<OpenWindowInfo>, String> {
        let mut state = EnumState {
            self_pid: std::process::id(),
            windows: Vec::new(),
        };

        // SAFETY: `state` outlives the synchronous EnumWindows call and is only accessed
        // from the callback on this thread.
        unsafe {
            EnumWindows(
                Some(enum_window_proc),
                (&mut state as *mut EnumState) as LPARAM,
            );
        }

        Ok(state.windows)
    }

    pub fn focus_window(query: &str, hwnd_opt: Option<isize>) -> Result<OpenWindowInfo, String> {
        let windows = list_open_windows()?;

        let found = if let Some(target_hwnd) = hwnd_opt {
            windows.into_iter().find(|w| w.hwnd == target_hwnd)
        } else {
            let needle = query.trim().to_lowercase();
            if needle.is_empty() {
                return Err("focus_window requires a non-empty query or hwnd".to_string());
            }
            windows.into_iter().find(|w| {
                w.title.to_lowercase().contains(&needle)
                    || w.process_name.to_lowercase().contains(&needle)
            })
        };
        let matched = found.ok_or_else(|| format!("no open window matched '{query}'"))?;

        // SAFETY: plain Win32 calls on a window handle obtained from EnumWindows.
        unsafe {
            let hwnd = matched.hwnd as HWND;
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }

        Ok(matched)
    }

    pub fn launch_app(app_name: &str) -> Result<LaunchResult, String> {
        let safe_name = validate_app_target(app_name)?;
        let (alias_cmd, proc_hint) = resolve_app_alias(&safe_name);

        // 1. If the app is already running, focus it instead of spawning a duplicate.
        let search_key = if !proc_hint.is_empty() {
            proc_hint
        } else {
            safe_name.as_str()
        };
        if let Ok(focused) = focus_window(search_key, None) {
            return Ok(LaunchResult {
                action: "focused_existing".to_string(),
                target: safe_name,
                detail: format!("Focused existing window: {}", focused.title),
            });
        }

        // 2. Otherwise launch via Windows shell without flashing a console window.
        let launch_target = if !alias_cmd.is_empty() {
            alias_cmd
        } else {
            safe_name.as_str()
        };

        Command::new("cmd")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/C", "start", "", launch_target])
            .spawn()
            .map_err(|e| format!("failed to launch '{launch_target}': {e}"))?;

        Ok(LaunchResult {
            action: "launched".to_string(),
            target: launch_target.to_string(),
            detail: format!("Launched '{launch_target}'"),
        })
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::*;

    pub fn list_open_windows() -> Result<Vec<OpenWindowInfo>, String> {
        Ok(Vec::new())
    }

    pub fn focus_window(query: &str, _hwnd_opt: Option<isize>) -> Result<OpenWindowInfo, String> {
        Err(format!(
            "focus_window('{query}') is only supported on Windows"
        ))
    }

    pub fn launch_app(app_name: &str) -> Result<LaunchResult, String> {
        let _ = validate_app_target(app_name)?;
        Err(format!(
            "launch_app('{app_name}') is only supported on Windows"
        ))
    }
}

pub use platform::{focus_window, launch_app, list_open_windows};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_shell_injection_in_app_names() {
        assert!(validate_app_target("chrome && calc").is_err());
        assert!(validate_app_target("notepad | whoami").is_err());
        assert!(validate_app_target("--flag").is_err());
        assert!(validate_app_target("").is_err());
        assert_eq!(validate_app_target("chrome").unwrap(), "chrome");
    }

    #[test]
    fn resolves_common_aliases() {
        assert_eq!(resolve_app_alias("VS Code"), ("code", "code.exe"));
        assert_eq!(resolve_app_alias("Google Chrome"), ("chrome", "chrome.exe"));
    }
}
