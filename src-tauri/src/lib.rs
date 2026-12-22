mod autostart;
mod background_cache;
mod background_library;
mod background_migration;
mod background_video;
mod camera_source;
mod capture;
mod commands;
mod device_watch;
mod diagnostics;
mod ffmpeg_stderr;
mod frame_pool;
mod idle_output;
mod models;
mod output;
mod pipeline;
mod preferences;
mod preview;
mod resize;
mod service;
mod state;
mod tray;
mod types;
mod veadotube;
mod veadotube_client;
mod veadotube_source;
mod video_import;

use commands::{
    append_video_upload, apply_profile_source, begin_video_upload, cancel_video_upload,
    delete_background_image, delete_profile, download_model, export_diagnostics, get_autostart,
    get_engine_status, get_preferences, get_recent_errors, get_system_status,
    get_veadotube_expressions, get_virtual_camera_command, import_background_video,
    list_background_images, list_models, list_video_devices, list_video_formats, minimize_window,
    next_preview_frame, rename_background_image, reorder_profiles, save_background_image,
    save_profile, select_model, set_autostart, set_mini_window, set_processing_options, set_source,
    set_standby, set_veadotube_expression, start_engine, stop_engine,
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
            // Antes de cualquier comando: los fondos deben estar en su biblioteca.
            background_migration::migrate_app_library(app.handle());
            // Antes de la bandeja, la ventana y la cámara en reposo, que usan el
            // último perfil.
            if let Err(error) = preferences::select_startup(app.handle()) {
                diagnostics::record_error(&error);
            }
            models::initialize(app.handle())?;
            tray::setup(app)?;
            // La ventana se crea oculta. Con `--bandeja` (al iniciar sesión)
            // queda así: el icono en la bandeja y la cámara virtual en reposo.
            if std::env::args_os().any(|arg| arg == autostart::TRAY_ARG) {
                tray::hide_main_window(app.handle());
            } else {
                tray::show_main_window(app.handle());
            }
            match device_watch::DeviceMonitor::start(app.handle().clone()) {
                Ok(monitor) => {
                    *app.state::<AppState>()
                        .device_monitor
                        .lock()
                        .expect("device monitor poisoned") = Some(monitor)
                }
                Err(error) => diagnostics::record_error(&error),
            }
            // La cámara virtual en reposo, con los fondos ya migrados y fuera
            // del hilo principal: cargar el fondo de espera no retrasa la ventana.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn_blocking(move || idle_output::open_at_launch(&handle));
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    tray::hide_main_window(window.app_handle());
                    let _ = window.hide();
                }
                // Al volver de minimizada recibe el foco. Donde el escritorio
                // lo comunica (X11), también se detecta minimizarla desde fuera.
                tauri::WindowEvent::Focused(true) => {
                    tray::set_window_visible(window.app_handle(), true);
                }
                tauri::WindowEvent::Focused(false) | tauri::WindowEvent::Resized(_)
                    if window.is_minimized().unwrap_or(false) =>
                {
                    tray::set_window_visible(window.app_handle(), false);
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            export_diagnostics,
            get_recent_errors,
            get_system_status,
            list_video_devices,
            list_video_formats,
            get_engine_status,
            start_engine,
            stop_engine,
            set_standby,
            next_preview_frame,
            minimize_window,
            set_mini_window,
            get_virtual_camera_command,
            list_models,
            download_model,
            select_model,
            set_source,
            apply_profile_source,
            get_veadotube_expressions,
            set_veadotube_expression,
            set_processing_options,
            list_background_images,
            save_background_image,
            begin_video_upload,
            cancel_video_upload,
            append_video_upload,
            import_background_video,
            delete_background_image,
            rename_background_image,
            get_preferences,
            save_profile,
            delete_profile,
            reorder_profiles,
            get_autostart,
            set_autostart,
        ])
        .build(tauri::generate_context!())
        .expect("error al ejecutar Maski")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let state = app.state::<AppState>();
                if let Ok(mut monitor) = state.device_monitor.lock() {
                    monitor.take();
                }
                // Cierra el WebSocket en lugar de cortarlo al salir.
                if let Ok(mut client) = state.veadotube.lock() {
                    client.take();
                }
                // «Salir» ya cerró la cámara virtual en reposo. Aquí no se une
                // su hilo: podría estar esperando a este, el principal, para
                // actualizar la bandeja; el proceso la cierra al terminar.
            }
        });
}
