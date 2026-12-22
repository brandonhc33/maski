use crate::{
    commands::{
        quit_impl, select_tray_profile_impl, set_tray_source_impl, start_last_profile_impl,
        stop_engine_impl, toggle_standby_impl,
    },
    preferences::{self, TrayProfiles},
    state::{AppState, TrayUi},
    types::{EngineState, EngineStatus, SourceKind},
};
use tauri::{
    App, AppHandle, Emitter, Manager,
    image::Image,
    menu::{CheckMenuItem, IconMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const TRAY_ID: &str = "maski-status";
const OPEN_ID: &str = "open-maski";
const START_ID: &str = "start-camera";
const STOP_ID: &str = "stop-camera";
const STANDBY_ID: &str = "toggle-standby";
const PROFILE_ID: &str = "profile";
const PROFILE_EMPTY_ID: &str = "profile-empty";
/// Cada perfil del submenú: el prefijo y el id del perfil.
const PROFILE_ITEM_PREFIX: &str = "profile:";
const SOURCE_ID: &str = "source";
const SOURCE_CAMERA_ID: &str = "source-camera";
const SOURCE_VEADOTUBE_ID: &str = "source-veadotube";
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
    let start = item(START_ID, "Encender", true, ActionIcon::Play)?;
    let standby = item(STANDBY_ID, "Pausar", false, ActionIcon::Pause)?;
    let stop = item(STOP_ID, "Apagar", false, ActionIcon::Stop)?;
    let profile = Submenu::with_id_and_icon(
        app,
        PROFILE_ID,
        "Perfil",
        true,
        Some(action_icon(ActionIcon::Profile)),
    )?;
    let profiles = preferences::load(app.handle())
        .map(|store| store.tray_profiles())
        .unwrap_or_else(|error| {
            crate::diagnostics::record_error(&error);
            TrayProfiles::default()
        });
    let profile_items = fill_profile_menu(app.handle(), &profile, &profiles.entries)?;
    // Sólo cambia la fuente; las expresiones se eligen en la ventana.
    let source_camera =
        CheckMenuItem::with_id(app, SOURCE_CAMERA_ID, "Cámara", true, true, None::<&str>)?;
    let source_veadotube = CheckMenuItem::with_id(
        app,
        SOURCE_VEADOTUBE_ID,
        "veadotube",
        true,
        false,
        None::<&str>,
    )?;
    let source = Submenu::with_id_and_icon(
        app,
        SOURCE_ID,
        "Origen",
        true,
        Some(action_icon(ActionIcon::Source)),
    )?;
    source.append_items(&[&source_camera, &source_veadotube])?;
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
            &profile,
            &source,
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
            SOURCE_CAMERA_ID => change_source(app, SourceKind::Camera),
            SOURCE_VEADOTUBE_ID => change_source(app, SourceKind::Veadotube),
            QUIT_ID => quit_app(app),
            id => {
                if let Some(profile_id) = id.strip_prefix(PROFILE_ITEM_PREFIX) {
                    select_profile(app, profile_id.to_string());
                }
            }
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
        profile,
        profile_items,
        profiles,
        source_camera,
        source_veadotube,
        quit,
    });
    sync_tray(app.handle(), &state, &engine_status(&state));
    Ok(())
}

fn engine_status(state: &AppState) -> EngineStatus {
    state
        .engine
        .lock()
        .map(|value| value.clone())
        .unwrap_or_default()
}

/// Un elemento por perfil, sin marcar (lo marca `sync_tray`), o uno
/// desactivado si no hay perfiles.
fn fill_profile_menu(
    app: &AppHandle,
    submenu: &Submenu<tauri::Wry>,
    entries: &[(String, String)],
) -> tauri::Result<Vec<(String, CheckMenuItem<tauri::Wry>)>> {
    while submenu.remove_at(0)?.is_some() {}
    if entries.is_empty() {
        let empty = MenuItem::with_id(
            app,
            PROFILE_EMPTY_ID,
            "Sin perfiles guardados",
            false,
            None::<&str>,
        )?;
        submenu.append(&empty)?;
        return Ok(Vec::new());
    }
    entries
        .iter()
        .map(|(id, name)| {
            let item = CheckMenuItem::with_id(
                app,
                format!("{PROFILE_ITEM_PREFIX}{id}"),
                menu_text(name),
                true,
                false,
                None::<&str>,
            )?;
            submenu.append(&item)?;
            Ok((id.clone(), item))
        })
        .collect()
}

/// El menú nativo usa `&` para los atajos de teclado: un nombre como
/// «Zoom & Meet» debe mostrarse tal cual.
fn menu_text(name: &str) -> String {
    name.replace('&', "&&")
}

/// Relee los perfiles tras guardar o borrar uno. El submenú sólo se rehace si
/// cambian la lista o los nombres; si cambia el activo, se mueve la marca.
pub fn refresh_profiles(app: &AppHandle) {
    // Fuera del hilo principal: `sync_tray` espera a ese hilo con la bandeja
    // bloqueada. Cada tarea relee el archivo, así que la última deja el menú
    // al día aunque terminen desordenadas.
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if reload_profiles(&app, &state) {
            sync_tray(&app, &state, &engine_status(&state));
        }
    });
}

/// Devuelve si cambiaron los perfiles del submenú o el activo.
pub(crate) fn reload_profiles(app: &AppHandle, state: &AppState) -> bool {
    let profiles = match preferences::load(app) {
        Ok(store) => store.tray_profiles(),
        Err(error) => {
            crate::diagnostics::record_error(&error);
            return false;
        }
    };
    let Ok(mut guard) = state.tray_ui.lock() else {
        return false;
    };
    let Some(ui) = guard.as_mut() else {
        return false;
    };
    if ui.profiles == profiles {
        return false;
    }
    if ui.profiles.entries != profiles.entries {
        match fill_profile_menu(app, &ui.profile, &profiles.entries) {
            Ok(items) => ui.profile_items = items,
            Err(error) => crate::diagnostics::record_error(&format!(
                "No se pudo actualizar el menú de perfiles: {error}"
            )),
        }
    }
    ui.profiles = profiles;
    true
}

/// Con la ventana oculta o minimizada no hay vista previa y, si tampoco hay
/// una llamada mirando, el motor baja al ritmo mínimo.
pub fn set_window_visible(app: &AppHandle, visible: bool) {
    if app.state::<AppState>().preview.set_visible(visible) {
        let _ = app.emit("gui-visibility-changed", visible);
    }
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    set_window_visible(app, true);
}

pub fn hide_main_window(app: &AppHandle) {
    set_window_visible(app, false);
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

fn change_source(app: &AppHandle, source: SourceKind) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let result = set_tray_source_impl(&app, &state, source);
        // El menú ya cambió la marca al pulsar: vuelve a la fuente real si el
        // cambio falló o la elegida ya estaba marcada.
        sync_tray(&app, &state, &engine_status(&state));
        if result.is_err() {
            show_main_window(&app);
        }
    });
}

fn select_profile(app: &AppHandle, profile_id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let result = select_tray_profile_impl(&app, &state, &profile_id);
        // El menú ya cambió la marca al pulsar: vuelve a la del perfil activo,
        // también si falló o ya estaba elegido.
        reload_profiles(&app, &state);
        sync_tray(&app, &state, &engine_status(&state));
        if result.is_err() {
            show_main_window(&app);
        }
    });
}

fn quit_app(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        // Sólo «Salir» cierra la cámara virtual.
        if quit_impl(&app, &state).is_ok() {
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
            "Encender"
        });
        let _ = ui.start.set_enabled(!active);
        let _ = ui
            .standby
            .set_text(if engine.standby { "Volver" } else { "Pausar" });
        let _ = ui.standby.set_icon(Some(action_icon(if engine.standby {
            ActionIcon::Play
        } else {
            ActionIcon::Pause
        })));
        let _ = ui.standby.set_enabled(engine.state == EngineState::Running);
        let _ = ui.stop.set_text(if engine.state == EngineState::Stopping {
            "Deteniendo…"
        } else {
            "Apagar"
        });
        let _ = ui.stop.set_enabled(engine.state == EngineState::Running);
        // Como el origen: elegir perfil espera a que termine un inicio o una
        // detención.
        for (id, item) in &ui.profile_items {
            let _ = item.set_checked(ui.profiles.active.as_ref() == Some(id));
            let _ = item.set_enabled(!transitioning);
        }
        for (item, source) in [
            (&ui.source_camera, SourceKind::Camera),
            (&ui.source_veadotube, SourceKind::Veadotube),
        ] {
            let _ = item.set_checked(engine.source == source);
            let _ = item.set_enabled(!transitioning);
        }
        let _ = ui.quit.set_enabled(!transitioning);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon(Some(status_icon(active, engine.standby)));
        let tooltip = if active && engine.standby {
            "Maski · en espera · cámara virtual activa"
        } else if active {
            "Maski · cámara activa"
        } else if engine.idle_output && engine.consumer_connected {
            "Maski · cámara detenida · una llamada ve la imagen de espera"
        } else if engine.idle_output {
            "Maski · cámara detenida · la cámara virtual muestra la imagen de espera"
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
    Profile,
    Source,
    Quit,
}

fn action_icon(glyph: ActionIcon) -> Image<'static> {
    // Dibujar a 3× y reducir mantiene los bordes suaves en el menú nativo.
    let color = match glyph {
        ActionIcon::Open => [130, 165, 255, 255],
        ActionIcon::Play => [67, 218, 126, 255],
        ActionIcon::Pause => [244, 166, 69, 255],
        ActionIcon::Stop => [239, 99, 118, 255],
        ActionIcon::Profile => [230, 140, 200, 255],
        ActionIcon::Source => [92, 200, 230, 255],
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
            ActionIcon::Profile => {
                // Una persona: cabeza y hombros.
                let head = ((x - 12.0).powi(2) + (y - 8.0).powi(2)).sqrt() < 4.0;
                let shoulders =
                    y < 19.0 && ((x - 12.0) / 7.0).powi(2) + ((y - 20.0) / 6.0).powi(2) < 1.0;
                head || shoulders
            }
            ActionIcon::Source => {
                // Una webcam: lente con su anillo sobre un pie.
                let radius = ((x - 12.0).powi(2) + (y - 10.0).powi(2)).sqrt();
                (5.0..7.0).contains(&radius)
                    || radius < 2.5
                    || ((11.0..13.0).contains(&x) && (16.0..18.0).contains(&y))
                    || ((18.0..20.0).contains(&y) && (7.0..17.0).contains(&x))
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_keep_their_ampersands_in_the_menu() {
        assert_eq!(menu_text("Zoom & Meet"), "Zoom && Meet");
        assert_eq!(menu_text("Reunión_1"), "Reunión_1");
    }
}
