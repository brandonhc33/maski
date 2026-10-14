use crate::{
    commands::{start_last_profile_impl, stop_engine_impl, toggle_standby_impl},
    state::{AppState, TrayUi},
    types::{EngineState, EngineStatus},
};
use std::sync::atomic::Ordering;
use tauri::{
    App, AppHandle, Emitter, Manager,
    image::Image,
    menu::{IconMenuItem, Menu, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const TRAY_ID: &str = "maski-status";
const OPEN_ID: &str = "open-maski";
const START_ID: &str = "start-camera";
const STOP_ID: &str = "stop-camera";
const STANDBY_ID: &str = "toggle-standby";
const QUIT_ID: &str = "quit-maski";

pub fn setup(app: &mut App) -> tauri::Result<()> {
    let item = |id, text, enabled, glyph| {
        IconMenuItem::with_id(
            app,
            id,
            text,
            enabled,
            Some(action_icon(glyph)),
            None::<&str>,
        )
    };
    let open = item(OPEN_ID, "Abrir Maski", true, ActionIcon::Open)?;
    let actions_separator = PredefinedMenuItem::separator(app)?;
    let start = item(START_ID, "Iniciar", true, ActionIcon::Play)?;
    let standby = item(STANDBY_ID, "Pausar", false, ActionIcon::Pause)?;
    let stop = item(STOP_ID, "Detener", false, ActionIcon::Stop)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = item(QUIT_ID, "Salir", true, ActionIcon::Quit)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &actions_separator,
            &start,
            &standby,
            &stop,
            &separator,
            &quit,
        ],
    )?;

    TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .icon(status_icon(false, false))
        .tooltip("Maski · cámara detenida")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN_ID => show_main_window(app),
            START_ID => run_camera_action(app, true),
            STOP_ID => run_camera_action(app, false),
            STANDBY_ID => toggle_standby(app),
            QUIT_ID => quit_app(app),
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
        start,
        standby,
        stop,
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

fn run_camera_action(app: &AppHandle, start: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let result = if start {
            start_last_profile_impl(&app, &state)
        } else {
            stop_engine_impl(&app, &state)
        };
        if result.is_err() {
            show_main_window(&app);
        }
    });
}

fn toggle_standby(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if toggle_standby_impl(&app, &state).is_err() {
            show_main_window(&app);
        }
    });
}

fn quit_app(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if stop_engine_impl(&app, &state).is_ok() {
            app.exit(0);
        } else {
            show_main_window(&app);
        }
    });
}

pub fn sync_tray(app: &AppHandle, state: &AppState, engine: &EngineStatus) {
    let active = matches!(
        engine.state,
        EngineState::Starting | EngineState::Running | EngineState::Stopping
    );
    let transitioning = matches!(engine.state, EngineState::Starting | EngineState::Stopping);
    if let Ok(guard) = state.tray_ui.lock()
        && let Some(ui) = guard.as_ref()
    {
        let _ = ui.start.set_text(if engine.state == EngineState::Starting {
            "Iniciando…"
        } else {
            "Iniciar"
        });
        let _ = ui.start.set_enabled(!active);
        let _ = ui.standby.set_text(if engine.standby {
            "Continuar"
        } else {
            "Pausar"
        });
        let _ = ui.standby.set_icon(Some(action_icon(if engine.standby {
            ActionIcon::Play
        } else {
            ActionIcon::Pause
        })));
        let _ = ui.standby.set_enabled(engine.state == EngineState::Running);
        let _ = ui.stop.set_text(if engine.state == EngineState::Stopping {
            "Deteniendo…"
        } else {
            "Detener"
        });
        let _ = ui.stop.set_enabled(engine.state == EngineState::Running);
        let _ = ui.quit.set_enabled(!transitioning);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon(Some(status_icon(active, engine.standby)));
        let tooltip = if active && engine.standby {
            "Maski · en espera · cámara virtual activa"
        } else if active {
            "Maski · cámara activa"
        } else {
            "Maski · cámara detenida"
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

#[derive(Clone, Copy)]
enum ActionIcon {
    Open,
    Play,
    Pause,
    Stop,
    Quit,
}

fn action_icon(glyph: ActionIcon) -> Image<'static> {
    // Dibujar a 3× y reducir mantiene los bordes suaves en el menú nativo.
    let color = match glyph {
        ActionIcon::Open => [130, 165, 255, 255],
        ActionIcon::Play => [67, 218, 126, 255],
        ActionIcon::Pause => [244, 166, 69, 255],
        ActionIcon::Stop => [239, 99, 118, 255],
        ActionIcon::Quit => [176, 155, 216, 255],
    };
    let rgba = ::image::RgbaImage::from_fn(72, 72, |x, y| {
        let (x, y) = ((x as f32 + 0.5) / 3.0, (y as f32 + 0.5) / 3.0);
        let filled = match glyph {
            ActionIcon::Play => {
                (6.0..18.0).contains(&y) && x >= 7.0 && x <= 18.0 - (y - 12.0).abs() * 11.0 / 6.0
            }
            ActionIcon::Pause => {
                (5.0..19.0).contains(&y) && ((6.0..10.0).contains(&x) || (14.0..18.0).contains(&x))
            }
            ActionIcon::Stop => (6.0..18.0).contains(&x) && (6.0..18.0).contains(&y),
            ActionIcon::Open => {
                ((4.0..20.0).contains(&x) && ((5.0..7.0).contains(&y) || (17.0..19.0).contains(&y)))
                    || ((5.0..19.0).contains(&y)
                        && ((4.0..6.0).contains(&x) || (18.0..20.0).contains(&x)))
                    || ((8.0..10.0).contains(&y) && (6.0..18.0).contains(&x))
            }
            ActionIcon::Quit => {
                let radius = ((x - 12.0).powi(2) + (y - 13.0).powi(2)).sqrt();
                ((6.0..8.0).contains(&radius) && (y >= 9.0 || (x - 12.0).abs() > 4.0))
                    || ((11.0..13.0).contains(&x) && (3.0..12.0).contains(&y))
            }
        };
        ::image::Rgba(if filled { color } else { [0; 4] })
    });
    let icon = ::image::imageops::resize(&rgba, 24, 24, ::image::imageops::FilterType::Lanczos3);
    Image::new_owned(icon.into_raw(), 24, 24)
}

fn status_icon(active: bool, standby: bool) -> Image<'static> {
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
                let color = if active && standby {
                    [244, 166, 69, 255]
                } else if active {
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
