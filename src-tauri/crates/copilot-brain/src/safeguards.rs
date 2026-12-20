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
    RequireApproval(ApprovalRequest),
}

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
    "password",
    "passcode",
    "pin",
    "ssn",
    "credit",
    "card",
    "cvv",
    "secret",
    "token",
    "otp",
];

pub fn evaluate_action(
    action: &ToolAction,
    target_coords: Option<(f32, f32)>,
) -> SafeguardDecision {
    match action {
        ToolAction::Click { norm_x, norm_y, label }
        | ToolAction::DoubleClick { norm_x, norm_y, label }
        | ToolAction::RightClick { norm_x, norm_y, label } => {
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
                    format!("Invoke UI element '{}'", if label.is_empty() { runtime_id } else { label }),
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
            SafeguardDecision::Allow
        }
        ToolAction::BrowserClick { ref_id, label } => {
            if let Some(word) = match_word_boundary(label, HIGH_RISK_WORDS) {
                return require(
                    format!("Click browser element '{}' ({ref_id})", if label.is_empty() { ref_id } else { label }),
                    format!("Browser button contains sensitive action word '{word}'"),
                    RiskLevel::High,
                    target_coords,
                );
            }
            SafeguardDecision::Allow
        }
        ToolAction::BrowserFill { ref_id, label, value } => {
            if let Some(word) = match_word_boundary(label, SENSITIVE_FIELD_WORDS) {
                return require(
                    format!("Fill browser field '{}' ({ref_id})", if label.is_empty() { ref_id } else { label }),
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
        _ => SafeguardDecision::Allow,
    }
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
    use super::{evaluate_action, normalize_hotkey_set, SafeguardDecision};
    use crate::tools::ToolAction;

    #[test]
    fn normalizes_reordered_and_aliased_hotkeys() {
        let action = ToolAction::PressHotkey {
            keys: vec!["Delete".into(), "Shift".into()],
        };
        assert!(matches!(
            evaluate_action(&action, None),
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
            evaluate_action(&benign, Some((420.0, 210.0))),
            SafeguardDecision::Allow
        ));

        let risky = ToolAction::BrowserClick {
            ref_id: "e9".into(),
            label: "Submit Payment".into(),
        };
        match evaluate_action(&risky, Some((610.0, 740.0))) {
            SafeguardDecision::RequireApproval(req) => {
                assert_eq!(req.norm_x, Some(610.0));
                assert_eq!(req.norm_y, Some(740.0));
            }
            SafeguardDecision::Allow => panic!("Expected approval requirement"),
        }
    }
}