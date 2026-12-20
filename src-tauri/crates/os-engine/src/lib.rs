pub mod actuator;
pub mod capture;
pub mod killswitch;
pub mod ui_tree;

pub use actuator::{Actuator, ClickButton, MouseSpeed};
pub use capture::{
    primary_monitor_geometry, primary_monitor_size, CaptureMeta, CapturedFrame, ScreenCapturer,
};
pub use killswitch::{KillReason, KillSwitch};
pub use ui_tree::{
    capture_ui_tree, invoke_by_runtime_id, set_value_by_runtime_id, PerceptionRoute, UiNode,
    UiSnapshot,
};
