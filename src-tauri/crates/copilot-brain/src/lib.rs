pub mod agent;
pub mod browser_mcp;
pub mod safeguards;
pub mod tools;

pub use agent::{
    looks_like_false_success_claim, ActionStepRecord, AgentConfig, AgentEngine, AgentEvent,
    AgentMode, AgentRunOptions, OverlayEvent, OverlayShape, PerceptionMode, PerceptionRouteEvent,
};
pub use browser_mcp::{BrowserMcpClient, BrowserMcpConfig, PendingConfirmation};
pub use safeguards::{
    evaluate_action, evaluate_action_with_options, validate_url_policy, ApprovalBroker,
    ApprovalDecision, ApprovalRequest, RiskLevel, SafeguardDecision, DEFAULT_BLOCKED_DOMAINS,
};
pub use tools::{parse_tool_call, tool_definitions, ToolAction};
