use crate::{
    autostart::{self, AutostartStatus},
    background_cache::safe_background_id,
    background_library::BackgroundLibrary,
    background_video::{VIDEO_EXTENSION, VideoSource},
    camera_source::CameraConfig,
    idle_output,
    models::{self, ModelDescriptor},
    output::OutputFormat,
    pipeline::{BackgroundSource, CameraBrightnessSetting, LoadedModel, NativeEffectSettings},
    preferences::{
        self, CameraBrightnessMode, CameraProfile, PreferencesStore, PreferredExpression,
        SegmentationQuality, VideoResolution,
    },
    service::{self, OutputConfig, ServiceConfig, SourceConfig},
    state::AppState,
    types::{
        BackgroundAsset, EngineState, EngineStatus, SourceKind, StageLatencies, SystemStatus,
        VeadotubeExpressions,
    },
    veadotube,
    veadotube_client::{self, VeadotubeClient},
    veadotube_source::VeadotubeConfig,
};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State};

fn resolve_model_path(model_id: Option<&str>) -> (String, bool) {
    if let Some(model_id) = model_id {
        return match models::model_path(model_id) {
            Ok(path) => (path.to_string_lossy().to_string(), true),
            Err(_) => (
                models::models_directory()
                    .join(format!("{model_id}.onnx"))
                    .to_string_lossy()
                    .to_string(),
                false,
            ),
        };
    }
    let mut candidates = Vec::new();

    if let Ok(configured) = std::env::var("MASKI_MODEL_PATH") {
        candidates.push(PathBuf::from(configured));
    }

    candidates.push(PathBuf::from("models/model.onnx"));
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models/model.onnx"));

    if let Some(path) = candidates.iter().find(|path| path.exists()) {
        return (path.to_string_lossy().to_string(), true);
    }

    let fallback = candidates
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from("models/model.onnx"));
    (fallback.to_string_lossy().to_string(), false)
}

fn background_directory(app: &AppHandle, library: BackgroundLibrary) -> Result<PathBuf, String> {
    crate::background_library::directory(app, library)
}

#[tauri::command]
pub async fn list_background_images(
    library: BackgroundLibrary,
    app: AppHandle,
) -> Result<Vec<BackgroundAsset>, String> {
    tauri::async_runtime::spawn_blocking(move || list_background_images_impl(&app, library))
        .await
        .map_err(|error| format!("La consulta de fondos se interrumpió: {error}"))?
}

fn list_background_images_impl(
    app: &AppHandle,
    library: BackgroundLibrary,
) -> Result<Vec<BackgroundAsset>, String> {
    let state = app.state::<AppState>();
    let _operation = state
        .background_library_operation
        .lock()
        .map_err(|_| "No se pudo acceder a la biblioteca")?;
    crate::background_library::list(&background_directory(app, library)?)
}

#[tauri::command]
pub async fn save_background_image(
    request: tauri::ipc::Request<'_>,
    app: AppHandle,
) -> Result<BackgroundAsset, String> {
    let encoded_name = request
        .headers()
        .get("x-maski-file-name")
        .and_then(|header| header.to_str().ok())
        .ok_or("Falta el nombre del archivo importado")?;
    let library = request
        .headers()
        .get("x-maski-library")
        .and_then(|header| header.to_str().ok())
        .ok_or("Falta la biblioteca de la importación")
        .map_err(String::from)
        .and_then(BackgroundLibrary::parse)?;
    let (file_name, bytes) = parse_background_upload(request.body(), encoded_name)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .background_library_operation
            .lock()
            .map_err(|_| "No se pudo acceder a la biblioteca")?;
        crate::background_library::save(&background_directory(&app, library)?, &file_name, &bytes)
    })
    .await
    .map_err(|error| format!("La importación se interrumpió: {error}"))?
}

#[tauri::command]
pub async fn begin_video_upload(app: AppHandle) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .background_library_operation
            .lock()
            .map_err(|_| "No se pudo acceder a la biblioteca")?;
        crate::video_import::begin_upload(&crate::background_library::root(&app)?)
    })
    .await
    .map_err(|error| format!("La subida se interrumpió: {error}"))?
}

#[tauri::command]
pub async fn append_video_upload(
    request: tauri::ipc::Request<'_>,
    app: AppHandle,
) -> Result<(), String> {
    let header = |name| {
        request
            .headers()
            .get(name)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or("Cabecera de subida inválida")
    };
    let id = header("x-maski-upload-id")?;
    let offset = header("x-maski-offset")?;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("La subida requiere un cuerpo binario".into());
    };
    if bytes.is_empty() || bytes.len() as u64 > crate::video_import::MAX_VIDEO_BYTES {
        return Err("El video debe pesar entre 1 byte y 200 MB".into());
    }
    let bytes = bytes.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .background_library_operation
            .lock()
            .map_err(|_| "No se pudo acceder a la biblioteca")?;
        crate::video_import::append_upload(
            &crate::background_library::root(&app)?,
            id,
            offset,
            &bytes,
        )
    })
    .await
    .map_err(|error| format!("La subida se interrumpió: {error}"))?
}

#[tauri::command]
pub async fn cancel_video_upload(upload_id: u64, app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .background_library_operation
            .lock()
            .map_err(|_| "No se pudo acceder a la biblioteca")?;
        crate::video_import::cancel_upload(&crate::background_library::root(&app)?, upload_id)
    })
    .await
    .map_err(|error| format!("La limpieza de la subida se interrumpió: {error}"))?
}

#[tauri::command]
pub async fn import_background_video(
    upload_id: u64,
    file_name: String,
    library: BackgroundLibrary,
    app: AppHandle,
) -> Result<BackgroundAsset, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        // Las subidas son comunes; el video se normaliza y publica en su biblioteca.
        let root = crate::background_library::root(&app)?;
        let directory = background_directory(&app, library)?;
        let upload = {
            let _operation = state
                .background_library_operation
                .lock()
                .map_err(|_| "No se pudo acceder a la biblioteca")?;
            crate::video_import::claim_upload(&root, upload_id)?
        };
        let result = (|| {
            if file_name.is_empty() || file_name.len() > 4096 {
                return Err("El nombre del archivo no es válido".into());
            }
            #[derive(Clone, serde::Serialize)]
            #[serde(rename_all = "camelCase")]
            struct Progress {
                upload_id: u64,
                stage: &'static str,
                fraction: f64,
            }
            let progress = |fraction| {
                let _ = app.emit(
                    "background-import-progress",
                    Progress {
                        upload_id,
                        stage: "normalizing",
                        fraction,
                    },
                );
            };
            progress(0.0);
            let (id, temporary, asset) = crate::background_library::prepare_video(
                &directory, &file_name, &upload, progress,
            )?;
            let publish = (|| {
                let _operation = state
                    .background_library_operation
                    .lock()
                    .map_err(|_| "No se pudo acceder a la biblioteca")?;
                fs::rename(&temporary, directory.join(&id))
                    .map_err(|error| format!("No se pudo publicar el video: {error}"))
            })();
            if let Err(error) = publish {
                let _ = fs::remove_dir_all(temporary);
                let _ = fs::remove_file(&asset.thumbnail_path);
                return Err(error);
            }
            Ok(asset)
        })();
        let _ = fs::remove_file(upload);
        result
    })
    .await
    .map_err(|error| format!("La importación se interrumpió: {error}"))?
}

fn parse_background_upload(
    body: &tauri::ipc::InvokeBody,
    encoded_name: &str,
) -> Result<(String, Vec<u8>), String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = body else {
        return Err("La importación requiere un cuerpo binario".into());
    };
    if bytes.is_empty() || bytes.len() > crate::background_library::MAX_BACKGROUND_BYTES {
        return Err("La imagen debe pesar entre 1 byte y 12 MB".into());
    }
    if encoded_name.is_empty() || encoded_name.len() > 4096 {
        return Err("El nombre del archivo no es válido".into());
    }
    let file_name = percent_encoding::percent_decode_str(encoded_name)
        .decode_utf8()
        .map_err(|_| "El nombre del archivo no es UTF-8 válido")?
        .into_owned();
    Ok((file_name, bytes.clone()))
}

#[tauri::command]
pub async fn delete_background_image(
    background_id: String,
    library: BackgroundLibrary,
    app: AppHandle,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .background_library_operation
            .lock()
            .map_err(|_| "No se pudo acceder a la biblioteca")?;
        let mut cache = state
            .backgrounds
            .lock()
            .map_err(|_| "No se pudo acceder a la caché de fondos")?;
        let directory = background_directory(&app, library)?;
        crate::background_library::delete(&directory, &background_id)?;
        cache.invalidate(&directory, &background_id);
        Ok(())
    })
    .await
    .map_err(|error| format!("La eliminación se interrumpió: {error}"))?
}

/// Cambia el nombre que se muestra; el archivo y su id siguen igual.
#[tauri::command]
pub async fn rename_background_image(
    background_id: String,
    library: BackgroundLibrary,
    name: String,
    app: AppHandle,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .background_library_operation
            .lock()
            .map_err(|_| "No se pudo acceder a la biblioteca")?;
        let directory = background_directory(&app, library)?;
        crate::background_library::rename(&directory, &background_id, &name)
    })
    .await
    .map_err(|error| format!("El cambio de nombre se interrumpió: {error}"))?
}

#[tauri::command]
pub async fn get_system_status() -> Result<SystemStatus, String> {
    tauri::async_runtime::spawn_blocking(system_status)
        .await
        .map_err(|error| format!("La consulta del sistema se interrumpió: {error}"))
}

fn system_status() -> SystemStatus {
    let active_model_id = models::active_model_id();
    let (model_path, model_available) = resolve_model_path(active_model_id.as_deref());
    let virtual_camera_device = maski_linux::maski_virtual_camera();
    let virtual_camera_exclusive_caps = virtual_camera_device.as_deref().and_then(|path| {
        maski_linux::virtual_camera_exclusive_caps(path)
            .map_err(|error| crate::diagnostics::record_error(&error))
            .ok()
    });
    SystemStatus {
        platform: std::env::consts::OS.to_string(),
        v4l2loopback_loaded: maski_linux::v4l2loopback_loaded(),
        virtual_camera_device,
        virtual_camera_exclusive_caps,
        cuda_available: maski_linux::cuda_available(),
        model_available,
        model_path,
        active_model_id,
    }
}

#[tauri::command]
pub async fn list_video_devices() -> Result<Vec<maski_linux::VideoDevice>, String> {
    tauri::async_runtime::spawn_blocking(maski_linux::list_video_devices)
        .await
        .map_err(|error| format!("La consulta de cámaras se interrumpió: {error}"))
}

#[tauri::command]
pub async fn list_video_formats(
    camera_path: String,
) -> Result<Vec<maski_linux::VideoFormat>, String> {
    tauri::async_runtime::spawn_blocking(move || maski_linux::list_video_formats(&camera_path))
        .await
        .map_err(|error| format!("La consulta de formatos se interrumpió: {error}"))?
}

#[tauri::command]
pub fn get_engine_status(state: State<'_, AppState>) -> Result<EngineStatus, String> {
    state
        .engine
        .lock()
        .map(|engine| engine.clone())
        .map_err(|_| "No se pudo leer el estado del motor".to_string())
}

#[tauri::command]
pub async fn start_engine(
    camera_path: String,
    fps: u32,
    width: u32,
    height: u32,
    model_id: Option<String>,
    app: tauri::AppHandle,
    // El AppHandle propietario mantiene vivo el estado dentro del worker.
) -> Result<EngineStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        start_engine_impl(&app, &state, camera_path, fps, width, height, model_id)
            .inspect_err(|error| crate::diagnostics::record_error(error))
    })
    .await
    .map_err(|error| format!("El inicio del motor se interrumpió: {error}"))?
}

pub(crate) fn start_engine_impl(
    app: &AppHandle,
    state: &AppState,
    camera_path: String,
    fps: u32,
    width: u32,
    height: u32,
    model_id: Option<String>,
) -> Result<EngineStatus, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    start_engine_locked(app, state, camera_path, fps, width, height, model_id)
}

fn validate_camera(camera_path: &str) -> Result<(), String> {
    // Con veadotube se puede iniciar sin webcam.
    if camera_path.is_empty() {
        return Err(
            "No hay ninguna webcam conectada: conecta una o usa la fuente veadotube".into(),
        );
    }
    if !Path::new(camera_path).exists() {
        return Err(format!(
            "La cámara {camera_path} no existe o no está disponible"
        ));
    }
    if !maski_linux::is_capture_device(camera_path) {
        return Err(format!(
            "El dispositivo {camera_path} no entrega video de captura"
        ));
    }
    Ok(())
}

/// Modelo pedido o activo, validado sin cargarlo.
fn resolve_model(model_id: Option<String>) -> Result<(String, ModelDescriptor, PathBuf), String> {
    let model_id = model_id
        .or_else(models::active_model_id)
        .or_else(|| models::default_model_id().ok())
        .ok_or("El registro de modelos está vacío")?;
    let descriptor = models::descriptor(&model_id)?;
    let model_path = models::model_path(&model_id)?;
    Ok((model_id, descriptor, model_path))
}

fn start_engine_locked(
    app: &AppHandle,
    state: &AppState,
    camera_path: String,
    fps: u32,
    width: u32,
    height: u32,
    model_id: Option<String>,
) -> Result<EngineStatus, String> {
    let source_kind = *state
        .source
        .lock()
        .map_err(|_| "No se pudo leer la fuente elegida")?;
    // Con veadotube ni se abre la webcam ni se carga un modelo.
    if source_kind == SourceKind::Camera {
        validate_camera(&camera_path)?;
    }
    if width == 0 || height == 0 || width > 3840 || height > 2160 {
        return Err(format!("Resolución inválida: {width}x{height}"));
    }
    let virtual_camera = maski_linux::maski_virtual_camera().ok_or_else(missing_virtual_camera)?;
    let format = OutputFormat { width, height, fps };
    // Antes de cargar el modelo: con una llamada viendo la imagen de espera en
    // otro formato no se inicia.
    idle_output::check_start(state, format)?;
    // Validar también el modelo antes de retirar una sesión que funciona.
    let model = match source_kind {
        SourceKind::Camera => Some(resolve_model(model_id)?),
        SourceKind::Veadotube => None,
    };
    let previous = state
        .service
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .take();
    // La salida de un servicio anterior (uno que terminó por un error) vuelve
    // al reposo hasta que el nuevo la reciba.
    if let Some(previous) = previous {
        state
            .engine
            .lock()
            .map_err(|_| "No se pudo leer el estado del motor")?
            .state = EngineState::Stopping;
        let output = previous.stop();
        idle_output::resume(app, state, output);
    }
    let starting_status = {
        let mut engine = state
            .engine
            .lock()
            .map_err(|_| "No se pudo bloquear el estado del motor")?;
        state.standby.store(false, Ordering::Release);
        engine.standby = false;
        engine.state = EngineState::Starting;
        engine.source = source_kind;
        engine.selected_camera = (!camera_path.is_empty()).then(|| camera_path.clone());
        engine.virtual_camera = Some(virtual_camera.clone());
        engine.camera_connected = false;
        engine.consumer_connected = false;
        engine.consumer_app = None;
        engine.resting = false;
        engine.fps = 0;
        engine.latency = StageLatencies::default();
        engine.message = match &model {
            Some((_, descriptor, _)) => format!("Cargando {}…", descriptor.name),
            None => "Buscando veadotube…".to_string(),
        };
        engine.clone()
    };
    publish_engine_status(app, state, &starting_status);
    let fail = |error: String| {
        if let Ok(mut engine) = state.engine.lock() {
            engine.state = EngineState::Error;
            engine.message = error.clone();
            let status = engine.clone();
            drop(engine);
            publish_engine_status(app, state, &status);
        }
        error
    };
    let (source, backend) = match &model {
        Some((_, descriptor, model_path)) => {
            let loaded = match LoadedModel::load(
                descriptor.clone(),
                model_path,
                maski_linux::cuda_available(),
            ) {
                Ok(model) => model,
                Err(error) => return Err(fail(error)),
            };
            let backend = format!("{} · {}", descriptor.name, loaded.backend);
            (
                SourceConfig::Camera(Box::new(CameraConfig {
                    camera_path: camera_path.clone(),
                    model: loaded,
                })),
                backend,
            )
        }
        None => (
            SourceConfig::Veadotube(VeadotubeConfig::default()),
            VEADOTUBE_BACKEND.to_string(),
        ),
    };
    // Con el modelo ya cargado: la imagen de espera se congela lo menos posible.
    let device = idle_output::claim(app, state, &virtual_camera, format).map_err(fail)?;
    let service = match service::start(ServiceConfig {
        output: OutputConfig {
            device,
            virtual_camera_path: virtual_camera.clone(),
            width,
            height,
            fps,
            settings: Arc::clone(&state.settings),
            engine: Arc::clone(&state.engine),
            preview: Arc::clone(&state.preview),
            standby: Arc::clone(&state.standby),
            app: Some(app.clone()),
        },
        source,
    }) {
        Ok(service) => service,
        Err(error) => {
            let service::StartError { message, output } = *error;
            idle_output::resume(app, state, output);
            return Err(fail(message));
        }
    };
    *state
        .service
        .lock()
        .map_err(|_| "No se pudo guardar el pipeline")? = Some(service);
    if let Some((model_id, _, _)) = &model {
        let _ = models::activate(model_id);
    }
    let mut engine = state
        .engine
        .lock()
        .map_err(|_| "No se pudo bloquear el estado del motor")?;
    engine.state = EngineState::Running;
    engine.backend = backend;
    if source_kind == SourceKind::Camera {
        engine.message = if engine.consumer_connected {
            format!("Cámara virtual en uso · {virtual_camera}")
        } else {
            format!("Efectos publicados en {virtual_camera} · esperando consumidor")
        };
    }
    let status = engine.clone();
    drop(engine);
    publish_engine_status(app, state, &status);
    Ok(status)
}

#[tauri::command]
pub async fn stop_engine(app: AppHandle) -> Result<EngineStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        stop_engine_impl(&app, &state).inspect_err(|error| crate::diagnostics::record_error(error))
    })
    .await
    .map_err(|error| format!("La detención del motor se interrumpió: {error}"))?
}

pub(crate) fn stop_engine_impl(app: &AppHandle, state: &AppState) -> Result<EngineStatus, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    stop_engine_locked(app, state, true)
}

/// «Salir»: detiene el motor y cierra también la cámara virtual en reposo.
pub(crate) fn quit_impl(app: &AppHandle, state: &AppState) -> Result<(), String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    stop_engine_locked(app, state, false)?;
    idle_output::close(state);
    Ok(())
}

/// `rest`: la cámara virtual queda en reposo con la imagen de espera; sin él
/// (al salir) se cierra.
fn stop_engine_locked(
    app: &AppHandle,
    state: &AppState,
    rest: bool,
) -> Result<EngineStatus, String> {
    let stopping_status = {
        let mut engine = state
            .engine
            .lock()
            .map_err(|_| "No se pudo bloquear el estado del motor")?;
        engine.state = EngineState::Stopping;
        engine.message = "Deteniendo pipeline nativo…".to_string();
        engine.clone()
    };
    publish_engine_status(app, state, &stopping_status);
    let service = state
        .service
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .take();
    let output = service.and_then(service::ServiceHandle::stop);
    let resting = rest && idle_output::resume(app, state, output);
    let mut engine = state
        .engine
        .lock()
        .map_err(|_| "No se pudo bloquear el estado del motor")?;
    state.standby.store(false, Ordering::Release);
    engine.standby = false;
    engine.state = EngineState::Idle;
    engine.camera_connected = false;
    engine.consumer_connected = false;
    engine.consumer_app = None;
    engine.resting = false;
    engine.fps = 0;
    engine.latency = StageLatencies::default();
    engine.backend = "NoopSegmenter".to_string();
    engine.message = if resting {
        idle_output::idle_message(false)
    } else {
        "Motor detenido".to_string()
    };
    let status = engine.clone();
    drop(engine);
    publish_engine_status(app, state, &status);
    Ok(status)
}

#[tauri::command]
pub fn list_models() -> Result<Vec<ModelDescriptor>, String> {
    models::registry()
}

#[tauri::command]
pub async fn download_model(
    model_id: String,
    license_accepted: bool,
    app: AppHandle,
) -> Result<ModelDescriptor, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _download = state
            .model_download
            .try_lock()
            .map_err(|_| "Ya hay una descarga de modelo en curso")?;
        let result = models::download(&model_id, license_accepted, |progress| {
            let _ = app.emit("model-download-progress", progress);
        })
        .and_then(|_| {
            // La red no retiene el ciclo de vida; sólo la activación del manifest.
            let _operation = state
                .engine_operation
                .lock()
                .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
            models::activate(&model_id)
        });
        result.inspect_err(|error| crate::diagnostics::record_error(error))
    })
    .await
    .map_err(|error| format!("La descarga del modelo se interrumpió: {error}"))?
}

#[tauri::command]
pub fn get_recent_errors() -> Vec<crate::diagnostics::ErrorRecord> {
    crate::diagnostics::recent_errors()
}

#[tauri::command]
pub async fn export_diagnostics(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let engine = state.engine.lock().map_err(|_| "No se pudo leer el estado del motor")?.clone();
        let report = serde_json::to_string_pretty(&serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "architecture": std::env::consts::ARCH,
            "kernel": fs::read_to_string("/proc/sys/kernel/osrelease").ok().map(|value| value.trim().to_owned()),
            "capturedAtMs": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "system": system_status(),
            "engine": engine,
            "recentErrors": crate::diagnostics::recent_errors(),
        })).map_err(|error| format!("No se pudo serializar el diagnóstico: {error}"))?;
        let directory = app.path().download_dir().map_err(|error| format!("No se pudo localizar Descargas: {error}"))?;
        fs::create_dir_all(&directory).map_err(|error| format!("No se pudo abrir Descargas: {error}"))?;
        let path = write_diagnostic_report(&directory, &report)?;
        Ok(path.to_string_lossy().into_owned())
    }).await.map_err(|error| format!("La exportación se interrumpió: {error}"))?
}

fn write_diagnostic_report(directory: &Path, report: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = directory.join(format!("maski-diagnostico-{timestamp}.json"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("No se pudo crear el diagnóstico: {error}"))?;
    if let Err(error) = file.write_all(report.as_bytes()) {
        let _ = fs::remove_file(&path);
        return Err(format!("No se pudo guardar el diagnóstico: {error}"));
    }
    Ok(path)
}

/// Nombre del backend en el estado cuando la fuente es veadotube.
const VEADOTUBE_BACKEND: &str = "veadotube";

/// Elige la fuente. Con el motor en marcha cambia en caliente sin cerrar la
/// cámara virtual; si no, se usa al iniciar.
#[tauri::command]
pub async fn set_source(
    source: SourceKind,
    camera_path: String,
    model_id: Option<String>,
    app: AppHandle,
) -> Result<EngineStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        set_source_impl(&app, &state, source, camera_path, model_id)
            .inspect_err(|error| crate::diagnostics::record_error(error))
    })
    .await
    .map_err(|error| format!("El cambio de fuente se interrumpió: {error}"))?
}

fn set_source_impl(
    app: &AppHandle,
    state: &AppState,
    source: SourceKind,
    camera_path: String,
    model_id: Option<String>,
) -> Result<EngineStatus, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    set_source_locked(app, state, source, camera_path, model_id)
}

/// Aplica la fuente de un perfil y deja su expresión pendiente hasta la
/// primera lista de estados de veadotube (ver `prefer_expression`).
#[tauri::command]
pub async fn apply_profile_source(
    source: SourceKind,
    camera_path: String,
    model_id: Option<String>,
    expression: Option<PreferredExpression>,
    app: AppHandle,
) -> Result<EngineStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .engine_operation
            .lock()
            .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
        let status = set_source_locked(&app, &state, source, camera_path, model_id)
            .inspect_err(|error| crate::diagnostics::record_error(error))?;
        prefer_expression(&state, source, expression.as_ref());
        Ok(status)
    })
    .await
    .map_err(|error| format!("El cambio de fuente se interrumpió: {error}"))?
}

/// La bandeja sólo cambia la fuente: vuelve a la cámara con la cámara y el
/// modelo del perfil activo y guarda la elección en él, como el autoguardado
/// de la ventana.
pub(crate) fn set_tray_source_impl(
    app: &AppHandle,
    state: &AppState,
    source: SourceKind,
) -> Result<EngineStatus, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    let profile = preferences::last_active(app).ok();
    let selected_camera = state
        .engine
        .lock()
        .map_err(|_| "No se pudo leer el estado del motor")?
        .selected_camera
        .clone();
    let (camera_path, model_id) = tray_source_camera(profile.as_ref(), selected_camera);
    let result = set_source_locked(app, state, source, camera_path, model_id);
    if result.is_ok()
        && profile.is_some()
        && let Err(error) = preferences::save_last_active_source(app, source)
    {
        crate::diagnostics::record_error(&error);
    }
    result.inspect_err(|error| crate::diagnostics::record_error(error))
}

/// Cámara y modelo para volver a la cámara desde la bandeja: los del perfil
/// activo o, sin perfil, la cámara en uso y el modelo activo.
fn tray_source_camera(
    profile: Option<&CameraProfile>,
    selected_camera: Option<String>,
) -> (String, Option<String>) {
    match profile {
        Some(profile) => (profile.camera_path.clone(), Some(profile.model_id.clone())),
        None => (selected_camera.unwrap_or_default(), None),
    }
}

fn set_source_locked(
    app: &AppHandle,
    state: &AppState,
    source: SourceKind,
    camera_path: String,
    model_id: Option<String>,
) -> Result<EngineStatus, String> {
    let current = *state
        .source
        .lock()
        .map_err(|_| "No se pudo leer la fuente elegida")?;
    let running = state
        .service
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .is_some();
    if running && current != source {
        // El modelo se carga aquí, fuera del servicio, como al cambiar de modelo.
        let (config, backend, model_id) = match source {
            SourceKind::Camera => {
                validate_camera(&camera_path)?;
                let (model_id, descriptor, model_path) = resolve_model(model_id)?;
                let loaded = LoadedModel::load(
                    descriptor.clone(),
                    &model_path,
                    maski_linux::cuda_available(),
                )?;
                let backend = format!("{} · {}", descriptor.name, loaded.backend);
                (
                    SourceConfig::Camera(Box::new(CameraConfig {
                        camera_path: camera_path.clone(),
                        model: loaded,
                    })),
                    backend,
                    Some(model_id),
                )
            }
            SourceKind::Veadotube => (
                SourceConfig::Veadotube(VeadotubeConfig::default()),
                VEADOTUBE_BACKEND.to_string(),
                None,
            ),
        };
        let switch = state
            .service
            .lock()
            .map_err(|_| "No se pudo acceder al pipeline")?
            .as_ref()
            .ok_or("El pipeline se detuvo durante el cambio de fuente")?
            .set_source(config)?;
        // Si la nueva no arranca sigue la actual y la elección no cambia.
        switch.wait()?;
        if let Some(model_id) = model_id {
            let _ = models::activate(&model_id);
        }
        if let Ok(mut engine) = state.engine.lock() {
            engine.backend = backend;
            if source == SourceKind::Camera {
                engine.selected_camera = Some(camera_path);
            }
        }
    }
    *state
        .source
        .lock()
        .map_err(|_| "No se pudo guardar la fuente elegida")? = source;
    // El video ya cambió: sin expresiones, la fuente funciona igual.
    if let Err(error) = sync_veadotube_client(app, state, source) {
        crate::diagnostics::record_error(&error);
    }
    let status = {
        let mut engine = state
            .engine
            .lock()
            .map_err(|_| "No se pudo bloquear el estado del motor")?;
        engine.source = source;
        engine.clone()
    };
    publish_engine_status(app, state, &status);
    Ok(status)
}

/// La expresión de un perfil con la fuente veadotube: el cliente la pone con
/// la primera lista de estados si existe en el avatar y, si no, lo avisa.
/// Sin expresión olvida la pendiente de otro perfil. Con la cámara no hay
/// cliente.
fn prefer_expression(
    state: &AppState,
    source: SourceKind,
    expression: Option<&PreferredExpression>,
) {
    if source != SourceKind::Veadotube {
        return;
    }
    let result = match state.veadotube.lock() {
        Ok(client) => client.as_ref().map_or(Ok(()), |client| {
            client.prefer_state(
                expression
                    .map(|preferred| (preferred.group.as_str(), preferred.expression.as_str())),
            )
        }),
        Err(_) => Err("No se pudo acceder al cliente de veadotube".into()),
    };
    if let Err(error) = result {
        crate::diagnostics::record_error(&error);
    }
}

/// Arranca el cliente de la API de veadotube con esa fuente, con o sin el
/// motor en marcha, y lo suelta con la cámara. Cada cambio llega a la
/// interfaz como `veadotube-expressions-changed`.
fn sync_veadotube_client(
    app: &AppHandle,
    state: &AppState,
    source: SourceKind,
) -> Result<(), String> {
    let mut client = state
        .veadotube
        .lock()
        .map_err(|_| "No se pudo acceder al cliente de veadotube")?;
    match source {
        SourceKind::Veadotube if client.is_none() => {
            let events = app.clone();
            *client = Some(VeadotubeClient::start(
                veadotube::instances_directory(),
                move |snapshot| {
                    let _ = events.emit(
                        "veadotube-expressions-changed",
                        veadotube_client::expressions(Some(snapshot)),
                    );
                },
            )?);
        }
        SourceKind::Veadotube => {}
        SourceKind::Camera => {
            // Soltarlo espera a su hilo: fuera del bloqueo.
            let previous = client.take();
            drop(client);
            if previous.is_some() {
                drop(previous);
                let _ = app.emit(
                    "veadotube-expressions-changed",
                    veadotube_client::expressions(None),
                );
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub fn get_veadotube_expressions(
    state: State<'_, AppState>,
) -> Result<VeadotubeExpressions, String> {
    let client = state
        .veadotube
        .lock()
        .map_err(|_| "No se pudo acceder al cliente de veadotube")?;
    let snapshot = client.as_ref().map(VeadotubeClient::snapshot);
    Ok(veadotube_client::expressions(snapshot.as_ref()))
}

/// Pone una expresión en veadotube; el cambio llega por el evento al
/// confirmarlo veadotube (~100 ms).
#[tauri::command]
pub fn set_veadotube_expression(
    group: String,
    expression: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let client = state
        .veadotube
        .lock()
        .map_err(|_| "No se pudo acceder al cliente de veadotube")?;
    client
        .as_ref()
        .ok_or("Elige la fuente veadotube para cambiar su expresión")?
        .set_state(&group, &expression)
        .inspect_err(|error| crate::diagnostics::record_error(error))
}

#[tauri::command]
pub async fn select_model(model_id: String, app: AppHandle) -> Result<ModelDescriptor, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        select_model_impl(&state, &model_id)
            .inspect_err(|error| crate::diagnostics::record_error(error))
    })
    .await
    .map_err(|error| format!("El cambio de modelo se interrumpió: {error}"))?
}

fn select_model_impl(state: &AppState, model_id: &str) -> Result<ModelDescriptor, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    let descriptor = models::descriptor(model_id)?;
    let path = models::model_path(model_id)?;
    // Con veadotube no se crea ninguna sesión ONNX: el modelo activo se carga
    // al volver a la cámara.
    if *state
        .source
        .lock()
        .map_err(|_| "No se pudo leer la fuente elegida")?
        == SourceKind::Veadotube
    {
        return models::activate(model_id);
    }
    let loaded = LoadedModel::load(descriptor, &path, maski_linux::cuda_available())?;
    if let Some(service) = state
        .service
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .as_ref()
    {
        service.swap_model(loaded)?;
    }
    models::activate(model_id)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessingOptionsRequest {
    mode: String,
    color: String,
    blur_strength: u8,
    detection_sensitivity: u8,
    edge_softness: u8,
    #[serde(default = "default_temporal_smoothing")]
    temporal_smoothing: u8,
    #[serde(default = "default_tone")]
    brightness: u8,
    #[serde(default = "default_tone")]
    contrast: u8,
    background_id: Option<String>,
    #[serde(default)]
    standby_background_id: Option<String>,
    #[serde(default)]
    video_resolution: VideoResolution,
    #[serde(default = "preferences::default_standby_video_resolution")]
    standby_video_resolution: VideoResolution,
    #[serde(default)]
    mirror_composition: bool,
    #[serde(default)]
    mirror_camera: bool,
    #[serde(default)]
    mirror_background: bool,
    #[serde(default)]
    mirror_standby_background: bool,
    #[serde(default)]
    prioritize_frame_rate: bool,
    #[serde(default)]
    segmentation_quality: SegmentationQuality,
    #[serde(default)]
    camera_brightness_mode: CameraBrightnessMode,
    #[serde(default = "default_camera_brightness")]
    camera_brightness: u8,
}

impl From<&CameraProfile> for ProcessingOptionsRequest {
    fn from(profile: &CameraProfile) -> Self {
        Self {
            mode: profile.mode.clone(),
            color: profile.color.clone(),
            blur_strength: profile.blur_strength,
            detection_sensitivity: profile.detection_sensitivity,
            edge_softness: profile.edge_softness,
            temporal_smoothing: profile.temporal_smoothing,
            brightness: profile.brightness,
            contrast: profile.contrast,
            background_id: profile.background_id.clone(),
            standby_background_id: profile.standby_background_id.clone(),
            video_resolution: profile.video_resolution,
            standby_video_resolution: profile.standby_video_resolution,
            mirror_composition: profile.mirror_composition,
            mirror_camera: profile.mirror_camera,
            mirror_background: profile.mirror_background,
            mirror_standby_background: profile.mirror_standby_background,
            prioritize_frame_rate: profile.prioritize_frame_rate,
            segmentation_quality: profile.segmentation_quality,
            camera_brightness_mode: profile.camera_brightness_mode,
            camera_brightness: profile.camera_brightness,
        }
    }
}

fn default_tone() -> u8 {
    100
}

fn default_temporal_smoothing() -> u8 {
    65
}

fn default_camera_brightness() -> u8 {
    50
}

fn camera_brightness_setting(mode: CameraBrightnessMode, percent: u8) -> CameraBrightnessSetting {
    match mode {
        CameraBrightnessMode::Camera => CameraBrightnessSetting::Unchanged,
        CameraBrightnessMode::Manual => CameraBrightnessSetting::Manual(percent.min(100)),
        CameraBrightnessMode::Auto => CameraBrightnessSetting::Automatic,
    }
}

fn parse_color(value: &str) -> Result<[u8; 3], String> {
    let value = value.strip_prefix('#').unwrap_or(value);
    if value.len() != 6 {
        return Err("El color debe tener formato #RRGGBB".into());
    }
    Ok([
        u8::from_str_radix(&value[0..2], 16).map_err(|_| "Color inválido")?,
        u8::from_str_radix(&value[2..4], 16).map_err(|_| "Color inválido")?,
        u8::from_str_radix(&value[4..6], 16).map_err(|_| "Color inválido")?,
    ])
}

const MINI_SIZE: tauri::LogicalSize<f64> = tauri::LogicalSize::new(380.0, 460.0);
/// Con veadotube caben también dos filas de expresiones.
const MINI_AVATAR_SIZE: tauri::LogicalSize<f64> = tauri::LogicalSize::new(380.0, 550.0);
/// Como `minWidth` y `minHeight` de `tauri.conf.json`.
const MIN_SIZE: tauri::LogicalSize<f64> = tauri::LogicalSize::new(960.0, 640.0);

/// El siguiente JPEG de la vista previa, sin base64 ni JSON; vacío si no llega
/// ninguno en un segundo.
#[tauri::command]
pub async fn next_preview_frame(app: AppHandle) -> Result<tauri::ipc::Response, String> {
    let preview = Arc::clone(&app.state::<AppState>().preview);
    tauri::async_runtime::spawn_blocking(move || {
        tauri::ipc::Response::new(
            preview
                .next(std::time::Duration::from_secs(1))
                .unwrap_or_default(),
        )
    })
    .await
    .map_err(|error| format!("La vista previa se interrumpió: {error}"))
}

/// Minimiza la ventana y detiene su vista previa. Wayland no avisa de que una
/// ventana está minimizada, así que se hace desde aquí.
#[tauri::command]
pub fn minimize_window(app: AppHandle, window: tauri::WebviewWindow) -> Result<(), String> {
    window
        .minimize()
        .map_err(|error| format!("No se pudo minimizar la ventana: {error}"))?;
    crate::tray::set_window_visible(&app, false);
    Ok(())
}

/// Tamaño al cambiar de origen en modo mini; `None` si la persona lo cambió.
fn mini_size_for_source(
    current: tauri::LogicalSize<f64>,
    avatar: bool,
) -> Option<tauri::LogicalSize<f64>> {
    let (from, to) = if avatar {
        (MINI_SIZE, MINI_AVATAR_SIZE)
    } else {
        (MINI_AVATAR_SIZE, MINI_SIZE)
    };
    let untouched =
        (current.width - from.width).abs() < 2.0 && (current.height - from.height).abs() < 2.0;
    untouched.then_some(to)
}

/// Encoge la ventana al modo mini o le devuelve el tamaño anterior. En modo
/// mini, otra llamada ajusta el alto al origen (`avatar`: veadotube). Wayland
/// puede ignorar «siempre encima»: lo decide el escritorio.
#[tauri::command]
pub fn set_mini_window(
    enabled: bool,
    avatar: bool,
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> Result<(), String> {
    let mut previous = state
        .window_before_mini
        .lock()
        .map_err(|_| "No se pudo leer el tamaño de la ventana")?;
    let failed = |error: tauri::Error| format!("No se pudo cambiar la ventana: {error}");
    if enabled == previous.is_some() {
        if enabled {
            let scale = window.scale_factor().map_err(failed)?;
            let size = window.inner_size().map_err(failed)?.to_logical(scale);
            if let Some(size) = mini_size_for_source(size, avatar) {
                window.set_size(size).map_err(failed)?;
            }
        }
        return Ok(());
    }
    if enabled {
        let maximized = window.is_maximized().unwrap_or(false);
        if maximized {
            window.unmaximize().map_err(failed)?;
        }
        let scale = window.scale_factor().map_err(failed)?;
        let size = window.inner_size().map_err(failed)?.to_logical(scale);
        window.set_min_size(Some(MINI_SIZE)).map_err(failed)?;
        window
            .set_size(if avatar { MINI_AVATAR_SIZE } else { MINI_SIZE })
            .map_err(failed)?;
        let _ = window.set_always_on_top(true);
        *previous = Some((size, maximized));
    } else if let Some((size, maximized)) = previous.take() {
        let _ = window.set_always_on_top(false);
        window.set_size(size).map_err(failed)?;
        window.set_min_size(Some(MIN_SIZE)).map_err(failed)?;
        if maximized {
            window.maximize().map_err(failed)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn set_processing_options(
    options: ProcessingOptionsRequest,
    app: AppHandle,
) -> Result<(), String> {
    let revision = app
        .state::<AppState>()
        .options_revision
        .fetch_add(1, Ordering::AcqRel)
        + 1;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        apply_processing_options(options, &app, &state, revision)
    })
    .await
    .map_err(|error| format!("La actualización de efectos se interrumpió: {error}"))?
}

fn apply_processing_options(
    options: ProcessingOptionsRequest,
    app: &AppHandle,
    state: &AppState,
    revision: u64,
) -> Result<(), String> {
    let prepared = prepare_processing_options(options, app, state);
    commit_processing_options(state, revision, prepared)
}

fn commit_processing_options(
    state: &AppState,
    revision: u64,
    prepared: Result<NativeEffectSettings, String>,
) -> Result<(), String> {
    let mut settings = state
        .settings
        .write()
        .map_err(|_| "No se pudieron actualizar los efectos")?;
    // Una decodificación lenta no debe sobrescribir un ajuste posterior.
    if revision != state.options_revision.load(Ordering::Acquire) {
        return Ok(());
    }
    *settings = prepared?;
    Ok(())
}

fn prepare_processing_options(
    options: ProcessingOptionsRequest,
    app: &AppHandle,
    state: &AppState,
) -> Result<NativeEffectSettings, String> {
    let background = match options.mode.as_str() {
        "transparent" => BackgroundSource::Transparent,
        "blur" => BackgroundSource::Blur,
        "color" => BackgroundSource::Color(parse_color(&options.color)?),
        "image" => load_background_source(
            options
                .background_id
                .as_deref()
                .ok_or("Selecciona una imagen de fondo")?,
            BackgroundLibrary::Background,
            options.video_resolution,
            app,
            state,
        )?,
        _ => return Err(format!("Modo de fondo desconocido: {}", options.mode)),
    };
    let standby_background = match options.standby_background_id.as_deref() {
        Some(id) => load_background_source(
            id,
            BackgroundLibrary::Standby,
            options.standby_video_resolution,
            app,
            state,
        )?,
        None => BackgroundSource::Color([23, 25, 35]),
    };
    Ok(NativeEffectSettings {
        background,
        standby_background,
        blur_strength: options.blur_strength.min(100),
        detection_sensitivity: options.detection_sensitivity.min(100),
        edge_softness: options.edge_softness.min(100),
        temporal_smoothing: options.temporal_smoothing.min(100),
        brightness: options.brightness.clamp(50, 150),
        contrast: options.contrast.clamp(50, 150),
        mirror_composition: options.mirror_composition,
        mirror_camera: options.mirror_camera,
        mirror_background: options.mirror_background,
        mirror_standby_background: options.mirror_standby_background,
        prioritize_frame_rate: options.prioritize_frame_rate,
        quality: options.segmentation_quality,
        camera_brightness: camera_brightness_setting(
            options.camera_brightness_mode,
            options.camera_brightness,
        ),
    })
}

/// Cada id se busca sólo en su biblioteca: uno de la otra no existe para él.
fn load_background_source(
    id: &str,
    library: BackgroundLibrary,
    resolution: VideoResolution,
    app: &AppHandle,
    state: &AppState,
) -> Result<BackgroundSource, String> {
    let directory = background_directory(app, library)?;
    if Path::new(id)
        .extension()
        .is_some_and(|extension| extension == VIDEO_EXTENSION)
    {
        let id = safe_background_id(id)?;
        let mut source = VideoSource::load(&directory.join(id))?;
        source.preferred_height = resolution.preferred_height();
        Ok(BackgroundSource::Video(Arc::new(source)))
    } else {
        let image = state
            .backgrounds
            .lock()
            .map_err(|_| "No se pudo acceder a la caché de fondos")?
            .load(&directory, id)?;
        Ok(BackgroundSource::Image(image))
    }
}

#[tauri::command]
pub async fn set_standby(enabled: bool, app: AppHandle) -> Result<EngineStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state
            .engine_operation
            .lock()
            .map_err(|_| "No se pudo pausar el motor")?;
        set_standby_locked(&app, &state, Some(enabled))
    })
    .await
    .map_err(|error| format!("La pausa se interrumpió: {error}"))?
}

pub(crate) fn toggle_standby_impl(
    app: &AppHandle,
    state: &AppState,
) -> Result<EngineStatus, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo pausar el motor")?;
    set_standby_locked(app, state, None)
}

fn set_standby_locked(
    app: &AppHandle,
    state: &AppState,
    enabled: Option<bool>,
) -> Result<EngineStatus, String> {
    let mut engine = state
        .engine
        .lock()
        .map_err(|_| "No se pudo leer el estado del motor")?;
    if engine.state != EngineState::Running {
        return Err("Inicia la cámara antes de pausarla".into());
    }
    engine.standby = enabled.unwrap_or(!engine.standby);
    state.standby.store(engine.standby, Ordering::Release);
    engine.message = if engine.standby {
        "En espera · cámara virtual activa con el fondo de pausa".into()
    } else {
        "Cámara reanudada · efectos activos".into()
    };
    let status = engine.clone();
    drop(engine);
    publish_engine_status(app, state, &status);
    Ok(status)
}

#[tauri::command]
pub fn get_preferences(app: AppHandle) -> Result<PreferencesStore, String> {
    preferences::load(&app)
}

/// El submenú «Perfil» de la bandeja sigue a la lista, los nombres y el
/// activo; un autoguardado que no los cambia no lo toca.
#[tauri::command]
pub fn save_profile(
    profile: CameraProfile,
    startup: Option<bool>,
    app: AppHandle,
) -> Result<PreferencesStore, String> {
    let store = preferences::save(&app, profile, startup)?;
    crate::tray::refresh_profiles(&app);
    Ok(store)
}

#[tauri::command]
pub fn reorder_profiles(ids: Vec<String>, app: AppHandle) -> Result<PreferencesStore, String> {
    let store = preferences::reorder(&app, &ids)?;
    crate::tray::refresh_profiles(&app);
    Ok(store)
}

#[tauri::command]
pub fn delete_profile(profile_id: String, app: AppHandle) -> Result<PreferencesStore, String> {
    let store = preferences::delete(&app, &profile_id)?;
    crate::tray::refresh_profiles(&app);
    Ok(store)
}

/// El submenú «Perfil» de la bandeja: como el selector de la ventana, sin
/// arrancar ni detener nada. Aplica los ajustes, los fondos, la fuente y la
/// expresión del perfil (con el motor en marcha, en caliente y sin cerrar la
/// cámara virtual); modelo, resolución y FPS cuentan al siguiente Iniciar.
/// La ventana lo sigue con `profile-selected` sin volver a cambiar la fuente.
pub(crate) fn select_tray_profile_impl(
    app: &AppHandle,
    state: &AppState,
    profile_id: &str,
) -> Result<(), String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    let (store, profile) = preferences::select(app, profile_id)
        .inspect_err(|error| crate::diagnostics::record_error(error))?;
    // Queda elegido aunque falle un fondo o la fuente, como en la ventana: el
    // perfil conserva su fuente y la ventana muestra el error del fondo.
    let revision = state.options_revision.fetch_add(1, Ordering::AcqRel) + 1;
    let options = apply_profile_options(app, state, &profile, revision);
    let source = set_source_locked(
        app,
        state,
        profile.source,
        profile.camera_path.clone(),
        Some(profile.model_id.clone()),
    );
    if source.is_ok() {
        prefer_expression(state, profile.source, profile.expression.as_ref());
    }
    let _ = app.emit("profile-selected", &store);
    options
        .and(source.map(|_| ()))
        .inspect_err(|error| crate::diagnostics::record_error(error))
}

/// Una app abrió la cámara: aplica el perfil que la tiene asignada, igual que
/// elegirlo en la bandeja. Al cerrarla (`None`) el perfil se queda puesto. Una
/// vez por apertura: reiniciar el motor no deshace lo que se eligió a mano.
pub(crate) fn follow_application(app: &AppHandle, application: Option<String>) {
    {
        let state = app.state::<AppState>();
        let Ok(mut followed) = state.followed_app.lock() else {
            return;
        };
        if *followed == application {
            return;
        }
        followed.clone_from(&application);
    }
    let Some(application) = application else {
        return;
    };
    let app = app.clone();
    // Cambiar de fuente puede reiniciar el motor, y con él el hilo que avisa.
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let wanted = match preferences::load(&app) {
            Ok(store) => store
                .profile_for_app(&application)
                .map(|profile| profile.id.clone()),
            Err(error) => {
                crate::diagnostics::record_error(&error);
                None
            }
        };
        // Los errores ya quedan en el diagnóstico y la ventana los muestra.
        if let Some(profile_id) = wanted {
            let _ = select_tray_profile_impl(&app, &state, &profile_id);
            crate::tray::reload_profiles(&app, &state);
        }
    });
}

pub(crate) fn start_last_profile_impl(
    app: &AppHandle,
    state: &AppState,
) -> Result<EngineStatus, String> {
    let _operation = state
        .engine_operation
        .lock()
        .map_err(|_| "No se pudo acceder a las operaciones del motor")?;
    let active = matches!(
        state
            .engine
            .lock()
            .map_err(|_| "No se pudo leer el estado del motor")?
            .state,
        EngineState::Starting | EngineState::Running | EngineState::Stopping
    );
    if active {
        return state
            .engine
            .lock()
            .map(|engine| engine.clone())
            .map_err(|_| "No se pudo leer el estado del motor".into());
    }
    let result = start_last_profile_locked(app, state);
    // Publicar el error antes de liberar la operación; una petición posterior
    // no debe recibir un Error tardío de la bandeja.
    if let Err(error) = &result
        && let Ok(mut engine) = state.engine.lock()
    {
        engine.state = EngineState::Error;
        engine.resting = false;
        engine.fps = 0;
        engine.message = error.clone();
        let status = engine.clone();
        drop(engine);
        publish_engine_status(app, state, &status);
    }
    result
}

/// Ajustes y fondos de un perfil, como si la ventana los enviara con
/// `revision`.
pub(crate) fn apply_profile_options(
    app: &AppHandle,
    state: &AppState,
    profile: &CameraProfile,
    revision: u64,
) -> Result<(), String> {
    apply_processing_options(
        ProcessingOptionsRequest::from(profile),
        app,
        state,
        revision,
    )
}

fn start_last_profile_locked(app: &AppHandle, state: &AppState) -> Result<EngineStatus, String> {
    let profile = preferences::last_active(app)?;
    let revision = state.options_revision.fetch_add(1, Ordering::AcqRel) + 1;
    apply_profile_options(app, state, &profile, revision)?;
    // Como al aplicar el perfil en la ventana: su fuente y su expresión.
    // Con el motor detenido sólo se elige la fuente.
    set_source_locked(
        app,
        state,
        profile.source,
        profile.camera_path.clone(),
        Some(profile.model_id.clone()),
    )?;
    prefer_expression(state, profile.source, profile.expression.as_ref());
    start_engine_locked(
        app,
        state,
        profile.camera_path,
        profile.fps,
        profile.width,
        profile.height,
        Some(profile.model_id),
    )
}

fn publish_engine_status(app: &AppHandle, state: &AppState, status: &EngineStatus) {
    if status.state == EngineState::Error {
        crate::diagnostics::record_error(&status.message);
    }
    crate::tray::sync_tray(app, state, status);
    let _ = app.emit("engine-status-changed", status);
}

fn missing_virtual_camera() -> String {
    let label = maski_linux::virtual_camera_label();
    if maski_linux::v4l2loopback_loaded() {
        format!(
            "v4l2loopback está cargado, pero ningún dispositivo se llama «{label}». Recárgalo con: {}",
            virtual_camera_command(true)
        )
    } else {
        format!(
            "No se encontró «{label}». Carga v4l2loopback con: {}",
            virtual_camera_command(false)
        )
    }
}

fn virtual_camera_command(reload: bool) -> String {
    if reload {
        "sudo ./scripts/load-virtual-camera.sh --reload".to_string()
    } else {
        "sudo ./scripts/load-virtual-camera.sh".to_string()
    }
}

/// Recargar elimina también otras cámaras de v4l2loopback; sólo se propone
/// cuando el módulo ya está cargado sin la salida de Maski o sin exclusive_caps.
#[tauri::command]
pub fn get_virtual_camera_command() -> String {
    let reload = maski_linux::v4l2loopback_loaded()
        && maski_linux::maski_virtual_camera()
            .is_none_or(|path| maski_linux::virtual_camera_exclusive_caps(&path) == Ok(false));
    virtual_camera_command(reload)
}

/// Abrir Maski al iniciar sesión, en la bandeja (ver `autostart`).
#[tauri::command]
pub fn get_autostart() -> Result<AutostartStatus, String> {
    let (directory, executable) = autostart::environment()?;
    autostart::status(&directory, &executable)
}

/// Activar escribe el autoarranque con el ejecutable en uso; desactivar lo
/// borra.
#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<AutostartStatus, String> {
    let (directory, executable) = autostart::environment()?;
    autostart::set(&directory, &executable, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_height_follows_the_source_unless_resized() {
        assert_eq!(
            mini_size_for_source(MINI_SIZE, true),
            Some(MINI_AVATAR_SIZE)
        );
        assert_eq!(
            mini_size_for_source(MINI_AVATAR_SIZE, false),
            Some(MINI_SIZE)
        );
        assert_eq!(mini_size_for_source(MINI_AVATAR_SIZE, true), None);
        let resized = tauri::LogicalSize::new(420.0, 500.0);
        assert_eq!(mini_size_for_source(resized, true), None);
        assert_eq!(mini_size_for_source(resized, false), None);
    }

    #[test]
    fn import_accepts_binary_bytes_and_encoded_names_without_json_arrays() {
        use tauri::ipc::InvokeBody;
        let raw = InvokeBody::Raw(vec![1, 2, 3]);
        let (name, bytes) = parse_background_upload(&raw, "Fondo%20a%C3%B1o.png").unwrap();
        assert_eq!(name, "Fondo año.png");
        assert_eq!(bytes, [1, 2, 3]);
        assert!(
            parse_background_upload(&InvokeBody::Json(serde_json::json!([1, 2, 3])), "test.png")
                .is_err()
        );
        assert!(parse_background_upload(&InvokeBody::Raw(Vec::new()), "test.png").is_err());
        assert!(parse_background_upload(&raw, "%FF").is_err());
        assert!(parse_background_upload(&raw, "").is_err());
        assert!(
            parse_background_upload(
                &InvokeBody::Raw(vec![0; crate::background_library::MAX_BACKGROUND_BYTES + 1]),
                "test.png"
            )
            .is_err()
        );
    }

    #[test]
    fn a_slow_old_background_cannot_replace_newer_effects_or_errors() {
        let state = AppState::default();
        let old = state.options_revision.fetch_add(1, Ordering::AcqRel) + 1;
        let latest = state.options_revision.fetch_add(1, Ordering::AcqRel) + 1;
        let settings = NativeEffectSettings {
            brightness: 120,
            ..NativeEffectSettings::default()
        };
        commit_processing_options(&state, latest, Ok(settings)).unwrap();
        commit_processing_options(&state, old, Ok(NativeEffectSettings::default())).unwrap();
        commit_processing_options(&state, old, Err("fondo antiguo inválido".into())).unwrap();
        assert_eq!(state.settings.read().unwrap().brightness, 120);
        assert!(
            commit_processing_options(&state, latest, Err("fondo actual inválido".into())).is_err()
        );
        assert_eq!(state.settings.read().unwrap().brightness, 120);
    }

    #[test]
    fn writes_exported_diagnostics_without_overwriting_other_files() {
        let directory =
            std::env::temp_dir().join(format!("maski-diagnostics-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let report = serde_json::json!({"system": {"platform": "Linux"}, "engine": {"fps": 30, "latency": {"inference": {"p50Ms": 20.2, "p95Ms": 24.7}}}, "recentErrors": ["FFmpeg: error"]}).to_string();
        let first = write_diagnostic_report(&directory, &report).unwrap();
        let second = write_diagnostic_report(&directory, &report).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read_to_string(first).unwrap(), report);
        assert!(write_diagnostic_report(&directory.join("inexistente"), &report).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn model_selection_waits_for_lifecycle_without_locking_queries_or_effects() {
        use std::{sync::mpsc, thread, time::Duration};
        let state = Arc::new(AppState::default());
        let first_operation = state.engine_operation.lock().unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            entered_tx.send(()).unwrap();
            finished_tx
                .send(select_model_impl(&worker_state, "unknown-test-model"))
                .unwrap();
        });
        entered_rx.recv().unwrap();
        assert!(finished_rx.recv_timeout(Duration::from_millis(30)).is_err());
        // Una carga ONNX o un join retiene sólo la operación.
        assert!(state.engine.try_lock().is_ok());
        assert!(state.service.try_lock().is_ok());
        assert!(state.settings.try_write().is_ok());
        drop(first_operation);
        let result = finished_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(result.unwrap_err().contains("Modelo desconocido"));
        assert_eq!(state.engine.lock().unwrap().state, EngineState::Idle);
        assert!(state.service.lock().unwrap().is_none());
        worker.join().unwrap();
    }

    #[test]
    fn segmentation_quality_defaults_to_automatic() {
        // Una petición anterior, sin el campo, conserva la elección automática.
        let request: ProcessingOptionsRequest = serde_json::from_value(serde_json::json!({
            "mode": "blur",
            "color": "#000000",
            "blurStrength": 40,
            "detectionSensitivity": 65,
            "edgeSoftness": 40,
            "backgroundId": null
        }))
        .unwrap();
        assert_eq!(request.segmentation_quality, SegmentationQuality::Auto);
        assert_eq!(request.video_resolution, VideoResolution::Auto);
        assert_eq!(request.camera_brightness_mode, CameraBrightnessMode::Camera);
        assert_eq!(request.camera_brightness, 50);
        assert!(!request.mirror_composition);
        assert!(!request.mirror_camera);
    }

    #[test]
    fn without_a_webcam_only_veadotube_can_start() {
        let error = validate_camera("").unwrap_err();
        assert!(error.contains("No hay ninguna webcam"), "{error}");
        let error = validate_camera("/dev/maski-no-existe").unwrap_err();
        assert!(error.contains("no existe"), "{error}");
    }

    #[test]
    fn the_tray_returns_to_the_camera_of_the_active_profile() {
        let profile: CameraProfile = serde_json::from_value(serde_json::json!({
            "name": "Reunión",
            "cameraPath": "/dev/video2",
            "width": 1280,
            "height": 720,
            "fps": 30,
            "modelId": "rvm-mobilenetv3-fp16",
            "mode": "blur",
            "color": "#000000",
            "blurStrength": 40,
            "detectionSensitivity": 60,
            "edgeSoftness": 40,
            "backgroundId": null,
            "source": "veadotube"
        }))
        .unwrap();
        assert_eq!(
            tray_source_camera(Some(&profile), Some("/dev/video0".into())),
            (
                "/dev/video2".to_string(),
                Some("rvm-mobilenetv3-fp16".to_string())
            )
        );
        // Sin perfil: la cámara en uso y el modelo activo.
        assert_eq!(
            tray_source_camera(None, Some("/dev/video0".into())),
            ("/dev/video0".to_string(), None)
        );
        assert_eq!(tray_source_camera(None, None), (String::new(), None));
    }

    #[test]
    fn camera_brightness_mode_selects_the_control() {
        assert_eq!(
            camera_brightness_setting(CameraBrightnessMode::Camera, 80),
            CameraBrightnessSetting::Unchanged
        );
        assert_eq!(
            camera_brightness_setting(CameraBrightnessMode::Manual, 80),
            CameraBrightnessSetting::Manual(80)
        );
        assert_eq!(
            camera_brightness_setting(CameraBrightnessMode::Manual, 250),
            CameraBrightnessSetting::Manual(100)
        );
        assert_eq!(
            camera_brightness_setting(CameraBrightnessMode::Auto, 0),
            CameraBrightnessSetting::Automatic
        );
    }
}
