use crate::{
    models::{self, ModelDescriptor},
    pipeline::{
        self, BackgroundSource, CameraBrightnessSetting, LoadedModel, NativeEffectSettings,
        PipelineConfig, RvmInput, RvmInputPolicy,
    },
    preferences::{
        self, CameraBrightnessMode, CameraProfile, PreferencesStore, SegmentationQuality,
    },
    state::AppState,
    types::{BackgroundAsset, EngineState, EngineStatus, StageLatencies, SystemStatus},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State};

const MAX_BACKGROUND_BYTES: usize = 12 * 1024 * 1024;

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

fn background_directory(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("No se pudo resolver el directorio de Maski: {error}"))?
        .join("backgrounds");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("No se pudo crear la biblioteca de fondos: {error}"))?;
    Ok(directory)
}

fn image_format(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

fn safe_file_stem(file_name: &str) -> String {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("fondo");
    let safe: String = stem
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    if safe.is_empty() {
        "fondo".to_string()
    } else {
        safe
    }
}

fn background_asset(path: &Path, bytes: Vec<u8>) -> Option<BackgroundAsset> {
    let (mime, _) = image_format(&bytes)?;
    let id = path.file_name()?.to_string_lossy().to_string();
    let stored_stem = path.file_stem()?.to_string_lossy();
    let name = stored_stem
        .split_once('-')
        .map(|(_, original)| original)
        .unwrap_or(&stored_stem)
        .replace('_', " ");
    Some(BackgroundAsset {
        id,
        name,
        data_url: format!("data:{mime};base64,{}", BASE64.encode(bytes)),
    })
}

#[tauri::command]
pub async fn list_background_images(app: AppHandle) -> Result<Vec<BackgroundAsset>, String> {
    tauri::async_runtime::spawn_blocking(move || list_background_images_impl(&app))
        .await
        .map_err(|error| format!("La consulta de fondos se interrumpió: {error}"))?
}

fn list_background_images_impl(app: &AppHandle) -> Result<Vec<BackgroundAsset>, String> {
    let directory = background_directory(app)?;
    let mut paths: Vec<_> = fs::read_dir(directory)
        .map_err(|error| format!("No se pudo abrir la biblioteca de fondos: {error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    paths.sort_by(|left, right| right.file_name().cmp(&left.file_name()));

    Ok(paths
        .into_iter()
        .filter_map(|path| {
            fs::read(&path)
                .ok()
                .and_then(|bytes| background_asset(&path, bytes))
        })
        .collect())
}

#[tauri::command]
pub fn save_background_image(
    file_name: String,
    bytes: Vec<u8>,
    app: AppHandle,
) -> Result<BackgroundAsset, String> {
    if bytes.is_empty() || bytes.len() > MAX_BACKGROUND_BYTES {
        return Err("La imagen debe pesar entre 1 byte y 12 MB".to_string());
    }
    let (_, extension) = image_format(&bytes)
        .ok_or_else(|| "Formato no válido. Usa PNG, JPEG o WebP".to_string())?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("No se pudo generar el identificador: {error}"))?
        .as_millis();
    let stored_name = format!("{timestamp}-{}.{}", safe_file_stem(&file_name), extension);
    let path = background_directory(&app)?.join(stored_name);
    fs::write(&path, &bytes)
        .map_err(|error| format!("No se pudo copiar la imagen a Maski: {error}"))?;
    background_asset(&path, bytes)
        .ok_or_else(|| "No se pudo registrar la imagen importada".to_string())
}

#[tauri::command]
pub async fn delete_background_image(background_id: String, app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        delete_background_image_impl(&background_id, &app, &state)
    })
    .await
    .map_err(|error| format!("La eliminación se interrumpió: {error}"))?
}

fn delete_background_image_impl(
    background_id: &str,
    app: &AppHandle,
    state: &AppState,
) -> Result<(), String> {
    let file_name = Path::new(background_id)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| *value == background_id)
        .ok_or("El identificador del fondo no es válido")?;
    let path = background_directory(app)?.join(file_name);
    if !path.is_file() {
        return Err("La imagen ya no existe en la biblioteca".into());
    }
    let mut cache = state
        .backgrounds
        .lock()
        .map_err(|_| "No se pudo acceder a la caché de fondos")?;
    fs::remove_file(path).map_err(|error| format!("No se pudo eliminar la imagen: {error}"))?;
    cache.invalidate(background_id);
    Ok(())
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
    SystemStatus {
        platform: std::env::consts::OS.to_string(),
        v4l2loopback_loaded: maski_linux::v4l2loopback_loaded(),
        virtual_camera_device: maski_linux::maski_virtual_camera(),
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

fn start_engine_locked(
    app: &AppHandle,
    state: &AppState,
    camera_path: String,
    fps: u32,
    width: u32,
    height: u32,
    model_id: Option<String>,
) -> Result<EngineStatus, String> {
    if !Path::new(&camera_path).exists() {
        return Err(format!(
            "La cámara {camera_path} no existe o no está disponible"
        ));
    }

    if !maski_linux::is_capture_device(&camera_path) {
        return Err(format!(
            "El dispositivo {camera_path} no entrega video de captura"
        ));
    }

    if width == 0 || height == 0 || width > 3840 || height > 2160 {
        return Err(format!("Resolución inválida: {width}x{height}"));
    }
    let virtual_camera = maski_linux::maski_virtual_camera().ok_or_else(|| {
        "No se encontró la cámara virtual Maski. Carga v4l2loopback primero.".to_string()
    })?;
    // Validar también el modelo antes de retirar una sesión que funciona.
    let model_id = model_id
        .or_else(models::active_model_id)
        .unwrap_or_else(|| "rvm-mobilenetv3-fp32".to_string());
    let descriptor = models::descriptor(&model_id)?;
    let model_path = models::model_path(&model_id)?;
    let previous = state
        .pipeline
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .take();
    if let Some(previous) = previous {
        state
            .engine
            .lock()
            .map_err(|_| "No se pudo leer el estado del motor")?
            .state = EngineState::Stopping;
        previous.stop();
    }
    let starting_status = {
        let mut engine = state
            .engine
            .lock()
            .map_err(|_| "No se pudo bloquear el estado del motor")?;
        engine.state = EngineState::Starting;
        engine.selected_camera = Some(camera_path.clone());
        engine.virtual_camera = Some(virtual_camera.clone());
        engine.camera_connected = false;
        engine.consumer_connected = false;
        engine.fps = 0;
        engine.latency = StageLatencies::default();
        engine.message = format!("Cargando {}…", descriptor.name);
        engine.clone()
    };
    publish_engine_status(app, state, &starting_status);
    let loaded = match LoadedModel::load(
        descriptor.clone(),
        &model_path,
        maski_linux::cuda_available(),
    ) {
        Ok(model) => model,
        Err(error) => {
            if let Ok(mut engine) = state.engine.lock() {
                engine.state = EngineState::Error;
                engine.message = error.clone();
                let status = engine.clone();
                drop(engine);
                publish_engine_status(app, state, &status);
            }
            return Err(error);
        }
    };
    let backend = format!("{} · {}", descriptor.name, loaded.backend);
    let pipeline = match pipeline::start(PipelineConfig {
        camera_path: camera_path.clone(),
        virtual_camera_path: virtual_camera.clone(),
        width,
        height,
        fps,
        model: loaded,
        settings: Arc::clone(&state.settings),
        engine: Arc::clone(&state.engine),
        preview_enabled: Arc::clone(&state.preview_enabled),
        app: Some(app.clone()),
    }) {
        Ok(pipeline) => pipeline,
        Err(error) => {
            if let Ok(mut engine) = state.engine.lock() {
                engine.state = EngineState::Error;
                engine.message = error.clone();
                let status = engine.clone();
                drop(engine);
                publish_engine_status(app, state, &status);
            }
            return Err(error);
        }
    };
    *state
        .pipeline
        .lock()
        .map_err(|_| "No se pudo guardar el pipeline")? = Some(pipeline);
    let _ = models::activate(&model_id);
    let mut engine = state
        .engine
        .lock()
        .map_err(|_| "No se pudo bloquear el estado del motor")?;
    engine.state = EngineState::Running;
    engine.backend = backend;
    engine.message = if engine.consumer_connected {
        format!("Cámara virtual en uso · {virtual_camera}")
    } else {
        format!("Efectos publicados en {virtual_camera} · esperando consumidor")
    };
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
    stop_engine_locked(app, state)
}

fn stop_engine_locked(app: &AppHandle, state: &AppState) -> Result<EngineStatus, String> {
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
    let pipeline = state
        .pipeline
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .take();
    if let Some(pipeline) = pipeline {
        pipeline.stop();
    }
    let mut engine = state
        .engine
        .lock()
        .map_err(|_| "No se pudo bloquear el estado del motor")?;
    engine.state = EngineState::Idle;
    engine.camera_connected = false;
    engine.consumer_connected = false;
    engine.fps = 0;
    engine.latency = StageLatencies::default();
    engine.backend = "NoopSegmenter".to_string();
    engine.message = "Motor detenido".to_string();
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
    let loaded = LoadedModel::load(descriptor, &path, maski_linux::cuda_available())?;
    if let Some(pipeline) = state
        .pipeline
        .lock()
        .map_err(|_| "No se pudo acceder al pipeline")?
        .as_ref()
    {
        pipeline.swap_model(loaded)?;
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
    mirror_camera: bool,
    #[serde(default)]
    mirror_background: bool,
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
            mirror_camera: profile.mirror_camera,
            mirror_background: profile.mirror_background,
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

fn rvm_input_policy(quality: SegmentationQuality) -> RvmInputPolicy {
    match quality {
        SegmentationQuality::Auto => RvmInputPolicy::Automatic,
        SegmentationQuality::Performance => RvmInputPolicy::Fixed(RvmInput::BASE),
        SegmentationQuality::Detail => RvmInputPolicy::Fixed(RvmInput::REFINED),
    }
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
        "image" => {
            let id = options
                .background_id
                .ok_or("Selecciona una imagen de fondo")?;
            let directory = background_directory(app)?;
            let image = state
                .backgrounds
                .lock()
                .map_err(|_| "No se pudo acceder a la caché de fondos")?
                .load(&directory, &id)?;
            BackgroundSource::Image(image)
        }
        _ => return Err(format!("Modo de fondo desconocido: {}", options.mode)),
    };
    Ok(NativeEffectSettings {
        background,
        blur_strength: options.blur_strength.min(100),
        detection_sensitivity: options.detection_sensitivity.min(100),
        edge_softness: options.edge_softness.min(100),
        temporal_smoothing: options.temporal_smoothing.min(100),
        brightness: options.brightness.clamp(50, 150),
        contrast: options.contrast.clamp(50, 150),
        mirror_camera: options.mirror_camera,
        mirror_background: options.mirror_background,
        prioritize_frame_rate: options.prioritize_frame_rate,
        rvm_input: rvm_input_policy(options.segmentation_quality),
        camera_brightness: camera_brightness_setting(
            options.camera_brightness_mode,
            options.camera_brightness,
        ),
    })
}

#[tauri::command]
pub fn get_preferences(app: AppHandle) -> Result<PreferencesStore, String> {
    preferences::load(&app)
}

#[tauri::command]
pub fn save_profile(profile: CameraProfile, app: AppHandle) -> Result<PreferencesStore, String> {
    preferences::save(&app, profile)
}

#[tauri::command]
pub fn delete_profile(profile_id: String, app: AppHandle) -> Result<PreferencesStore, String> {
    preferences::delete(&app, &profile_id)
}

pub(crate) fn toggle_engine_impl(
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
    let result = if active {
        stop_engine_locked(app, state)
    } else {
        start_last_profile_locked(app, state)
    };
    // Publicar el error antes de liberar la operación; una petición posterior
    // no debe recibir un Error tardío de la bandeja.
    if let Err(error) = &result
        && let Ok(mut engine) = state.engine.lock()
    {
        engine.state = EngineState::Error;
        engine.fps = 0;
        engine.message = error.clone();
        let status = engine.clone();
        drop(engine);
        publish_engine_status(app, state, &status);
    }
    result
}

fn start_last_profile_locked(app: &AppHandle, state: &AppState) -> Result<EngineStatus, String> {
    let profile = preferences::last_active(app)?;
    let revision = state.options_revision.fetch_add(1, Ordering::AcqRel) + 1;
    apply_processing_options(
        ProcessingOptionsRequest::from(&profile),
        app,
        state,
        revision,
    )?;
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

#[tauri::command]
pub fn get_virtual_camera_command() -> String {
    "sudo ./scripts/load-virtual-camera.sh".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(state.pipeline.try_lock().is_ok());
        assert!(state.settings.try_write().is_ok());
        drop(first_operation);
        let result = finished_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(result.unwrap_err().contains("Modelo desconocido"));
        assert_eq!(state.engine.lock().unwrap().state, EngineState::Idle);
        assert!(state.pipeline.lock().unwrap().is_none());
        worker.join().unwrap();
    }

    #[test]
    fn segmentation_quality_selects_the_rvm_input() {
        assert_eq!(
            rvm_input_policy(SegmentationQuality::Auto),
            RvmInputPolicy::Automatic
        );
        assert_eq!(
            rvm_input_policy(SegmentationQuality::Performance),
            RvmInputPolicy::Fixed(RvmInput::BASE)
        );
        assert_eq!(
            rvm_input_policy(SegmentationQuality::Detail),
            RvmInputPolicy::Fixed(RvmInput::REFINED)
        );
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
        assert_eq!(request.camera_brightness_mode, CameraBrightnessMode::Camera);
        assert_eq!(request.camera_brightness, 50);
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
