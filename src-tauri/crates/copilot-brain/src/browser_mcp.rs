use crate::safeguards::{rejects_cli_flag_smuggling, validate_url_policy};
use os_engine::KillSwitch;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::net::{SocketAddr, TcpStream};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::{sleep, timeout};

const MCP_REQUEST_TIMEOUT_SECS: u64 = 25;
const STDERR_RING_CAPACITY: usize = 40;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserMcpConfig {
    pub binary_path: String,
    pub cdp_port: u16,
    pub allowed_domains: Vec<String>,
    pub confirm_actions: Vec<String>,
    pub headed: bool,
}

impl Default for BrowserMcpConfig {
    fn default() -> Self {
        let binary_path = std::env::var("AIRNXY_AGENT_BROWSER_BIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "agent-browser".to_string());
        let cdp_port = std::env::var("AIRNXY_CDP_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(9222);
        let allowed_domains = std::env::var("AIRNXY_ALLOWED_DOMAINS")
            .ok()
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        Self {
            binary_path,
            cdp_port,
            allowed_domains,
            confirm_actions: vec!["submit".into(), "delete".into(), "pay".into()],
            headed: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingConfirmation {
    pub confirmation_id: String,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct ElementBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub dpr: Option<f32>,
}

struct SidecarProcess {
    child: Child,
    #[cfg(windows)]
    pid: Option<u32>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    available_tools: HashSet<String>,
}

pub struct BrowserMcpClient {
    config: BrowserMcpConfig,
    process: AsyncMutex<Option<SidecarProcess>>,
    next_id: AtomicU64,
    stderr_log: Arc<StdMutex<VecDeque<String>>>,
    valid_refs: StdMutex<HashSet<String>>,
    last_snapshot: StdMutex<Option<String>>,
}

impl BrowserMcpClient {
    pub fn new(config: BrowserMcpConfig) -> Self {
        Self {
            config,
            process: AsyncMutex::new(None),
            next_id: AtomicU64::new(1),
            stderr_log: Arc::new(StdMutex::new(VecDeque::with_capacity(STDERR_RING_CAPACITY))),
            valid_refs: StdMutex::new(HashSet::new()),
            last_snapshot: StdMutex::new(None),
        }
    }

    pub fn from_env() -> Self {
        Self::new(BrowserMcpConfig::default())
    }

    pub fn allowed_domains(&self) -> &[String] {
        &self.config.allowed_domains
    }

    pub fn active_ref_count(&self) -> usize {
        self.valid_refs.lock().map(|r| r.len()).unwrap_or(0)
    }

    pub fn validate_known_ref(&self, raw_ref: &str) -> Result<String, String> {
        rejects_cli_flag_smuggling(raw_ref)?;
        let normalized = normalize_ref(raw_ref);
        if normalized.is_empty() {
            return Err("Element ref cannot be empty".to_string());
        }
        if let Ok(guard) = self.valid_refs.lock() {
            if !guard.is_empty() && !guard.contains(&normalized) {
                return Err(format!(
                    "Ref '@{normalized}' is not in the current browser snapshot ({} active refs). Call `browser_snapshot` first to get fresh refs.",
                    guard.len()
                ));
            }
        }
        Ok(normalized)
    }

    pub fn record_snapshot(&self, snapshot_text: &str) -> usize {
        let refs = extract_refs_from_snapshot(snapshot_text);
        let count = refs.len();
        if let Ok(mut guard) = self.valid_refs.lock() {
            *guard = refs;
        }
        if let Ok(mut snap) = self.last_snapshot.lock() {
            *snap = Some(snapshot_text.to_string());
        }
        count
    }

    pub fn recent_stderr(&self) -> String {
        self.stderr_log
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>().join(" | "))
            .unwrap_or_default()
    }

    /// Checks via actual TCP connect whether a live Chromium CDP port is listening.
    pub fn is_cdp_live(&self) -> bool {
        let addr: SocketAddr = ([127, 0, 0, 1], self.config.cdp_port).into();
        TcpStream::connect_timeout(&addr, Duration::from_millis(180)).is_ok()
    }

    pub async fn ensure_started(&self) -> Result<(), String> {
        let mut guard = self.process.lock().await;
        if let Some(proc) = guard.as_mut() {
            if proc.child.try_wait().ok().flatten().is_none() {
                return Ok(());
            }
            *guard = None;
        }

        let mut args: Vec<String> = vec!["mcp".to_string()];
        if self.is_cdp_live() {
            args.push("--cdp".to_string());
            args.push(self.config.cdp_port.to_string());
        } else if self.config.headed {
            args.push("--headed".to_string());
        }

        if !self.config.allowed_domains.is_empty() {
            args.push("--allowed-domains".to_string());
            args.push(self.config.allowed_domains.join(","));
        }
        if !self.config.confirm_actions.is_empty() {
            args.push("--confirm-actions".to_string());
            args.push(self.config.confirm_actions.join(","));
        }

        let mut cmd = build_sidecar_command(&self.config.binary_path, &args);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "Failed to launch Vercel Labs agent-browser (`{}`). Install with `npm i -g agent-browser && agent-browser install`: {e}",
                self.config.binary_path
            )
        })?;

        #[cfg(windows)]
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "agent-browser stdin unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "agent-browser stdout unavailable".to_string())?;

        if let Some(stderr) = child.stderr.take() {
            let log = Arc::clone(&self.stderr_log);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(mut q) = log.lock() {
                        if q.len() >= STDERR_RING_CAPACITY {
                            q.pop_front();
                        }
                        q.push_back(sanitize_error_for_llm(trimmed));
                    }
                }
            });
        }

        let mut proc = SidecarProcess {
            child,
            #[cfg(windows)]
            pid,
            stdin,
            stdout: BufReader::new(stdout),
            available_tools: HashSet::new(),
        };

        let _ = send_rpc_on_proc(
            &mut proc,
            &self.next_id,
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "airnxy", "version": "0.2.0" }
            }),
            &self.stderr_log,
        )
        .await?;

        let _ = write_notification(&mut proc.stdin, "notifications/initialized", json!({})).await;

        if let Ok(tools_resp) = send_rpc_on_proc(
            &mut proc,
            &self.next_id,
            "tools/list",
            json!({}),
            &self.stderr_log,
        )
        .await
        {
            if let Some(arr) = tools_resp.get("tools").and_then(Value::as_array) {
                for t in arr {
                    if let Some(name) = t.get("name").and_then(Value::as_str) {
                        proc.available_tools.insert(name.to_string());
                    }
                }
            }
        }

        *guard = Some(proc);
        Ok(())
    }

    pub async fn call_tool_cancellable(
        &self,
        candidates: &[&str],
        arguments: Value,
        killswitch: &Arc<KillSwitch>,
    ) -> Result<Value, String> {
        let res = {
            let fut = self.call_tool(candidates, arguments);
            tokio::pin!(fut);

            loop {
                tokio::select! {
                    out = &mut fut => break out,
                    _ = sleep(Duration::from_millis(80)) => {
                        if killswitch.is_aborted() {
                            break Err("__ABORTED__".to_string());
                        }
                    }
                }
            }
        };

        match res {
            Ok(val) => Ok(val),
            Err(err) if err == "__ABORTED__" => {
                // Tear down wedged/mid-flight sidecar cleanly so stdio never desynchronizes.
                self.shutdown().await;
                Err("Browser action aborted by kill switch".to_string())
            }
            Err(err) => {
                if err.contains("Timed out") || err.contains("closed unexpectedly") {
                    self.shutdown().await;
                }
                Err(sanitize_error_for_llm(&err))
            }
        }
    }

    pub async fn call_tool(&self, candidates: &[&str], arguments: Value) -> Result<Value, String> {
        self.ensure_started().await?;
        let mut guard = self.process.lock().await;
        let proc = guard
            .as_mut()
            .ok_or_else(|| "agent-browser sidecar is not running".to_string())?;

        let resolved_name = candidates
            .iter()
            .find(|&&name| proc.available_tools.contains(name))
            .copied()
            .unwrap_or_else(|| candidates[0]);

        send_rpc_on_proc(
            proc,
            &self.next_id,
            "tools/call",
            json!({
                "name": resolved_name,
                "arguments": arguments
            }),
            &self.stderr_log,
        )
        .await
    }

    pub async fn open_url(&self, url: &str, ks: &Arc<KillSwitch>) -> Result<String, String> {
        let clean_url = validate_url_policy(url, &self.config.allowed_domains)?;
        let res = self
            .call_tool_cancellable(
                &["browser_open", "agent_browser_open", "open"],
                json!({ "url": clean_url }),
                ks,
            )
            .await?;
        let text = extract_mcp_text(&res)?;
        let snap = self.snapshot(true, ks).await.unwrap_or(text);
        Ok(snap)
    }

    pub async fn snapshot(
        &self,
        interactive: bool,
        ks: &Arc<KillSwitch>,
    ) -> Result<String, String> {
        let res = self
            .call_tool_cancellable(
                &["browser_snapshot", "agent_browser_snapshot", "snapshot"],
                json!({ "interactive": interactive }),
                ks,
            )
            .await;

        match res {
            Ok(val) => {
                let text = extract_mcp_text(&val)?;
                self.record_snapshot(&text);
                Ok(text)
            }
            Err(err) if is_tab_gone_error(&err) => {
                // Auto-recover when the active tab closed beneath the sidecar.
                let _ = self.tabs("list", None, ks).await;
                let retry = self
                    .call_tool_cancellable(
                        &["browser_snapshot", "agent_browser_snapshot", "snapshot"],
                        json!({ "interactive": interactive }),
                        ks,
                    )
                    .await?;
                let text = extract_mcp_text(&retry)?;
                self.record_snapshot(&text);
                Ok(text)
            }
            Err(err) => Err(err),
        }
    }

    pub async fn click_ref(&self, ref_id: &str, ks: &Arc<KillSwitch>) -> Result<String, String> {
        let normalized = self.validate_known_ref(ref_id)?;
        let res = self
            .call_tool_cancellable(
                &["browser_click", "agent_browser_click", "click"],
                json!({ "ref": normalized, "selector": format!("@{normalized}") }),
                ks,
            )
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn fill_ref(
        &self,
        ref_id: &str,
        value: &str,
        ks: &Arc<KillSwitch>,
    ) -> Result<String, String> {
        let normalized = self.validate_known_ref(ref_id)?;
        let res = self
            .call_tool_cancellable(
                &["browser_fill", "agent_browser_fill", "fill"],
                json!({
                    "ref": normalized,
                    "selector": format!("@{normalized}"),
                    "value": value,
                    "text": value
                }),
                ks,
            )
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn press_key(&self, key: &str, ks: &Arc<KillSwitch>) -> Result<String, String> {
        rejects_cli_flag_smuggling(key)?;
        let res = self
            .call_tool_cancellable(
                &["browser_press", "agent_browser_press", "press"],
                json!({ "key": key }),
                ks,
            )
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn scroll(
        &self,
        direction: &str,
        pixels: i32,
        ks: &Arc<KillSwitch>,
    ) -> Result<String, String> {
        rejects_cli_flag_smuggling(direction)?;
        let res = self
            .call_tool_cancellable(
                &["browser_scroll", "agent_browser_scroll", "scroll"],
                json!({ "direction": direction, "pixels": pixels }),
                ks,
            )
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn tabs(
        &self,
        action: &str,
        target: Option<&str>,
        ks: &Arc<KillSwitch>,
    ) -> Result<String, String> {
        rejects_cli_flag_smuggling(action)?;
        let mut args = json!({ "action": action });
        if let Some(t) = target {
            rejects_cli_flag_smuggling(t)?;
            if action.eq_ignore_ascii_case("new") && !t.trim().is_empty() {
                validate_url_policy(t, &self.config.allowed_domains)?;
            }
            args["target"] = Value::String(t.to_string());
            args["url"] = Value::String(t.to_string());
        }
        let res = self
            .call_tool_cancellable(&["browser_tabs", "agent_browser_tab", "tab"], args, ks)
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn back(&self, ks: &Arc<KillSwitch>) -> Result<String, String> {
        let res = self
            .call_tool_cancellable(
                &["browser_back", "agent_browser_back", "back"],
                json!({}),
                ks,
            )
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn confirm_pending(
        &self,
        confirmation_id: &str,
        approve: bool,
        ks: &Arc<KillSwitch>,
    ) -> Result<String, String> {
        rejects_cli_flag_smuggling(confirmation_id)?;
        let candidates: &[&str] = if approve {
            &["browser_confirm", "agent_browser_confirm", "confirm"]
        } else {
            &["browser_deny", "agent_browser_deny", "deny"]
        };
        let res = self
            .call_tool_cancellable(
                candidates,
                json!({ "confirmation_id": confirmation_id, "id": confirmation_id }),
                ks,
            )
            .await?;
        extract_mcp_text(&res)
    }

    pub async fn get_box(&self, ref_id: &str, ks: &Arc<KillSwitch>) -> Option<ElementBox> {
        if rejects_cli_flag_smuggling(ref_id).is_err() {
            return None;
        }
        let normalized = normalize_ref(ref_id);
        let res = self
            .call_tool_cancellable(
                &["browser_get_box", "agent_browser_get_box", "get_box"],
                json!({ "ref": normalized, "selector": format!("@{normalized}") }),
                ks,
            )
            .await
            .ok()?;
        let text = extract_mcp_text(&res).ok()?;
        let parsed: Value = serde_json::from_str(&text).ok()?;
        let box_obj = parsed.get("data").unwrap_or(&parsed);
        let dpr = box_obj
            .get("devicePixelRatio")
            .or_else(|| box_obj.get("dpr"))
            .and_then(Value::as_f64)
            .map(|v| v as f32);
        Some(ElementBox {
            x: box_obj.get("x")?.as_f64()? as f32,
            y: box_obj.get("y")?.as_f64()? as f32,
            width: box_obj.get("width")?.as_f64()? as f32,
            height: box_obj.get("height")?.as_f64()? as f32,
            dpr,
        })
    }

    /// Cleanly terminates the entire sidecar process tree on Windows without flashing a console.
    pub async fn shutdown(&self) {
        let mut guard = self.process.lock().await;
        if let Some(mut proc) = guard.take() {
            #[cfg(windows)]
            if let Some(pid) = proc.pid {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = proc.child.kill().await;
        }
        if let Ok(mut refs) = self.valid_refs.lock() {
            refs.clear();
        }
    }
}

fn build_sidecar_command(binary_path: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd.exe");
        cmd.arg("/D").arg("/C").arg(binary_path).args(args);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(binary_path);
        cmd.args(args);
        cmd
    }
}

fn normalize_ref(raw: &str) -> String {
    raw.trim().trim_start_matches('@').to_string()
}

fn is_tab_gone_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("tab_gone")
        || lower.contains("target closed")
        || lower.contains("no active tab")
        || lower.contains("session closed")
}

/// Redacts sensitive auth headers, tokens, cookies, and password query/fields before
/// returning error text to the LLM context window.
pub fn sanitize_error_for_llm(raw: &str) -> String {
    let mut out = Vec::new();
    let mut redact_next = false;
    for token in raw.split_whitespace() {
        if redact_next {
            out.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "bearer" || lower == "authorization:" || lower == "cookie:" {
            out.push(token.to_string());
            redact_next = true;
            continue;
        }
        if let Some((k, _)) = token.split_once('=') {
            let kl = k
                .trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .to_ascii_lowercase();
            if matches!(
                kl.as_str(),
                "password" | "passwd" | "secret" | "token" | "access_token" | "api_key" | "cookie"
            ) {
                out.push(format!("{k}=[REDACTED]"));
                continue;
            }
        }
        if lower.starts_with("gho_")
            || lower.starts_with("ghu_")
            || lower.starts_with("ghp_")
            || lower.starts_with("sk-")
        {
            out.push("[REDACTED_TOKEN]".to_string());
            continue;
        }
        out.push(token.to_string());
    }
    out.join(" ")
}

/// UTF-8 safe scanner for `[ref=e123]` and `@e123` tokens — operates on raw bytes so
/// multi-byte characters can NEVER panic on char boundaries.
pub fn extract_refs_from_snapshot(snapshot_text: &str) -> HashSet<String> {
    let mut refs = HashSet::new();
    let bytes = snapshot_text.as_bytes();
    let bracket_needle = b"[ref=e";
    let mut i = 0usize;

    while i < bytes.len() {
        if i + bracket_needle.len() < bytes.len() && bytes[i..].starts_with(bracket_needle) {
            let digits_start = i + bracket_needle.len();
            let mut j = digits_start;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start && j < bytes.len() && bytes[j] == b']' {
                if let Ok(digits) = std::str::from_utf8(&bytes[digits_start..j]) {
                    refs.insert(format!("e{digits}"));
                }
                i = j + 1;
                continue;
            }
        } else if bytes[i] == b'@' && i + 2 < bytes.len() && bytes[i + 1] == b'e' {
            let digits_start = i + 2;
            let mut j = digits_start;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start && (j == bytes.len() || !bytes[j].is_ascii_alphanumeric()) {
                if let Ok(digits) = std::str::from_utf8(&bytes[digits_start..j]) {
                    refs.insert(format!("e{digits}"));
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }

    refs
}

/// Detects Vercel Labs `agent-browser` `--confirm-actions` pause responses.
pub fn extract_pending_confirmation(text: &str) -> Option<PendingConfirmation> {
    if let Ok(val) = serde_json::from_str::<Value>(text) {
        let id = val
            .get("confirmation_id")
            .or_else(|| val.get("data").and_then(|d| d.get("confirmation_id")))
            .and_then(Value::as_str);
        if let Some(cid) = id {
            let summary = val
                .get("message")
                .or_else(|| val.get("action"))
                .or_else(|| val.get("data").and_then(|d| d.get("message")))
                .and_then(Value::as_str)
                .unwrap_or("Confirm sensitive browser action")
                .to_string();
            return Some(PendingConfirmation {
                confirmation_id: cid.to_string(),
                summary,
            });
        }
    }
    None
}

pub fn extract_mcp_text(result: &Value) -> Result<String, String> {
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let msg = collect_content_text(result);
        return Err(sanitize_error_for_llm(if msg.is_empty() {
            "agent-browser tool reported an error"
        } else {
            &msg
        }));
    }
    let text = collect_content_text(result);
    if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
        if parsed.get("success").and_then(Value::as_bool) == Some(false) {
            if let Some(err) = parsed.get("error").and_then(Value::as_str) {
                return Err(sanitize_error_for_llm(err));
            }
        }
    }
    Ok(text)
}

fn collect_content_text(result: &Value) -> String {
    if let Some(arr) = result.get("content").and_then(Value::as_array) {
        let joined = arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.is_empty() {
            return joined;
        }
    }
    result.to_string()
}

async fn write_notification(
    stdin: &mut ChildStdin,
    method: &str,
    params: Value,
) -> Result<(), String> {
    let payload = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params
    });
    let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Failed writing MCP notification: {e}"))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("Failed flushing MCP notification: {e}"))
}

async fn send_rpc_on_proc(
    proc: &mut SidecarProcess,
    next_id: &AtomicU64,
    method: &str,
    params: Value,
    stderr_log: &Arc<StdMutex<VecDeque<String>>>,
) -> Result<Value, String> {
    let id = next_id.fetch_add(1, Ordering::SeqCst);
    let payload = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    });
    let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    line.push('\n');

    proc.stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Failed writing to agent-browser stdin: {e}"))?;
    proc.stdin
        .flush()
        .await
        .map_err(|e| format!("Failed flushing agent-browser stdin: {e}"))?;

    let read_fut = async {
        let mut buf = String::new();
        loop {
            buf.clear();
            let n = proc
                .stdout
                .read_line(&mut buf)
                .await
                .map_err(|e| format!("Failed reading agent-browser stdout: {e}"))?;
            if n == 0 {
                let stderr = stderr_log
                    .lock()
                    .map(|q| q.iter().cloned().collect::<Vec<_>>().join(" | "))
                    .unwrap_or_default();
                return Err(format!(
                    "agent-browser process closed unexpectedly. stderr: {stderr}"
                ));
            }
            let trimmed = buf.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err) = msg.get("error") {
                return Err(format!("agent-browser MCP error: {err}"));
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }
    };

    timeout(Duration::from_secs(MCP_REQUEST_TIMEOUT_SECS), read_fut)
        .await
        .map_err(|_| format!("Timed out waiting for agent-browser `{method}` response"))?
}

#[cfg(test)]
mod tests {
    use super::{
        extract_mcp_text, extract_pending_confirmation, extract_refs_from_snapshot,
        sanitize_error_for_llm, BrowserMcpClient,
    };
    use serde_json::json;

    #[test]
    fn extracts_refs_safely_with_multibyte_utf8_and_at_tokens() {
        let snapshot = r#"
            - heading "Welcome — Airnxy’s Café ☕ 日本語" [level=1]
            - button "Sign in • Continue →" [ref=e12]
            - textbox "Email (€ / ₹)" [ref=e42]
            - link "Learn more…" @e105
        "#;
        let refs = extract_refs_from_snapshot(snapshot);
        assert!(refs.contains("e12"));
        assert!(refs.contains("e42"));
        assert!(refs.contains("e105"));
        assert_eq!(refs.len(), 3);
    }

    #[test]
    fn validates_active_refs_and_blocks_flag_smuggling() {
        let client = BrowserMcpClient::from_env();
        client.record_snapshot("- button \"OK\" [ref=e7]");
        assert_eq!(client.validate_known_ref("@e7").unwrap(), "e7");
        assert!(client.validate_known_ref("@e99").is_err());
        assert!(client.validate_known_ref("--help").is_err());
    }

    #[test]
    fn parses_mcp_error_envelopes_confirmations_and_sanitizes_secrets() {
        let payload = r#"{"confirmation_id":"conf_99","message":"Submit payment form"}"#;
        let parsed = extract_pending_confirmation(payload).unwrap();
        assert_eq!(parsed.confirmation_id, "conf_99");
        assert_eq!(parsed.summary, "Submit payment form");

        let nested_err = json!({
            "content": [{
                "type": "text",
                "text": "{\"success\":false,\"error\":\"Auth failed Bearer secret_jwt_123 password=hunter2\"}"
            }]
        });
        let err = extract_mcp_text(&nested_err).unwrap_err();
        assert!(!err.contains("secret_jwt_123"));
        assert!(!err.contains("hunter2"));
        assert!(err.contains("[REDACTED]"));

        let cleaned = sanitize_error_for_llm("Token ghu_abcdef123456 failed");
        assert!(!cleaned.contains("ghu_abcdef123456"));
    }
}
