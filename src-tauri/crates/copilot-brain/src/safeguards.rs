use crate::tools::{AgentMode, AgentToolCall, ApprovalRequest};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum SafeguardVerdict {
    Allow,
    RequireApproval(ApprovalRequest),
    Block(String),
}

const RISKY_CLICK_KEYWORDS: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "trash",
    "empty bin",
    "send",
    "submit",
    "publish",
    "post",
    "purchase",
    "buy now",
    "pay",
    "checkout",
    "transfer",
    "wire",
    "uninstall",
    "format",
    "wipe",
    "reset",
    "terminate",
    "confirm order",
];

const RISKY_TEXT_PATTERNS: &[&str] = &[
    "rm -rf",
    "rm -r",
    "del /f",
    "rmdir /s",
    "remove-item",
    "format ",
    "diskpart",
    "shutdown",
    "restart-computer",
    "drop table",
    "drop database",
    "truncate table",
    "curl ",
    "invoke-expression",
    "iex ",
    "reg delete",
];

const TERMINAL_APP_HINTS: &[&str] = &[
    "powershell",
    "command prompt",
    "cmd.exe",
    "windows terminal",
    "terminal",
    "bash",
    "wsl",
];

const MESSAGING_APP_HINTS: &[&str] = &[
    "outlook", "gmail", "mail", "slack", "discord", "teams", "whatsapp", "telegram", "messages",
];

/// Tier-1 instant (<1ms) deterministic rule filter.
pub fn evaluate_action(
    call: &AgentToolCall,
    mode: AgentMode,
    active_app: &str,
) -> SafeguardVerdict {
    if mode == AgentMode::Guide && call.is_desktop_action() {
        return SafeguardVerdict::Block(
            "Desktop actions are disabled in Guide Mode. Use draw_arrow_note or draw_circle instead."
                .to_string(),
        );
    }

    let app_lower = active_app.to_lowercase();
    let is_terminal = TERMINAL_APP_HINTS.iter().any(|h| app_lower.contains(h));
    let is_messaging = MESSAGING_APP_HINTS.iter().any(|h| app_lower.contains(h));

    match call {
        AgentToolCall::Click {
            x,
            y,
            target_label,
            double_click,
            ..
        } => {
            let label = target_label.as_deref().unwrap_or("target element");
            let label_lower = label.to_lowercase();

            if let Some(hit) = RISKY_CLICK_KEYWORDS
                .iter()
                .find(|&&kw| label_lower.contains(kw))
            {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!(
                        "{} on \"{label}\"",
                        if *double_click {
                            "Double-click"
                        } else {
                            "Click"
                        }
                    ),
                    reason: format!(
                        "Matched high-impact UI action keyword ('{hit}') in {active_app}."
                    ),
                    risk_level: "high".to_string(),
                    norm_x: Some(*x),
                    norm_y: Some(*y),
                });
            }
            SafeguardVerdict::Allow
        }

        AgentToolCall::TypeText { text, press_enter } => {
            let lower = text.to_lowercase();

            if let Some(pat) = RISKY_TEXT_PATTERNS.iter().find(|&&p| lower.contains(p)) {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!("Type command: \"{text}\""),
                    reason: format!("Text contains potentially destructive pattern ('{pat}')."),
                    risk_level: "critical".to_string(),
                    norm_x: None,
                    norm_y: None,
                });
            }

            if is_terminal && *press_enter {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!("Execute in {active_app}: \"{text}\""),
                    reason: "Executing a shell command with Enter requires confirmation."
                        .to_string(),
                    risk_level: "high".to_string(),
                    norm_x: None,
                    norm_y: None,
                });
            }

            if is_messaging && *press_enter {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!("Send message in {active_app}: \"{text}\""),
                    reason: "Sending a message or email to others requires confirmation."
                        .to_string(),
                    risk_level: "medium".to_string(),
                    norm_x: None,
                    norm_y: None,
                });
            }

            SafeguardVerdict::Allow
        }

        AgentToolCall::PressHotkey { keys } => {
            let norm: Vec<String> = keys.iter().map(|k| k.trim().to_lowercase()).collect();
            let combo = norm.join("+");

            let risky_reason = match combo.as_str() {
                "shift+delete" | "shift+del" => {
                    Some("Permanently deletes items bypassing the Recycle Bin.")
                }
                "alt+f4" => Some("Force-closes the currently active application window."),
                "win+r" => Some("Opens the Windows Run command dialog."),
                "ctrl+enter" if is_messaging => {
                    Some("Sends the drafted email or message in the active app.")
                }
                "ctrl+shift+delete" | "ctrl+shift+del" => {
                    Some("Opens clear browsing/system data dialog.")
                }
                _ => None,
            };

            if let Some(reason) = risky_reason {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!("Press shortcut: {}", keys.join(" + ")),
                    reason: reason.to_string(),
                    risk_level: "high".to_string(),
                    norm_x: None,
                    norm_y: None,
                });
            }

            SafeguardVerdict::Allow
        }

        AgentToolCall::BrowserOpen { url } => {
            let lower = url.trim().to_lowercase();
            if !(lower.starts_with("https://") || lower.starts_with("http://")) {
                return SafeguardVerdict::Block(
                    "Only http:// and https:// URLs are permitted in browser_open.".to_string(),
                );
            }
            if let Some(domain) = crate::browser_mcp::DEFAULT_BLOCKED_DOMAINS
                .iter()
                .find(|&&domain| lower.contains(domain))
            {
                return SafeguardVerdict::Block(format!(
                    "Navigation to sensitive domain '{domain}' is blocked by Airnxy policy."
                ));
            }
            SafeguardVerdict::Allow
        }

        AgentToolCall::BrowserClick {
            element_ref,
            target_label,
        } => {
            let label = target_label.as_deref().unwrap_or(element_ref.as_str());
            let lower = label.to_lowercase();
            if let Some(hit) = RISKY_CLICK_KEYWORDS
                .iter()
                .find(|&&keyword| lower.contains(keyword))
            {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!("Browser click {element_ref} (\"{label}\")"),
                    reason: format!("Matched high-impact browser action ('{hit}')."),
                    risk_level: "high".to_string(),
                    norm_x: None,
                    norm_y: None,
                });
            }
            SafeguardVerdict::Allow
        }

        AgentToolCall::BrowserFill {
            element_ref,
            value,
            target_label,
        } => {
            let lower = value.to_lowercase();
            if let Some(pattern) = RISKY_TEXT_PATTERNS
                .iter()
                .find(|&&pattern| lower.contains(pattern))
            {
                return SafeguardVerdict::RequireApproval(ApprovalRequest {
                    request_id: Uuid::new_v4().to_string(),
                    action_summary: format!(
                        "Fill {element_ref} ({})",
                        target_label.as_deref().unwrap_or("input")
                    ),
                    reason: format!("Input contains sensitive/destructive pattern ('{pattern}')."),
                    risk_level: "high".to_string(),
                    norm_x: None,
                    norm_y: None,
                });
            }
            SafeguardVerdict::Allow
        }

        AgentToolCall::BrowserAuthLogin { profile } => {
            SafeguardVerdict::RequireApproval(ApprovalRequest {
                request_id: Uuid::new_v4().to_string(),
                action_summary: format!("Inject saved Auth Vault login for profile \"{profile}\""),
                reason: "Credential injection requires explicit human approval.".to_string(),
                risk_level: "critical".to_string(),
                norm_x: None,
                norm_y: None,
            })
        }

        _ => SafeguardVerdict::Allow,
    }
}

/// Manages Tier-2 pause/resume channels between the agent loop and the HUD UI.
#[derive(Clone, Default)]
pub struct ApprovalBroker {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, request_id: &str) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(request_id.to_string(), tx);
        }
        rx
    }

    pub fn resolve(&self, request_id: &str, approved: bool) -> bool {
        if let Ok(mut map) = self.pending.lock() {
            if let Some(tx) = map.remove(request_id) {
                return tx.send(approved).is_ok();
            }
        }

        false
    }

    /// Denies and unblocks all waiting prompts immediately (called on KillSwitch abort).
    pub fn cancel_all(&self) {
        if let Ok(mut map) = self.pending.lock() {
            for (_, tx) in map.drain() {
                let _ = tx.send(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{evaluate_action, SafeguardVerdict};
    use crate::tools::{AgentMode, AgentToolCall};
    use os_engine::ClickButton;

    fn click(target_label: &str) -> AgentToolCall {
        AgentToolCall::Click {
            x: 500.0,
            y: 500.0,
            button: ClickButton::Left,
            double_click: false,
            target_label: Some(target_label.to_string()),
        }
    }

    #[test]
    fn guide_mode_blocks_desktop_actions() {
        assert!(matches!(
            evaluate_action(&click("Settings"), AgentMode::Guide, "VS Code"),
            SafeguardVerdict::Block(_)
        ));
    }

    #[test]
    fn guide_mode_blocks_uia_desktop_actions() {
        let click = AgentToolCall::ClickUiElement {
            element_id: 1,
            double_click: false,
            prefer_semantic: true,
        };
        let set_text = AgentToolCall::SetUiText {
            element_id: 1,
            text: "hello".to_string(),
            press_enter: false,
        };

        assert!(matches!(
            evaluate_action(&click, AgentMode::Guide, "Example"),
            SafeguardVerdict::Block(_)
        ));
        assert!(matches!(
            evaluate_action(&set_text, AgentMode::Guide, "Example"),
            SafeguardVerdict::Block(_)
        ));
    }

    #[test]
    fn act_mode_requires_approval_for_destructive_clicks() {
        assert!(matches!(
            evaluate_action(&click("Delete file"), AgentMode::Act, "Explorer"),
            SafeguardVerdict::RequireApproval(_)
        ));
    }

    #[test]
    fn act_mode_allows_low_risk_clicks() {
        assert!(matches!(
            evaluate_action(&click("Settings"), AgentMode::Act, "VS Code"),
            SafeguardVerdict::Allow
        ));
    }
}
