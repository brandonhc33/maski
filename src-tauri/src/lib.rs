mod capture;
mod commands;
mod frame_pool;
mod models;
mod output;
mod pipeline;
mod preferences;
mod resize;
mod state;
mod tray;
mod types;

use commands::{
    delete_background_image, delete_profile, download_model, get_engine_status, get_preferences,
    get_system_status, get_virtual_camera_command, list_background_images, list_models,
    list_video_devices, list_video_formats, save_background_image, save_profile, select_model,
    set_processing_options, start_engine, stop_engine,
};
use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        tray::show_main_window(app);
    }));

    builder
        .manage(AppState::default())
        .setup(|app| {
            models::initialize(app.handle())?;
            tray::setup(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && let tauri::WindowEvent::CloseRequested { api, .. } = event
            {
                api.prevent_close();
                tray::hide_main_window(window.app_handle());
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_system_status,
            list_video_devices,
            list_video_formats,
            get_engine_status,
            start_engine,
            stop_engine,
            get_virtual_camera_command,
            list_models,
            download_model,
            select_model,
            set_processing_options,
            list_background_images,
            save_background_image,
            delete_background_image,
            get_preferences,
            save_profile,
            delete_profile,
        ])
        .run(tauri::generate_context!())
        .expect("error al ejecutar Maski");
}
