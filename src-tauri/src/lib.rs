mod core;
mod utils;

use core::{
    autostart::{disable_autostart, enable_autostart, is_autostart_enabled},
    buddy::{
        BuddyState, get_buddy_config, get_buddy_status, remove_buddy_peer, save_buddy_config,
        start_buddy, stop_buddy, take_buddy_reactions,
    },
    device::{configure_input_runtime, start_device_listening},
    gamepad::{start_gamepad_listing, stop_gamepad_listing},
    prevent_default,
    render::start_render_monitor,
    setup,
    stats::{
        StatsState, export_stats_json, flush_stats, get_stats, reset_stats, set_stats_display,
    },
};
use tauri::Emitter;
use tauri::{Manager, WindowEvent, generate_handler};
#[cfg(target_os = "macos")]
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_custom_window::{
    MAIN_WINDOW_LABEL, PREFERENCE_CLOSE_REQUESTED_EVENT, PREFERENCE_WINDOW_LABEL,
    show_preference_window,
};
use utils::fs_extra::copy_dir;

const APP_EXITING_EVENT: &str = "app:exiting";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .setup(|app| {
            let app_handle = app.handle();
            let stats_state =
                StatsState::initialize(&app_handle).map_err(std::io::Error::other)?;
            app.manage(stats_state.clone());
            let buddy_state =
                BuddyState::initialize(&app_handle, stats_state).map_err(std::io::Error::other)?;
            app.manage(buddy_state);

            let main_window = app.get_webview_window(MAIN_WINDOW_LABEL).unwrap();

            setup::default(&app_handle, main_window.clone());

            Ok(())
        })
        .invoke_handler(generate_handler![
            copy_dir,
            configure_input_runtime,
            start_device_listening,
            start_gamepad_listing,
            stop_gamepad_listing,
            start_render_monitor,
            start_buddy,
            stop_buddy,
            save_buddy_config,
            get_buddy_config,
            get_buddy_status,
            remove_buddy_peer,
            take_buddy_reactions,
            is_autostart_enabled,
            enable_autostart,
            disable_autostart,
            get_stats,
            reset_stats,
            set_stats_display,
            flush_stats,
            export_stats_json,
        ])
        .plugin(tauri_plugin_admin_status::init())
        .plugin(tauri_plugin_custom_window::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_pinia::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(prevent_default::init())
        .plugin(tauri_plugin_single_instance::init(
            |app_handle, _argv, _cwd| {
                show_preference_window(app_handle);
            },
        ))
        .plugin(
            tauri_plugin_log::Builder::new()
                .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                .filter(|metadata| !metadata.target().contains("gilrs"))
                .build(),
        );

    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_plugin_autostart::init(
        MacosLauncher::LaunchAgent,
        Some(vec!["--auto-launch"]),
    ));

    let app = builder
        .plugin(tauri_plugin_macos_permissions::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_locale::init())
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                if window.label() == MAIN_WINDOW_LABEL {
                    if let Some(state) = window.app_handle().try_state::<StatsState>() {
                        let _ = state.flush();
                    }
                    let _ = window.emit(APP_EXITING_EVENT, ());
                    let _ = window.hide();
                } else if window.label() == PREFERENCE_WINDOW_LABEL {
                    let _ = window.emit(PREFERENCE_CLOSE_REQUESTED_EVENT, ());

                    let preference_window = window.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        let _ = preference_window.destroy();
                    });
                }

                api.prevent_close();
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application");

    app.run(|app_handle, event| match event {
        tauri::RunEvent::Exit => {
            if let Some(state) = app_handle.try_state::<StatsState>() {
                let _ = state.flush();
            }
            if let Some(state) = app_handle.try_state::<BuddyState>() {
                state.shutdown();
            }
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            show_preference_window(app_handle);
        }
        _ => {
            let _ = app_handle;
        }
    });
}
