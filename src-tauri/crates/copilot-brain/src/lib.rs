pub mod agent;
pub mod browser_mcp;
pub mod github_auth;
pub mod safeguards;
pub mod tools;

pub use agent::{
    clear_model_cooldowns, AgentProviderMode, BrainConfig, CopilotAgent, ModelCooldowns,
};
pub use browser_mcp::{
    is_cdp_ready, project_dom_rect_to_overlay, BrowserMcpClient, BrowserMcpConfig, DomBox,
};
pub use github_auth::{CopilotModel, CopilotStatus, DeviceCodeResponse, GitHubCopilotAuth};
pub use safeguards::{evaluate_action, ApprovalBroker, SafeguardVerdict};
pub use tools::{AgentEvent, AgentMode, AgentToolCall, ApprovalRequest, OverlayCommand};

#[cfg(test)]
mod tests {
    use super::{AgentEvent, ApprovalRequest, OverlayCommand};
    use serde_json::json;

    #[test]
    fn overlay_agent_event_serializes_as_flat_tagged_payload() {
        let event = AgentEvent::Overlay(OverlayCommand::ArrowNote {
            id: "arrow-1".to_string(),
            norm_x: 120.0,
            norm_y: 340.0,
            text: "Open settings".to_string(),
            color: "#38BDF8".to_string(),
            bg_color: "#0F172A".to_string(),
            duration_sec: 8,
        });

        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "type": "overlay",
                "kind": "arrow_note",
                "id": "arrow-1",
                "norm_x": 120.0,
                "norm_y": 340.0,
                "text": "Open settings",
                "color": "#38BDF8",
                "bg_color": "#0F172A",
                "duration_sec": 8
            })
        );
    }

    #[test]
    fn approval_agent_event_serializes_as_flat_tagged_payload() {
        let event = AgentEvent::ApprovalRequired(ApprovalRequest {
            request_id: "approval-1".to_string(),
            action_summary: "Click Delete".to_string(),
            reason: "Destructive action".to_string(),
            risk_level: "high".to_string(),
            norm_x: Some(200.0),
            norm_y: Some(300.0),
        });

        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "type": "approval_required",
                "request_id": "approval-1",
                "action_summary": "Click Delete",
                "reason": "Destructive action",
                "risk_level": "high",
                "norm_x": 200.0,
                "norm_y": 300.0
            })
        );
    }

    #[test]
    fn browser_reference_badge_serializes_as_overlay_event() {
        let event = AgentEvent::Overlay(OverlayCommand::RefBadge {
            id: "ref-1".to_string(),
            norm_x: 200.0,
            norm_y: 300.0,
            ref_id: "@e1".to_string(),
            label: "Search".to_string(),
            color: "#38BDF8".to_string(),
        });

        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "type": "overlay",
                "kind": "ref_badge",
                "id": "ref-1",
                "norm_x": 200.0,
                "norm_y": 300.0,
                "ref_id": "@e1",
                "label": "Search",
                "color": "#38BDF8"
            })
        );
    }
}
