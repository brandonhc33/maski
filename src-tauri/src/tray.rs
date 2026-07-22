use crate::{
    commands::{start_last_profile, stop_engine_impl},
    state::{AppState, TrayUi},
    types::{EngineState, EngineStatus},
};
use std::sync::atomic::Ordering;
use tauri::{
    App, AppHandle, Emitter, Manager,
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const TRAY_ID: &str = "maski-status";
const OPEN_ID: &str = "open-maski";
const TOGGLE_ID: &str = "toggle-service";
const QUIT_ID: &str = "quit-maski";

pub fn setup(app: &mut App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, OPEN_ID, "Abrir Maski", true, None::<&str>)?;
    let status = MenuItem::with_id(
        app,
        "service-status",
        "● Servicio apagado",
        false,
        None::<&str>,
    )?;
    let toggle = MenuItem::with_id(app, TOGGLE_ID, "Activar servicio", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, QUIT_ID, "Salir de Maski", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &status, &toggle, &separator, &quit])?;

    TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .icon(status_icon(false))
        .tooltip("Maski · servicio apagado")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN_ID => show_main_window(app),
            TOGGLE_ID => toggle_service(app),
            QUIT_ID => quit_if_idle(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    let state = app.state::<AppState>();
    *state.tray_ui.lock().expect("tray UI poisoned") = Some(TrayUi {
        status,
        toggle,
        quit,
    });
    let engine = state
        .engine
        .lock()
        .map(|value| value.clone())
        .unwrap_or_default();
    sync_tray(app.handle(), &state, &engine);
    Ok(())
}

pub fn show_main_window(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.preview_enabled.store(true, Ordering::Release);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    let _ = app.emit("gui-visibility-changed", true);
}

pub fn hide_main_window(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.preview_enabled.store(false, Ordering::Release);
    let _ = app.emit("gui-visibility-changed", false);
}

fn toggle_service(app: &AppHandle) {
    let state = app.state::<AppState>();
    let active = state
        .engine
        .lock()
        .map(|engine| matches!(engine.state, EngineState::Starting | EngineState::Running))
        .unwrap_or(false);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let result = if active {
            stop_engine_impl(&app, &state)
        } else {
            start_last_profile(&app, &state)
        };
        if let Err(error) = result {
            if let Ok(mut engine) = state.engine.lock() {
                engine.state = EngineState::Error;
                engine.fps = 0;
                engine.message = error;
                let status = engine.clone();
                drop(engine);
                sync_tray(&app, &state, &status);
                let _ = app.emit("engine-status-changed", status);
            }
            show_main_window(&app);
        }
    });
}

fn quit_if_idle(app: &AppHandle) {
    let running = app
        .state::<AppState>()
        .engine
        .lock()
        .map(|engine| {
            matches!(
                engine.state,
                EngineState::Starting | EngineState::Running | EngineState::Stopping
            )
        })
        .unwrap_or(true);
    if !running {
        app.exit(0);
    }
}

pub fn sync_tray(app: &AppHandle, state: &AppState, engine: &EngineStatus) {
    let (status_text, toggle_text, active, transitioning) = match engine.state {
        EngineState::Starting => ("● Servicio iniciando", "Iniciando…", true, true),
        EngineState::Running => ("● Servicio encendido", "Desactivar servicio", true, false),
        EngineState::Stopping => ("● Servicio deteniéndose", "Deteniendo…", true, true),
        EngineState::Error => ("● Servicio con error", "Activar servicio", false, false),
        EngineState::Idle => ("● Servicio apagado", "Activar servicio", false, false),
    };
    if let Ok(guard) = state.tray_ui.lock()
        && let Some(ui) = guard.as_ref()
    {
        let _ = ui.status.set_text(status_text);
        let _ = ui.toggle.set_text(toggle_text);
        let _ = ui.toggle.set_enabled(!transitioning);
        // Para salir hay que desactivar primero; evita cortar una reunión por accidente.
        let _ = ui.quit.set_enabled(!active);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon(Some(status_icon(active)));
        let tooltip = if active {
            "Maski · servicio encendido"
        } else {
            "Maski · servicio apagado"
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

fn status_icon(active: bool) -> Image<'static> {
    const SIZE: u32 = 32;
    let source = ::image::load_from_memory(include_bytes!("../icons/icon.png"))
        .expect("el ícono de Maski debe ser una imagen PNG válida");
    let mut rgba = source
        .resize_exact(SIZE, SIZE, ::image::imageops::FilterType::Lanczos3)
        .to_rgba8()
        .into_raw();

    for y in 0..SIZE {
        for x in 0..SIZE {
            let index = ((y * SIZE + x) * 4) as usize;
            let dot_dx = x as i32 - 25;
            let dot_dy = y as i32 - 25;
            let distance = dot_dx * dot_dx + dot_dy * dot_dy;
            if distance <= 6 * 6 {
                let color = if active {
                    [67, 218, 126, 255]
                } else {
                    [113, 120, 136, 255]
                };
                let pixel = if distance >= 5 * 5 {
                    [9, 11, 16, 255]
                } else {
                    color
                };
                rgba[index..index + 4].copy_from_slice(&pixel);
            }
        }
    }
    Image::new_owned(rgba, SIZE, SIZE)
}
