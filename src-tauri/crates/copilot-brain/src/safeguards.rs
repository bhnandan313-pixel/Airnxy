use crate::tools::ToolAction;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub request_id: String,
    pub action_summary: String,
    pub reason: String,
    pub risk_level: RiskLevel,
    pub norm_x: Option<f32>,
    pub norm_y: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approved,
    Denied,
}

#[derive(Debug, Clone)]
pub enum SafeguardDecision {
    Allow,
    Block(String),
    RequireApproval(ApprovalRequest),
}

/// Sensitive banking, financial, and password-vault domains blocked deterministically
/// in compiled Rust regardless of prompt instructions.
pub const DEFAULT_BLOCKED_DOMAINS: &[&str] = &[
    "1password.com",
    "bitwarden.com",
    "lastpass.com",
    "dashlane.com",
    "keepersecurity.com",
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "citibank.com",
    "capitalone.com",
    "paypal.com",
    "venmo.com",
    "wise.com",
    "coinbase.com",
    "binance.com",
    "kraken.com",
];

const HIGH_RISK_WORDS: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "format",
    "uninstall",
    "shutdown",
    "restart",
    "purchase",
    "checkout",
    "pay",
    "payment",
    "transfer",
    "submit",
    "publish",
    "send",
    "confirm",
    "approve",
    "revoke",
    "terminate",
];

const SENSITIVE_FIELD_WORDS: &[&str] = &[
    "password", "passcode", "pin", "ssn", "credit", "card", "cvv", "secret", "token", "otp",
];

pub fn is_mutative_action(action: &ToolAction) -> bool {
    !matches!(
        action,
        ToolAction::InspectUiTree
            | ToolAction::ListOpenWindows
            | ToolAction::LocateOnScreen { .. }
            | ToolAction::ShowArrowNote { .. }
            | ToolAction::ShowCircleHighlight { .. }
            | ToolAction::ShowToast { .. }
            | ToolAction::ClearOverlays
            | ToolAction::BrowserSnapshot { .. }
    )
}

pub fn rejects_cli_flag_smuggling(value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.starts_with('-') {
        return Err(format!(
            "Blocked argument '{trimmed}': leading '-' CLI flags are forbidden"
        ));
    }
    if trimmed.contains('\0') || trimmed.contains('\r') || trimmed.contains('\n') {
        return Err("Blocked argument containing control characters".to_string());
    }
    Ok(())
}

/// Deterministically validates browser navigation URLs:
/// - rejects `--` CLI flag smuggling and embedded credentials (`user:pass@host`)
/// - allows strictly `http://` and `https://` schemes (blocking `file://`, `javascript:`, `chrome://`, etc.)
/// - enforces `DEFAULT_BLOCKED_DOMAINS` and optional host allowlists
pub fn validate_url_policy(raw_url: &str, allowed_domains: &[String]) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    rejects_cli_flag_smuggling(trimmed)?;

    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = trimmed.strip_prefix("https://").or_else(|| {
        if lower.starts_with("https://") {
            Some(&trimmed[8..])
        } else {
            None
        }
    }) {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://").or_else(|| {
        if lower.starts_with("http://") {
            Some(&trimmed[7..])
        } else {
            None
        }
    }) {
        r
    } else {
        let scheme_hint = trimmed.split(':').next().unwrap_or("unknown");
        return Err(format!(
            "Blocked URL scheme '{scheme_hint}': only http:// and https:// URLs are permitted"
        ));
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err("URL is missing a hostname".to_string());
    }
    if authority.contains('@') {
        return Err("Blocked URL containing embedded userinfo credentials".to_string());
    }

    let host = extract_host_from_authority(authority)?;
    if host.is_empty() {
        return Err("URL is missing a valid hostname".to_string());
    }

    for &blocked in DEFAULT_BLOCKED_DOMAINS {
        if domain_matches(&host, blocked) {
            return Err(format!(
                "Blocked navigation to sensitive domain '{host}' (matches protected policy '{blocked}')"
            ));
        }
    }

    let clean_allowlist: Vec<String> = allowed_domains
        .iter()
        .map(|d| d.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|d| !d.is_empty())
        .collect();

    if !clean_allowlist.is_empty()
        && !clean_allowlist
            .iter()
            .any(|allowed| domain_matches(&host, allowed))
    {
        return Err(format!(
            "Blocked navigation to '{host}': host is not in AIRNXY_ALLOWED_DOMAINS"
        ));
    }

    Ok(trimmed.to_string())
}

fn extract_host_from_authority(authority: &str) -> Result<String, String> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let close = bracketed
            .find(']')
            .ok_or_else(|| "Malformed IPv6 host in URL".to_string())?;
        return Ok(authority[..=close + 1].to_ascii_lowercase());
    }
    let host_part = authority.split(':').next().unwrap_or("");
    if host_part
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '\\' | '<' | '>' | '"' | '\''))
    {
        return Err("Malformed characters in URL hostname".to_string());
    }
    Ok(host_part.trim_end_matches('.').to_ascii_lowercase())
}

fn domain_matches(host: &str, rule: &str) -> bool {
    let clean_rule = rule.trim().trim_start_matches('.').to_ascii_lowercase();
    if clean_rule.is_empty() {
        return false;
    }
    host == clean_rule || host.ends_with(&format!(".{clean_rule}"))
}

pub fn evaluate_action(
    action: &ToolAction,
    is_act_mode: bool,
    allowed_domains: &[String],
    active_window_title: Option<&str>,
    target_coords: Option<(f32, f32)>,
) -> SafeguardDecision {
    if !is_act_mode && is_mutative_action(action) {
        return SafeguardDecision::Block(
            "Blocked: Guide Mode is strictly non-destructive and cannot click, type, or mutate the browser."
                .to_string(),
        );
    }

    match action {
        ToolAction::ListOpenWindows => SafeguardDecision::Allow,
        ToolAction::FocusWindow { .. } => {
            if is_act_mode {
                SafeguardDecision::Allow
            } else {
                SafeguardDecision::Block("focus_window is only available in Act Mode.".to_string())
            }
        }
        ToolAction::LaunchApp { app_name } => {
            if !is_act_mode {
                SafeguardDecision::Block("launch_app is only available in Act Mode.".to_string())
            } else {
                match os_engine::validate_app_target(app_name) {
                    Ok(_) => SafeguardDecision::Allow,
                    Err(reason) => SafeguardDecision::Block(reason),
                }
            }
        }
        ToolAction::BrowserOpen { url } => {
            if let Err(reason) = validate_url_policy(url, allowed_domains) {
                return SafeguardDecision::Block(reason);
            }
            SafeguardDecision::Allow
        }
        ToolAction::BrowserTabs {
            action: tab_action,
            target,
        } => {
            if let Err(reason) = rejects_cli_flag_smuggling(tab_action) {
                return SafeguardDecision::Block(reason);
            }
            if let Some(t) = target {
                if let Err(reason) = rejects_cli_flag_smuggling(t) {
                    return SafeguardDecision::Block(reason);
                }
                if tab_action.eq_ignore_ascii_case("new") && !t.trim().is_empty() {
                    if let Err(reason) = validate_url_policy(t, allowed_domains) {
                        return SafeguardDecision::Block(reason);
                    }
                }
            }
            SafeguardDecision::Allow
        }
        ToolAction::Click {
            norm_x,
            norm_y,
            label,
        }
        | ToolAction::DoubleClick {
            norm_x,
            norm_y,
            label,
        }
        | ToolAction::RightClick {
            norm_x,
            norm_y,
            label,
        } => {
            if let Some(word) = match_word_boundary(label, HIGH_RISK_WORDS) {
                return require(
                    format!("Click '{label}'"),
                    format!("Action label contains sensitive action word '{word}'"),
                    RiskLevel::High,
                    Some((*norm_x, *norm_y)),
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::ClickUiElement { label, runtime_id } => {
            if let Some(word) = match_word_boundary(label, HIGH_RISK_WORDS) {
                return require(
                    format!(
                        "Invoke UI element '{}'",
                        if label.is_empty() { runtime_id } else { label }
                    ),
                    format!("UI target contains sensitive action word '{word}'"),
                    RiskLevel::High,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::SetUiText { label, text, .. } => {
            if let Some(word) = match_word_boundary(label, SENSITIVE_FIELD_WORDS) {
                return require(
                    format!("Enter text into '{label}'"),
                    format!("Target field appears sensitive ('{word}')"),
                    RiskLevel::Medium,
                    target_coords,
                );
            }
            if contains_shell_danger(text) {
                return require(
                    "Type potentially destructive command".to_string(),
                    "Text resembles a destructive shell command".to_string(),
                    RiskLevel::Critical,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::TypeText { text } => {
            if contains_shell_danger(text) {
                return require(
                    "Type potentially destructive command".to_string(),
                    "Text resembles a destructive shell command".to_string(),
                    RiskLevel::Critical,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::PressHotkey { keys } => {
            let normalized = normalize_hotkey_set(keys);
            if is_dangerous_hotkey(&normalized) {
                return require(
                    format!("Press hotkey {}", keys.join("+")),
                    "Shortcut can close, delete, or submit data".to_string(),
                    RiskLevel::High,
                    target_coords,
                );
            }
            if normalized.contains("enter")
                && active_window_title.is_some_and(is_terminal_window_title)
            {
                return require(
                    "Execute command in terminal (Enter)".to_string(),
                    "Active window is a shell/terminal session".to_string(),
                    RiskLevel::High,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::BrowserClick { ref_id, label } => {
            if let Err(reason) = rejects_cli_flag_smuggling(ref_id) {
                return SafeguardDecision::Block(reason);
            }
            if let Some(word) = match_word_boundary(label, HIGH_RISK_WORDS) {
                return require(
                    format!(
                        "Click browser element '{}' ({ref_id})",
                        if label.is_empty() { ref_id } else { label }
                    ),
                    format!("Browser button contains sensitive action word '{word}'"),
                    RiskLevel::High,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::BrowserFill {
            ref_id,
            label,
            value,
        } => {
            if let Err(reason) = rejects_cli_flag_smuggling(ref_id) {
                return SafeguardDecision::Block(reason);
            }
            if let Some(word) = match_word_boundary(label, SENSITIVE_FIELD_WORDS) {
                return require(
                    format!(
                        "Fill browser field '{}' ({ref_id})",
                        if label.is_empty() { ref_id } else { label }
                    ),
                    format!("Browser input appears sensitive ('{word}')"),
                    RiskLevel::Medium,
                    target_coords,
                );
            }
            if contains_shell_danger(value) {
                return require(
                    format!("Fill browser field {ref_id}"),
                    "Text resembles a destructive command".to_string(),
                    RiskLevel::High,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::BrowserPress { key } => {
            if let Err(reason) = rejects_cli_flag_smuggling(key) {
                return SafeguardDecision::Block(reason);
            }
            SafeguardDecision::Allow
        }
        _ => SafeguardDecision::Allow,
    }
}

fn is_terminal_window_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.contains("powershell")
        || lower.contains("command prompt")
        || lower.contains("cmd.exe")
        || lower.contains("windows terminal")
        || lower.contains("git bash")
        || lower.contains("wsl")
}

fn require(
    action_summary: String,
    reason: String,
    risk_level: RiskLevel,
    coords: Option<(f32, f32)>,
) -> SafeguardDecision {
    SafeguardDecision::RequireApproval(ApprovalRequest {
        request_id: Uuid::new_v4().to_string(),
        action_summary,
        reason,
        risk_level,
        norm_x: coords.map(|(x, _)| x),
        norm_y: coords.map(|(_, y)| y),
    })
}

/// Tokenizes on non-alphanumeric boundaries so 'wireless' won't match 'wire'
/// and 'reset zoom' won't falsely trigger.
pub fn match_word_boundary<'a>(text: &str, words: &'a [&'a str]) -> Option<&'a str> {
    let lower = text.to_ascii_lowercase();
    for token in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if let Some(&hit) = words.iter().find(|&&w| w == token) {
            return Some(hit);
        }
    }
    None
}

pub fn normalize_hotkey_set(keys: &[String]) -> BTreeSet<String> {
    keys.iter()
        .map(|k| match k.trim().to_ascii_lowercase().as_str() {
            "control" | "ctrl" => "ctrl".to_string(),
            "return" | "enter" => "enter".to_string(),
            "del" | "delete" => "delete".to_string(),
            "cmd" | "command" | "win" | "windows" | "super" | "meta" => "meta".to_string(),
            "option" | "alt" => "alt".to_string(),
            other => other.to_string(),
        })
        .collect()
}

fn is_dangerous_hotkey(set: &BTreeSet<String>) -> bool {
    let has = |k: &str| set.contains(k);
    (has("alt") && has("f4"))
        || (has("shift") && has("delete"))
        || (has("ctrl") && has("enter"))
        || (has("ctrl") && has("w"))
        || (has("ctrl") && has("q"))
        || (has("ctrl") && has("alt") && has("delete"))
}

fn contains_shell_danger(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("rm -rf")
        || lower.contains("format c:")
        || lower.contains("del /f /s /q")
        || lower.contains("remove-item -recurse -force")
        || lower.contains("shutdown /s")
}

pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, oneshot::Sender<ApprovalDecision>>>,
}

impl Default for ApprovalBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn register(&self, request_id: &str) -> oneshot::Receiver<ApprovalDecision> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(request_id.to_string(), tx);
        }
        rx
    }

    pub fn resolve(&self, request_id: &str, decision: ApprovalDecision) -> bool {
        if let Ok(mut map) = self.pending.lock() {
            if let Some(tx) = map.remove(request_id) {
                return tx.send(decision).is_ok();
            }
        }
        false
    }

    pub fn cancel_all(&self) {
        if let Ok(mut map) = self.pending.lock() {
            for (_, tx) in map.drain() {
                let _ = tx.send(ApprovalDecision::Denied);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{evaluate_action, normalize_hotkey_set, validate_url_policy, SafeguardDecision};
    use crate::tools::ToolAction;

    #[test]
    fn hard_blocks_mutations_in_guide_mode() {
        let click = ToolAction::Click {
            norm_x: 500.0,
            norm_y: 500.0,
            label: "Open".into(),
        };
        assert!(matches!(
            evaluate_action(&click, false, &[], None, None),
            SafeguardDecision::Block(_)
        ));
    }

    #[test]
    fn window_tools_follow_mode_and_validation_rules() {
        let list = ToolAction::ListOpenWindows;
        assert!(matches!(
            evaluate_action(&list, false, &[], None, None),
            SafeguardDecision::Allow
        ));
        assert!(matches!(
            evaluate_action(&list, true, &[], None, None),
            SafeguardDecision::Allow
        ));

        let focus = ToolAction::FocusWindow {
            query: "chrome".into(),
            hwnd: None,
        };
        assert!(matches!(
            evaluate_action(&focus, false, &[], None, None),
            SafeguardDecision::Block(_)
        ));
        assert!(matches!(
            evaluate_action(&focus, true, &[], None, None),
            SafeguardDecision::Allow
        ));

        let launch = ToolAction::LaunchApp {
            app_name: "chrome".into(),
        };
        assert!(matches!(
            evaluate_action(&launch, false, &[], None, None),
            SafeguardDecision::Block(_)
        ));
        assert!(matches!(
            evaluate_action(&launch, true, &[], None, None),
            SafeguardDecision::Allow
        ));

        let inject = ToolAction::LaunchApp {
            app_name: "chrome && calc".into(),
        };
        assert!(matches!(
            evaluate_action(&inject, true, &[], None, None),
            SafeguardDecision::Block(_)
        ));
    }

    #[test]
    fn enforces_url_schemes_blocked_domains_allowlists_and_flag_smuggling() {
        assert!(validate_url_policy("https://example.com/docs", &[]).is_ok());
        assert!(validate_url_policy("file:///C:/Windows/System32/cmd.exe", &[]).is_err());
        assert!(validate_url_policy("javascript:alert(1)", &[]).is_err());
        assert!(validate_url_policy("chrome://settings", &[]).is_err());
        assert!(validate_url_policy("--eval=process.exit()", &[]).is_err());
        assert!(validate_url_policy("https://my.1password.com/vault", &[]).is_err());
        assert!(validate_url_policy("https://www.paypal.com/signin", &[]).is_err());

        let allow = vec!["github.com".to_string()];
        assert!(validate_url_policy("https://docs.github.com/en", &allow).is_ok());
        assert!(validate_url_policy("https://evilgithub.com", &allow).is_err());
    }

    #[test]
    fn normalizes_reordered_hotkeys_and_gates_terminal_enter() {
        let action = ToolAction::PressHotkey {
            keys: vec!["Delete".into(), "Shift".into()],
        };
        assert!(matches!(
            evaluate_action(&action, true, &[], None, None),
            SafeguardDecision::RequireApproval(_)
        ));

        let term_enter = ToolAction::PressHotkey {
            keys: vec!["Enter".into()],
        };
        assert!(matches!(
            evaluate_action(&term_enter, true, &[], Some("Windows PowerShell"), None),
            SafeguardDecision::RequireApproval(_)
        ));

        let alias_set = normalize_hotkey_set(&["Control".into(), "Return".into()]);
        assert!(alias_set.contains("ctrl") && alias_set.contains("enter"));
    }

    #[test]
    fn word_boundary_avoids_false_positives_and_preserves_browser_coords() {
        let benign = ToolAction::BrowserClick {
            ref_id: "e2".into(),
            label: "Wireless Settings".into(),
        };
        assert!(matches!(
            evaluate_action(&benign, true, &[], None, Some((420.0, 210.0))),
            SafeguardDecision::Allow
        ));

        let risky = ToolAction::BrowserClick {
            ref_id: "e9".into(),
            label: "Submit Payment".into(),
        };
        match evaluate_action(&risky, true, &[], None, Some((610.0, 740.0))) {
            SafeguardDecision::RequireApproval(req) => {
                assert_eq!(req.norm_x, Some(610.0));
                assert_eq!(req.norm_y, Some(740.0));
            }
            other => panic!("Expected approval requirement, got {other:?}"),
        }
    }
}
