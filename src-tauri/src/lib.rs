pub mod commands;
pub mod history;
pub mod settings;

use commands::{OsEngineState, PauseEventPayload, AGENT_PAUSED_CHANNEL, KILLSWITCH_EVENT_CHANNEL};
use copilot_brain::{AgentEngine, ApprovalBroker, BrowserMcpClient};
use history::{ActionHistoryStore, WorkflowStore};
use llm_providers::ProviderRegistry;
use os_engine::{Actuator, KillSwitch};
use settings::{SettingsStore, ShortcutManager};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize};
use tauri_plugin_global_shortcut::ShortcutState;
use vision_router::VisionRouter;

fn toggle_hud_window(app: &tauri::AppHandle) {
    if let Some(hud) = app.get_webview_window("hud") {
        let visible = hud.is_visible().unwrap_or(true);
        if visible {
            let _ = hud.hide();
        } else {
            let _ = hud.show();
            let _ = hud.set_focus();
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = dotenvy::dotenv().or_else(|_| dotenvy::from_filename("../.env"));

    let providers = Arc::new(
        ProviderRegistry::from_env().expect("failed initializing Airnxy LLM provider registry"),
    );
    let settings = Arc::new(SettingsStore::load_default(providers.secret_store()));
    let history = Arc::new(ActionHistoryStore::load_default());
    let workflows = Arc::new(WorkflowStore::load_default());
    let shortcuts = Arc::new(ShortcutManager::new());

    let initial_settings = settings.get().unwrap_or_default();

    let vision = Arc::new(VisionRouter::new(Arc::clone(&providers)));
    let browser_mcp = Arc::new(BrowserMcpClient::from_env());
    let kill_switch = Arc::new(KillSwitch::new());
    kill_switch.set_double_esc_enabled(initial_settings.safety.double_esc_kill_switch);
    kill_switch.set_pause_on_user_input(initial_settings.safety.pause_on_user_input);
    kill_switch.set_ignored_shortcut(&initial_settings.safety.global_shortcut);

    let actuator = Arc::new(Actuator::new(Arc::clone(&kill_switch)));
    actuator.set_speed(initial_settings.safety.action_speed);

    let approvals = Arc::new(ApprovalBroker::new());

    let agent = Arc::new(AgentEngine::new(
        Arc::clone(&providers),
        Arc::clone(&vision),
        Arc::clone(&browser_mcp),
        Arc::clone(&actuator),
        Arc::clone(&kill_switch),
        Arc::clone(&approvals),
    ));

    let ks_for_setup = Arc::clone(&kill_switch);
    let approvals_for_setup = Arc::clone(&approvals);
    let browser_for_setup = Arc::downgrade(&browser_mcp);
    let shortcuts_for_setup = Arc::clone(&shortcuts);
    let preferred_shortcut = initial_settings.safety.global_shortcut.clone();

    tauri::Builder::default()
        .manage(OsEngineState {
            providers,
            vision,
            browser_mcp,
            actuator,
            kill_switch,
            approvals,
            agent,
            agent_running: Arc::new(AtomicBool::new(false)),
            run_generation: Arc::new(AtomicU64::new(0)),
            active_run: Arc::new(tokio::sync::Mutex::new(None)),
            steer_lock: Arc::new(tokio::sync::Mutex::new(())),
            settings,
            history,
            workflows,
            shortcuts,
            workspace_opened_once: Arc::new(AtomicBool::new(false)),
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        toggle_hud_window(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            let handle_for_ks = app.handle().clone();
            let approvals_for_ks = Arc::clone(&approvals_for_setup);
            let browser_for_ks = browser_for_setup.clone();

            ks_for_setup.start_listener(Arc::new(move |reason| {
                approvals_for_ks.cancel_all();
                if let Some(browser) = browser_for_ks.upgrade() {
                    tauri::async_runtime::spawn(async move {
                        browser.shutdown().await;
                    });
                }
                let _ = handle_for_ks.emit(KILLSWITCH_EVENT_CHANNEL, reason);
            }));

            let handle_for_pause = app.handle().clone();
            ks_for_setup.on_pause(Arc::new(move |reason| {
                let _ = handle_for_pause.emit(
                    AGENT_PAUSED_CHANNEL,
                    PauseEventPayload {
                        reason,
                        message: reason.description().to_string(),
                    },
                );
            }));

            // 1. Configure fullscreen click-through desktop overlay on the primary monitor
            if let Some(overlay) = app.get_webview_window("overlay") {
                let _ = overlay.set_ignore_cursor_events(true);
                let _ = overlay.set_always_on_top(true);

                if let Ok(Some(monitor)) = overlay.primary_monitor() {
                    let pos = *monitor.position();
                    let size = *monitor.size();
                    let _ = overlay.set_position(PhysicalPosition::new(pos.x, pos.y));
                    let _ = overlay.set_size(PhysicalSize::new(size.width, size.height));
                }
            }

            // 2. Anchor the floating Skydive HUD pill at bottom-center of the primary monitor
            if let Some(hud) = app.get_webview_window("hud") {
                if let Ok(Some(monitor)) = hud.primary_monitor() {
                    let mon_pos = *monitor.position();
                    let mon_size = *monitor.size();
                    let scale = monitor.scale_factor();
                    let outer = hud.outer_size().ok();
                    let hud_width_px = outer
                        .map(|s| s.width as i32)
                        .unwrap_or_else(|| (660.0 * scale) as i32);
                    let hud_height_px = outer
                        .map(|s| s.height as i32)
                        .unwrap_or_else(|| (88.0 * scale) as i32);
                    let x = mon_pos.x + (mon_size.width as i32 - hud_width_px) / 2;
                    let y =
                        mon_pos.y + mon_size.height as i32 - hud_height_px - (56.0 * scale) as i32;
                    let _ = hud.set_position(PhysicalPosition::new(x, y));
                }
            }

            // 3. Register global shortcut (default Ctrl+Shift+Space, graceful fallback if reserved)
            if let Err(err) = shortcuts_for_setup.register_initial(
                app.handle(),
                &ks_for_setup,
                &preferred_shortcut,
            ) {
                eprintln!("Global shortcut registration warning: {err}");
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Preserved 18 commands
            commands::draw_arrow_note,
            commands::draw_circle_highlight,
            commands::clear_overlay,
            commands::run_agent_prompt,
            commands::resolve_approval,
            commands::emergency_stop,
            commands::inspect_ui_tree,
            commands::locate_ui_element,
            commands::get_providers_snapshot,
            commands::set_routing_flags,
            commands::update_provider,
            commands::remove_provider_secret,
            commands::list_provider_models,
            commands::copilot_start_login,
            commands::copilot_complete_login,
            commands::copilot_logout,
            commands::reset_model_cooldowns,
            commands::ollama_status,
            // Direct OS & browser commands
            commands::list_open_windows,
            commands::focus_window,
            commands::launch_app,
            commands::browser_list_tabs,
            commands::browser_switch_tab,
            commands::capture_screen,
            // Provider & routing commands
            commands::test_provider_connection,
            commands::set_routing_config,
            // Real-time control loop commands
            commands::pause_agent,
            commands::resume_agent,
            commands::cancel_agent,
            commands::interrupt_and_steer_agent,
            // Settings, hotkey & workspace window commands
            commands::get_app_settings,
            commands::update_app_settings,
            commands::update_global_shortcut,
            commands::open_workspace_window,
            commands::toggle_hud_visibility,
            // History, workflows & audio STT commands
            commands::list_action_history,
            commands::clear_action_history,
            commands::rerun_history_entry,
            commands::list_workflows,
            commands::save_workflow,
            commands::delete_workflow,
            commands::transcribe_audio,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "workspace" {
                    api.prevent_close();
                    let _ = window.hide();
                    return;
                }
                let app = window.app_handle();
                let state = app.state::<OsEngineState>();
                state.approvals.cancel_all();
                let browser = Arc::clone(&state.browser_mcp);
                tauri::async_runtime::spawn(async move {
                    browser.shutdown().await;
                });
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Airnxy desktop application");
}
