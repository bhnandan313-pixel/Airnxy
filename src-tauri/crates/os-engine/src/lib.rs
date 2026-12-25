pub mod actuator;
pub mod capture;
pub mod killswitch;
pub mod ui_tree;
pub mod window_manager;

pub use actuator::{Actuator, ActuatorError, MouseSpeed};
pub use capture::{
    encode_thumbnail_data_url, encode_thumbnail_jpeg, MonitorGeometry, ScreenCapture,
    ScreenCapturer, DEFAULT_THUMBNAIL_MAX_DIM,
};
pub use killswitch::{AbortReason, KillSwitch, PauseReason};
pub use ui_tree::{
    active_browser_document_bounds, inspect_active_window, invoke_by_runtime_id,
    project_css_box_to_norm, screen_to_norm, set_value_by_runtime_id, UiElementInfo, UiSnapshot,
    ViewportBounds,
};
pub use window_manager::{
    focus_window, launch_app, list_open_windows, validate_app_target, LaunchResult, OpenWindowInfo,
};
