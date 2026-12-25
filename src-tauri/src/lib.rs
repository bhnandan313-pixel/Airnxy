pub mod commands;

use commands::{OsEngineState, KILLSWITCH_EVENT_CHANNEL};
use copilot_brain::{AgentEngine, ApprovalBroker, BrowserMcpClient};
use llm_providers::ProviderRegistry;
use os_engine::{Actuator, KillSwitch};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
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
    let vision = Arc::new(VisionRouter::new(Arc::clone(&providers)));
    let browser_mcp = Arc::new(BrowserMcpClient::from_env());
    let kill_switch = Arc::new(KillSwitch::new());
    let actuator = Arc::new(Actuator::new(Arc::clone(&kill_switch)));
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
            let handle = app.handle().clone();
            let approvals_for_ks = Arc::clone(&approvals_for_setup);
            let browser_for_ks = browser_for_setup.clone();

            ks_for_setup.start_listener(Arc::new(move |reason| {
                approvals_for_ks.cancel_all();
                if let Some(browser) = browser_for_ks.upgrade() {
                    tauri::async_runtime::spawn(async move {
                        browser.shutdown().await;
                    });
                }
                let _ = handle.emit(KILLSWITCH_EVENT_CHANNEL, reason);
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

            // 2. Position the floating Skydive HUD pill at the top-center of the primary monitor
            if let Some(hud) = app.get_webview_window("hud") {
                if let Ok(Some(monitor)) = hud.primary_monitor() {
                    let mon_pos = *monitor.position();
                    let mon_size = *monitor.size();
                    let scale = monitor.scale_factor();
                    let hud_width_px = (660.0 * scale) as i32;
                    let x = mon_pos.x + (mon_size.width as i32 - hud_width_px) / 2;
                    let y = mon_pos.y + (16.0 * scale) as i32;
                    let _ = hud.set_position(PhysicalPosition::new(x, y));
                }
            }

            // 3. Register global Ctrl+Space toggle (fallback to Ctrl+Shift+Space if already bound)
            let primary = Shortcut::new(Some(Modifiers::CONTROL), Code::Space);
            let fallback = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space);

            if let Err(err) = app.global_shortcut().register(primary) {
                eprintln!(
                    "Ctrl+Space already registered by another app ({err}); trying Ctrl+Shift+Space"
                );
                let _ = app.global_shortcut().register(fallback);
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
        ])
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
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
