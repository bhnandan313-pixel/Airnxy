use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{watch, Mutex};

pub const DEFAULT_BLOCKED_DOMAINS: &[&str] = &[
    "accounts.google.com",
    "login.microsoftonline.com",
    "appleid.apple.com",
    "paypal.com",
    "stripe.com/dashboard",
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "1password.com",
    "vault.bitwarden.com",
];

#[derive(Debug, Clone, Copy, serde::Deserialize, serde::Serialize)]
pub struct DomBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default = "default_dpr")]
    pub dpr: f32,
}

fn default_dpr() -> f32 {
    1.0
}

#[derive(Debug, Clone)]
pub struct PendingBrowserConfirmation {
    pub confirmation_id: String,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct BrowserMcpConfig {
    pub binary_path: String,
    pub auto_connect: bool,
    pub cdp_port: Option<u16>,
    pub pin_tab: bool,
    pub allowed_domains: Vec<String>,
    pub blocked_domains: Vec<String>,
    pub confirm_actions: Vec<String>,
}

use std::sync::atomic::AtomicBool;

pub fn extract_url_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port.split(']').next()?.trim_start_matches('[')
    } else {
        host_port.split(':').next()?
    };
    let normalized = host.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn host_matches_pattern(host: &str, full_lower_url: &str, pattern: &str) -> bool {
    let pat = pattern.trim().to_ascii_lowercase();
    if pat.is_empty() {
        return false;
    }
    if pat.contains('/') {
        return full_lower_url.contains(&pat);
    }
    let clean = pat.trim_start_matches("*.").trim_start_matches('.');
    host == clean || host.ends_with(&format!(".{clean}"))
}

pub fn validate_url_policy(
    url: &str,
    allowed_domains: &[String],
    blocked_domains: &[String],
) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err(format!(
            "Only http:// and https:// URLs are permitted: {trimmed}"
        ));
    }
    let host = extract_url_host(&lower)
        .ok_or_else(|| format!("Invalid or missing hostname in URL: {trimmed}"))?;
    if let Some(blocked) = blocked_domains
        .iter()
        .find(|pat| host_matches_pattern(&host, &lower, pat))
    {
        return Err(format!(
            "Navigation to restricted sensitive domain ('{blocked}') is blocked by Airnxy policy."
        ));
    }
    if !allowed_domains.is_empty()
        && !allowed_domains
            .iter()
            .any(|pat| host_matches_pattern(&host, &lower, pat))
    {
        return Err(format!(
            "Domain '{host}' is not in the configured Airnxy allowed_domains list."
        ));
    }
    Ok(())
}

pub fn normalize_element_ref(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c| c == '[' || c == ']');
    let stripped = trimmed.strip_prefix("ref=").unwrap_or(trimmed);
    if stripped.starts_with('@') {
        stripped.to_string()
    } else if stripped.starts_with('e')
        && stripped.len() > 1
        && stripped[1..].chars().all(|c| c.is_ascii_digit())
    {
        format!("@{stripped}")
    } else {
        stripped.to_string()
    }
}

pub fn extract_refs_from_snapshot(snapshot_text: &str) -> HashSet<String> {
    let mut refs = HashSet::new();
    let mut i = 0;
    let bytes = snapshot_text.as_bytes();
    while i < bytes.len() {
        if snapshot_text[i..].starts_with("[ref=e") {
            let start = i + 5;
            let mut end = start + 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start + 1 {
                refs.insert(format!("@{}", &snapshot_text[start..end]));
            }
            i = end;
            continue;
        }
        if snapshot_text[i..].starts_with("@e") {
            let start = i;
            let mut end = start + 2;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start + 2 {
                refs.insert(snapshot_text[start..end].to_string());
            }
            i = end;
            continue;
        }
        i += 1;
    }
    refs
}

pub fn sanitize_error_for_llm(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(400));
    for token in raw.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        let looks_secret = lower.starts_with("bearer")
            || lower.contains("password=")
            || lower.contains("token=")
            || lower.contains("secret=")
            || lower.contains("cookie=")
            || token.len() > 64;
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(if looks_secret { "[REDACTED]" } else { token });
        if out.len() >= 360 {
            out.push_str("...");
            break;
        }
    }
    if out.is_empty() {
        "Unknown browser error".to_string()
    } else {
        out
    }
}

pub fn parse_mcp_result(result: &Value) -> Result<String, String> {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|s| !s.trim().is_empty())
        .or_else(|| result.get("structuredContent").map(ToString::to_string))
        .unwrap_or_else(|| result.to_string());
    if is_error {
        return Err(extract_nested_error_message(&text).unwrap_or(text));
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(text.trim()) {
        if parsed.get("success").and_then(Value::as_bool) == Some(false) {
            let err_msg = parsed
                .get("error")
                .and_then(Value::as_str)
                .or_else(|| parsed.get("message").and_then(Value::as_str))
                .unwrap_or("Browser command reported success=false");
            return Err(err_msg.to_string());
        }
        if let Some(data_str) = parsed.get("data").and_then(Value::as_str) {
            return Ok(data_str.to_string());
        }
    }
    Ok(text)
}

fn extract_nested_error_message(text: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(text.trim()).ok()?;
    parsed
        .get("error")
        .and_then(Value::as_str)
        .or_else(|| parsed.get("message").and_then(Value::as_str))
        .map(ToString::to_string)
}

impl Default for BrowserMcpConfig {
    fn default() -> Self {
        Self {
            binary_path: std::env::var("AIRNXY_AGENT_BROWSER_BINARY")
                .unwrap_or_else(|_| "agent-browser".to_string()),
            auto_connect: true,
            cdp_port: None,
            pin_tab: true,
            allowed_domains: std::env::var("AIRNXY_AGENT_BROWSER_ALLOWED_DOMAINS")
                .or_else(|_| std::env::var("AGENT_BROWSER_ALLOWED_DOMAINS"))
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|domain| !domain.is_empty())
                .map(str::to_string)
                .collect(),
            blocked_domains: DEFAULT_BLOCKED_DOMAINS
                .iter()
                .map(|domain| (*domain).to_string())
                .collect(),
            confirm_actions: std::env::var("AIRNXY_AGENT_BROWSER_CONFIRM_ACTIONS")
                .ok()
                .map(|value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|action| !action.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .filter(|actions: &Vec<String>| !actions.is_empty())
                .unwrap_or_else(|| vec!["submit".into(), "delete".into(), "pay".into()]),
        }
    }
}

pub async fn is_cdp_ready(port: Option<u16>) -> bool {
    let target_port = port.unwrap_or(9222);
    if tokio::time::timeout(
        Duration::from_millis(250),
        TcpStream::connect(("127.0.0.1", target_port)),
    )
    .await
    .is_ok_and(|result| result.is_ok())
    {
        return true;
    }

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let candidates = [
            r"Google\Chrome\User Data\DevToolsActivePort",
            r"Microsoft\Edge\User Data\DevToolsActivePort",
            r"BraveSoftware\Brave-Browser\User Data\DevToolsActivePort",
        ];
        return candidates
            .iter()
            .any(|relative| PathBuf::from(&local_app_data).join(relative).exists());
    }

    false
}

pub fn project_dom_rect_to_overlay(
    viewport: [i32; 4],
    dom: DomBox,
    monitor_origin: (i32, i32),
    monitor_size: (u32, u32),
) -> Option<(f32, f32)> {
    let dpr = if dom.dpr.is_finite() && dom.dpr > 0.0 {
        dom.dpr
    } else {
        1.0
    };
    let physical_x = viewport[0] as f32 + (dom.x + dom.width * 0.5) * dpr;
    let physical_y = viewport[1] as f32 + (dom.y + dom.height * 0.5) * dpr;

    if physical_x < viewport[0] as f32
        || physical_x > viewport[2] as f32
        || physical_y < viewport[1] as f32
        || physical_y > viewport[3] as f32
    {
        return None;
    }

    let normalized_x = ((physical_x - monitor_origin.0 as f32) / monitor_size.0.max(1) as f32
        * 1000.0)
        .clamp(0.0, 1000.0);
    let normalized_y = ((physical_y - monitor_origin.1 as f32) / monitor_size.1.max(1) as f32
        * 1000.0)
        .clamp(0.0, 1000.0);
    Some((normalized_x, normalized_y))
}

pub fn is_tab_gone_error(error: &str) -> bool {
    let lower = error.to_lowercase();
    lower.contains("tab_gone")
        || lower.contains("target closed")
        || lower.contains("no target with given id")
        || lower.contains("session closed")
}

pub fn extract_pending_confirmation(result: &Value) -> Option<PendingBrowserConfirmation> {
    if result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let text_json = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text").and_then(Value::as_str))
        .and_then(|text| serde_json::from_str::<Value>(text).ok());
    let structured = result
        .get("structuredContent")
        .and_then(|value| value.get("response"))
        .and_then(|value| value.get("data"))
        .or_else(|| result.get("structuredContent"))
        .or(text_json.as_ref())
        .unwrap_or(result);

    let confirmation_id = structured
        .get("confirmation_id")
        .or_else(|| structured.get("confirmationId"))
        .or_else(|| {
            structured
                .get("pending_confirmation")
                .and_then(|p| p.get("id"))
        })
        .and_then(Value::as_str)?;
    let summary = structured
        .get("action")
        .or_else(|| structured.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("Confirm sensitive browser action")
        .to_string();
    Some(PendingBrowserConfirmation {
        confirmation_id: confirmation_id.to_string(),
        summary,
    })
}

struct McpProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    tool_schemas: Value,
    attached_cdp: bool,
}

/// Manages a single `agent-browser mcp` stdio sidecar for `copilot-brain`.
pub struct BrowserMcpClient {
    config: BrowserMcpConfig,
    proc: Mutex<Option<McpProcess>>,
    next_id: AtomicU64,
    shutdown_tx: watch::Sender<bool>,
    attached_cdp: AtomicBool,
}

impl Default for BrowserMcpClient {
    fn default() -> Self {
        Self::new(BrowserMcpConfig::default())
    }
}

impl BrowserMcpClient {
    pub fn new(config: BrowserMcpConfig) -> Self {
        let (shutdown_tx, _) = watch::channel(false);
        Self {
            config,
            proc: Mutex::new(None),
            next_id: AtomicU64::new(1),
            shutdown_tx,
            attached_cdp: AtomicBool::new(false),
        }
    }

    pub fn cdp_port(&self) -> Option<u16> {
        self.config.cdp_port
    }

    pub fn resolve_mcp_tool_name(schemas: &Value, candidates: &[&str]) -> Option<String> {
        let tools = schemas.get("tools")?.as_array()?;
        candidates.iter().find_map(|candidate| {
            tools
                .iter()
                .any(|tool| tool.get("name").and_then(Value::as_str) == Some(*candidate))
                .then(|| (*candidate).to_string())
        })
    }

    pub fn blocked_domains(&self) -> &[String] {
        &self.config.blocked_domains
    }

    async fn resolve_started_tool(
        &self,
        candidates: &[&str],
        fallback: &str,
    ) -> Result<String, String> {
        self.ensure_started().await?;
        let guard = self.proc.lock().await;
        let process = guard
            .as_ref()
            .ok_or_else(|| "Browser MCP sidecar is not running".to_string())?;
        Ok(
            Self::resolve_mcp_tool_name(&process.tool_schemas, candidates)
                .unwrap_or_else(|| fallback.to_string()),
        )
    }

    pub async fn session_status(&self) -> Value {
        let guard = self.proc.lock().await;
        let connected = guard.is_some();
        let mode = if !connected {
            "stopped"
        } else if guard.as_ref().is_some_and(|process| process.attached_cdp) {
            "cdp_attached"
        } else {
            "managed_browser"
        };
        json!({
            "connected": connected,
            "mode": mode,
            "pin_tab": self.config.pin_tab
        })
    }

    pub async fn is_ready(&self) -> bool {
        is_cdp_ready(self.config.cdp_port).await
    }

    pub async fn ensure_started(&self) -> Result<(), String> {
        let mut guard = self.proc.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let attach_cdp = if let Some(port) = self.config.cdp_port {
            is_cdp_ready(Some(port)).await
        } else if self.config.auto_connect {
            is_cdp_ready(None).await
        } else {
            false
        };
        self.attached_cdp.store(attach_cdp, Ordering::SeqCst);
        self.shutdown_tx.send_replace(false);
        let mut shutdown_rx = self.shutdown_tx.subscribe();

        #[cfg(windows)]
        let mut cmd = {
            let mut command = Command::new("cmd.exe");
            command
                .args(["/D", "/C"])
                .arg(&self.config.binary_path)
                .args(["mcp", "--tools", "core,state,debug"]);
            command
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut command = Command::new(&self.config.binary_path);
            command.args(["mcp", "--tools", "core,state,debug"]);
            command
        };

        if attach_cdp {
            if let Some(port) = self.config.cdp_port {
                cmd.args(["--cdp", &port.to_string()]);
            } else {
                cmd.arg("--auto-connect");
            }
            if self.config.pin_tab {
                cmd.arg("--pin-tab");
            }
        } else if !self.config.allowed_domains.is_empty() {
            cmd.args(["--allowed-domains", &self.config.allowed_domains.join(",")]);
        }
        if !self.config.confirm_actions.is_empty() {
            cmd.args(["--confirm-actions", &self.config.confirm_actions.join(",")]);
        }
        cmd.arg("--content-boundaries")
            .args(["--max-output", "50000"]);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("Failed to spawn `agent-browser mcp`: {error}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to capture MCP stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture MCP stdout".to_string())?;
        let mut process = McpProcess {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            tool_schemas: Value::Null,
            attached_cdp: attach_cdp,
        };

        let init_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        send_rpc(
            &mut process,
            &json!({
                "jsonrpc": "2.0",
                "id": init_id,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "airnxy-copilot-brain", "version": "0.1.0" }
                }
            }),
        )
        .await?;
        read_rpc_response_timeout(
            &mut process,
            init_id,
            Duration::from_secs(10),
            &mut shutdown_rx,
        )
        .await?;
        send_rpc(
            &mut process,
            &json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
        )
        .await?;
        process.tool_schemas =
            list_tool_schemas(&mut process, &self.next_id, &mut shutdown_rx).await?;

        *guard = Some(process);
        Ok(())
    }

    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<Value, String> {
        self.validate_args(name, &arguments)?;
        self.ensure_started().await?;
        let mut guard = self.proc.lock().await;
        let process = guard
            .as_mut()
            .ok_or_else(|| "Browser MCP sidecar is not running".to_string())?;
        if !has_tool(&process.tool_schemas, name) {
            return Err(format!(
                "The installed `agent-browser mcp` does not expose tool `{name}`. Inspect `list_tools()` for this version's supported tools."
            ));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let arguments = normalize_arguments(&process.tool_schemas, name, arguments);
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        });

        if let Err(error) = send_rpc(process, &request).await {
            *guard = None;
            return Err(error);
        }
        let mut shutdown_rx = self.shutdown_tx.subscribe();
        let timeout_secs = if name == "agent_browser_snapshot" {
            22
        } else {
            25
        };
        match read_rpc_response_timeout(
            process,
            id,
            Duration::from_secs(timeout_secs),
            &mut shutdown_rx,
        )
        .await
        {
            Ok(response) => Ok(response),
            Err(error) => {
                *guard = None;
                Err(error)
            }
        }
    }

    fn validate_args(&self, tool: &str, arguments: &Value) -> Result<(), String> {
        if let Some(url) = arguments.get("url").and_then(Value::as_str) {
            validate_url_policy(
                url,
                &self.config.allowed_domains,
                &self.config.blocked_domains,
            )
            .map_err(|error| format!("Blocked navigation in {tool}: {error}"))?;
        }

        for key in ["selector", "ref", "profile", "name"] {
            if let Some(value) = arguments.get(key).and_then(Value::as_str) {
                if value.trim_start().starts_with("--") {
                    return Err(format!("Blocked CLI flag injection in '{key}' argument"));
                }
            }
        }
        Ok(())
    }

    pub async fn list_tools(&self) -> Result<Value, String> {
        self.ensure_started().await?;
        let guard = self.proc.lock().await;
        guard
            .as_ref()
            .map(|process| process.tool_schemas.clone())
            .ok_or_else(|| "Browser MCP sidecar is not running".to_string())
    }

    pub async fn open(&self, url: &str) -> Result<Value, String> {
        let tool = self
            .resolve_started_tool(
                &[
                    "agent_browser_open",
                    "browser_open",
                    "browser_navigate",
                    "navigate",
                ],
                "agent_browser_open",
            )
            .await?;
        self.call_tool(&tool, json!({ "url": url })).await
    }

    pub async fn snapshot_interactive(&self, delta: bool) -> Result<Value, String> {
        let tool = self
            .resolve_started_tool(
                &["agent_browser_snapshot", "snapshot", "browser_snapshot"],
                "agent_browser_snapshot",
            )
            .await?;
        self.call_tool(&tool, json!({ "interactive": true, "delta": delta }))
            .await
    }

    pub async fn click_ref(&self, element_ref: &str) -> Result<Value, String> {
        let tool = self
            .resolve_started_tool(
                &["agent_browser_click", "browser_click", "click"],
                "agent_browser_click",
            )
            .await?;
        self.call_tool(&tool, json!({ "selector": element_ref }))
            .await
    }

    pub async fn fill_ref(&self, element_ref: &str, value: &str) -> Result<Value, String> {
        let tool = self
            .resolve_started_tool(
                &["agent_browser_fill", "browser_fill", "fill"],
                "agent_browser_fill",
            )
            .await?;
        self.call_tool(&tool, json!({ "selector": element_ref, "value": value }))
            .await
    }

    pub async fn box_ref(&self, element_ref: &str) -> Result<Value, String> {
        self.call_tool("agent_browser_get_box", json!({ "selector": element_ref }))
            .await
    }

    pub async fn get_element_box(&self, element_ref: &str) -> Option<DomBox> {
        let response = self.box_ref(element_ref).await.ok()?;
        let structured = response
            .get("structuredContent")
            .and_then(|value| value.get("response"))
            .and_then(|value| value.get("data"))
            .or_else(|| response.get("structuredContent"))
            .unwrap_or(&response);
        if let Ok(dom_box) = serde_json::from_value::<DomBox>(structured.clone()) {
            return Some(dom_box);
        }
        let text = response
            .get("content")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("text"))
            .and_then(Value::as_str)?;
        serde_json::from_str::<DomBox>(text).ok()
    }

    pub async fn device_pixel_ratio(&self) -> Result<Value, String> {
        self.call_tool(
            "agent_browser_eval",
            json!({ "expression": "window.devicePixelRatio" }),
        )
        .await
    }

    pub async fn confirm_pending(
        &self,
        confirmation_id: &str,
        allow: bool,
    ) -> Result<Value, String> {
        let candidates = if allow {
            &["agent_browser_confirm", "browser_confirm", "confirm"][..]
        } else {
            &["agent_browser_deny", "browser_deny", "deny"][..]
        };
        let fallback = candidates[0];
        let tool = self.resolve_started_tool(candidates, fallback).await?;
        self.call_tool(&tool, json!({ "id": confirmation_id }))
            .await
    }

    pub async fn auth_login(&self, profile_name: &str) -> Result<Value, String> {
        let tool = self
            .resolve_started_tool(
                &[
                    "agent_browser_auth_login",
                    "browser_auth_login",
                    "auth_login",
                ],
                "agent_browser_auth_login",
            )
            .await?;
        self.call_tool(&tool, json!({ "name": profile_name, "noNavigate": true }))
            .await
    }

    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        self.attached_cdp.store(false, Ordering::SeqCst);
        let mut guard = self.proc.lock().await;
        if let Some(mut process) = guard.take() {
            let _ = process.child.kill().await;
        }
    }
}

fn has_tool(schemas: &Value, name: &str) -> bool {
    schemas
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
        })
}

fn normalize_arguments(schemas: &Value, name: &str, arguments: Value) -> Value {
    let properties = schemas
        .get("tools")
        .and_then(Value::as_array)
        .and_then(|tools| {
            tools
                .iter()
                .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
        })
        .and_then(|tool| tool.get("inputSchema"))
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object);
    let Some(properties) = properties else {
        return arguments;
    };
    let Some(input) = arguments.as_object() else {
        return arguments;
    };

    let aliases: &[(&str, &[&str])] = &[
        ("selector", &["selector", "ref", "element"]),
        ("value", &["value", "text"]),
        ("expression", &["expression", "code", "script"]),
        ("noNavigate", &["noNavigate", "no_navigate"]),
        ("id", &["id", "confirmationId", "confirmation_id"]),
        ("name", &["name", "profile", "profile_name"]),
    ];
    let mut normalized = serde_json::Map::new();
    for (key, value) in input {
        let target = aliases
            .iter()
            .find(|(canonical, _)| *canonical == key)
            .and_then(|(_, candidates)| {
                candidates
                    .iter()
                    .find(|candidate| properties.contains_key(**candidate))
            })
            .copied()
            .unwrap_or(key.as_str());
        normalized.insert(target.to_string(), value.clone());
    }
    Value::Object(normalized)
}

async fn list_tool_schemas(
    process: &mut McpProcess,
    next_id: &AtomicU64,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> Result<Value, String> {
    let mut schemas = Value::Null;
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let id = next_id.fetch_add(1, Ordering::SeqCst);
        let mut params = serde_json::Map::new();
        if let Some(cursor_value) = cursor.as_ref() {
            params.insert("cursor".to_string(), Value::String(cursor_value.clone()));
        }
        send_rpc(
            process,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/list",
                "params": params
            }),
        )
        .await?;
        let page =
            read_rpc_response_timeout(process, id, Duration::from_secs(10), shutdown_rx).await?;
        let page_tools = page
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                "`agent-browser mcp` returned an invalid tools/list response".to_string()
            })?
            .clone();
        let mut all_tools = schemas
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        all_tools.extend(page_tools);
        let next_cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        schemas = json!({ "tools": all_tools });
        if let Some(next) = next_cursor.as_ref() {
            if !cursors.insert(next.clone()) {
                return Err(
                    "`agent-browser mcp` repeated a tools/list pagination cursor".to_string(),
                );
            }
            cursor = Some(next.clone());
        } else {
            break;
        }
    }
    Ok(schemas)
}

async fn send_rpc(process: &mut McpProcess, payload: &Value) -> Result<(), String> {
    let mut line =
        serde_json::to_string(payload).map_err(|error| format!("JSON encode error: {error}"))?;
    line.push('\n');
    process
        .stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|error| format!("MCP stdin write error: {error}"))?;
    process
        .stdin
        .flush()
        .await
        .map_err(|error| format!("MCP stdin flush error: {error}"))
}

async fn read_rpc_response(process: &mut McpProcess, expected_id: u64) -> Result<Value, String> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = process
            .stdout
            .read_line(&mut line)
            .await
            .map_err(|error| format!("MCP stdout read error: {error}"))?;
        if bytes == 0 {
            return Err("`agent-browser mcp` exited unexpectedly".to_string());
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let message: Value = serde_json::from_str(trimmed)
            .map_err(|error| format!("Invalid JSON from `agent-browser mcp`: {error}"))?;
        if message.get("id").and_then(Value::as_u64) != Some(expected_id) {
            continue;
        }
        if let Some(error) = message.get("error") {
            return Err(format!("MCP JSON-RPC error: {error}"));
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
    }
}

async fn read_rpc_response_timeout(
    process: &mut McpProcess,
    expected_id: u64,
    duration: Duration,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> Result<Value, String> {
    if *shutdown_rx.borrow() {
        return Err("Browser MCP request stopped by the application kill switch.".to_string());
    }
    tokio::select! {
        result = tokio::time::timeout(duration, read_rpc_response(process, expected_id)) => {
            result.map_err(|_| "Timed out waiting for `agent-browser mcp` response".to_string())?
        }
        _ = shutdown_rx.changed() => {
            Err("Browser MCP request stopped by the application kill switch.".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        extract_pending_confirmation, extract_refs_from_snapshot, has_tool, normalize_arguments,
        parse_mcp_result, sanitize_error_for_llm, validate_url_policy, BrowserMcpClient,
    };
    use serde_json::json;

    #[test]
    fn validates_discovered_tools_and_adapts_argument_names() {
        let schemas = json!({
            "tools": [{
                "name": "agent_browser_fill",
                "inputSchema": {
                    "properties": {
                        "ref": { "type": "string" },
                        "text": { "type": "string" }
                    }
                }
            }]
        });

        assert!(has_tool(&schemas, "agent_browser_fill"));
        assert!(!has_tool(&schemas, "agent_browser_open"));
        assert_eq!(
            normalize_arguments(
                &schemas,
                "agent_browser_fill",
                json!({ "selector": "@e1", "value": "query" })
            ),
            json!({ "ref": "@e1", "text": "query" })
        );
    }

    #[test]
    fn resolves_alternative_discovered_mcp_tool_names() {
        let schemas = json!({
            "tools": [
                {"name": "browser_navigate"},
                {"name": "browser_click"},
                {"name": "snapshot"}
            ]
        });
        assert_eq!(
            BrowserMcpClient::resolve_mcp_tool_name(
                &schemas,
                &[
                    "agent_browser_open",
                    "browser_open",
                    "browser_navigate",
                    "navigate"
                ],
            ),
            Some("browser_navigate".to_string())
        );
        assert_eq!(
            BrowserMcpClient::resolve_mcp_tool_name(
                &schemas,
                &["agent_browser_click", "browser_click", "click"],
            ),
            Some("browser_click".to_string())
        );
    }

    #[test]
    fn parses_real_mcp_envelopes() {
        assert_eq!(
            parse_mcp_result(&json!({
                "content": [{"type": "text", "text": "Clicked @e1"}],
                "isError": false
            }))
            .unwrap(),
            "Clicked @e1"
        );
        assert_eq!(
            parse_mcp_result(&json!({
                "content": [{"type": "text", "text": "Unknown ref: e999"}],
                "isError": true
            }))
            .unwrap_err(),
            "Unknown ref: e999"
        );
        assert_eq!(
            parse_mcp_result(&json!({
                "content": [{"type": "text", "text": "{\"success\":false,\"error\":\"Navigation blocked\"}"}],
                "isError": false
            }))
            .unwrap_err(),
            "Navigation blocked"
        );
    }

    #[test]
    fn extracts_confirmation_and_snapshot_refs() {
        let result = json!({
            "content": [{"type": "text", "text": "{\"status\":\"confirmation_required\",\"confirmation_id\":\"conf_42\",\"action\":\"Click Delete\"}"}],
            "isError": false
        });
        assert_eq!(
            extract_pending_confirmation(&result)
                .unwrap()
                .confirmation_id,
            "conf_42"
        );
        let refs = extract_refs_from_snapshot(
            "- link \"Learn more\" [ref=e1]\n- button \"Submit\" [ref=e2]",
        );
        assert_eq!(refs.len(), 2);
        assert!(refs.contains("@e1"));
        assert!(refs.contains("@e2"));
    }

    #[test]
    fn applies_url_and_error_policy() {
        assert!(validate_url_policy("https://example.com", &[], &["paypal.com".into()]).is_ok());
        assert!(
            validate_url_policy("https://paypal.com/pay", &[], &["paypal.com".into()]).is_err()
        );
        assert!(validate_url_policy("https://evil.com", &["example.com".into()], &[]).is_err());
        assert!(
            validate_url_policy("https://docs.example.com", &["example.com".into()], &[]).is_ok()
        );
        let sanitized = sanitize_error_for_llm(
            "Login failed token=abc123 password=secret because the profile was missing",
        );
        assert!(sanitized.contains("[REDACTED]"));
        assert!(sanitized.contains("profile"));
    }

    #[tokio::test]
    #[ignore = "Requires live agent-browser binary & internet"]
    async fn live_example_com_smoke_test() {
        let client = BrowserMcpClient::default();
        client.open("https://example.com").await.unwrap();
        let snapshot =
            parse_mcp_result(&client.snapshot_interactive(false).await.unwrap()).unwrap();
        assert!(extract_refs_from_snapshot(&snapshot).contains("@e1"));
        assert!(parse_mcp_result(
            &json!({"content":[{"type":"text","text":"Unknown ref: e999"}],"isError":true})
        )
        .is_err());
        let click = client.click_ref("@e1").await;
        assert!(click.is_ok());
        client.shutdown().await;
    }
}
