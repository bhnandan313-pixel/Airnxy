mod commands;
mod overlay;

use os_engine::{KillSwitch, ScreenCapturer};
use std::sync::Mutex;
use tauri::{Emitter, Manager, PhysicalPosition, PhysicalSize};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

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

    let kill_switch = KillSwitch::new();
    let ks_for_setup = kill_switch.clone();

    tauri::Builder::default()
        .manage(commands::OsEngineState {
            kill_switch,
            capturer: Mutex::new(ScreenCapturer::default()),
        })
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
            ks_for_setup.spawn_listener(move |reason| {
                let _ = handle.emit("airnxy://killswitch", reason);
            });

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

            // 2. Position the floating Skydive pill neatly at the top-center of the monitor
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

            // 3. Register global Ctrl+Space toggle (fallback to Ctrl+Shift+Space if taken)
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
            commands::run_guide_demo,
            commands::capture_screen_meta,
            commands::test_smooth_move,
            commands::emergency_stop,
            commands::locate_ui_element,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Skydive application");
}
