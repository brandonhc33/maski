//! Servicio de salida: dueño de la cámara virtual, la detección de
//! consumidores, el compositor, la vista previa y el reloj. La fuente (por
//! ahora la cámara con RVM) entrega el primer plano; el servicio lo compone
//! sobre el fondo, lo convierte a YUYV y lo publica.
use crate::{
    camera_source::{CameraConfig, CameraPoll, CameraSource},
    frame_pool::FramePool,
    output::VirtualCameraOutput,
    pipeline::{
        ConsumerTracker, LoadedModel, NativeEffectSettings, OutputCompositor, PreviewEncoder,
        SharedStageMetrics, Stage, StageMetrics,
    },
    types::{EngineState, EngineStatus, StageLatencies},
};
use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

const CONSUMER_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Fuente con que arranca el servicio.
pub(crate) enum SourceConfig {
    Camera(CameraConfig),
}

pub(crate) struct ServiceConfig {
    pub output: OutputConfig,
    pub source: SourceConfig,
}

/// Formato de la cámara virtual y estado compartido con la aplicación.
pub(crate) struct OutputConfig {
    pub virtual_camera_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub settings: Arc<RwLock<NativeEffectSettings>>,
    pub engine: Arc<Mutex<EngineStatus>>,
    pub preview_enabled: Arc<AtomicBool>,
    pub standby: Arc<AtomicBool>,
    pub app: Option<AppHandle>,
}

/// Lo que comparten el servicio y su fuente: estado publicado, ajustes,
/// métricas por etapa y el informe de las pruebas.
#[derive(Clone)]
pub(crate) struct SourceContext {
    pub engine: Arc<Mutex<EngineStatus>>,
    pub app: Option<AppHandle>,
    pub virtual_camera_path: String,
    pub settings: Arc<RwLock<NativeEffectSettings>>,
    pub standby: Arc<AtomicBool>,
    pub metrics: SharedStageMetrics,
    pub report: Arc<ServiceReport>,
}

/// Estado interno para las pruebas de hardware. Los FPS publicados no esperan
/// a la inferencia: el contador mide cuántas máscaras nuevas llegan realmente
/// al compositor.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ServiceReport {
    pub published_masks: AtomicU64,
    pub rvm_width: AtomicUsize,
    /// Valor actual del control `brightness`; `i64::MIN` si Maski no lo controla.
    pub camera_brightness: AtomicI64,
    /// Última luminancia media de la persona (bits de `f64`; NaN sin medida).
    pub person_luma: AtomicU64,
}

impl Default for ServiceReport {
    fn default() -> Self {
        Self {
            published_masks: AtomicU64::new(0),
            rvm_width: AtomicUsize::new(0),
            camera_brightness: AtomicI64::new(i64::MIN),
            person_luma: AtomicU64::new(f64::NAN.to_bits()),
        }
    }
}

enum ServiceCommand {
    SwapModel(LoadedModel),
}

pub struct ServiceHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    command_tx: mpsc::Sender<ServiceCommand>,
    #[cfg_attr(not(test), allow(dead_code))]
    report: Arc<ServiceReport>,
}

impl ServiceHandle {
    pub fn swap_model(&self, model: LoadedModel) -> Result<(), String> {
        self.command_tx
            .send(ServiceCommand::SwapModel(model))
            .map_err(|_| "El pipeline dejó de aceptar modelos".to_string())
    }

    #[cfg(test)]
    pub(crate) fn published_masks(&self) -> u64 {
        self.report.published_masks.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn rvm_width(&self) -> usize {
        self.report.rvm_width.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn camera_brightness(&self) -> Option<i64> {
        Some(self.report.camera_brightness.load(Ordering::Acquire))
            .filter(|value| *value != i64::MIN)
    }

    #[cfg(test)]
    pub(crate) fn person_luma(&self) -> Option<f64> {
        Some(f64::from_bits(
            self.report.person_luma.load(Ordering::Acquire),
        ))
        .filter(|value| value.is_finite())
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub(crate) fn start(config: ServiceConfig) -> Result<ServiceHandle, String> {
    // Con nombre, la CPU de la composición paralela se distingue de la del
    // resto de hilos en las mediciones. Sólo el primer intento configura el
    // pool global; los siguientes devuelven error y se ignoran.
    let _ = rayon::ThreadPoolBuilder::new()
        .thread_name(|index| format!("maski-rayon-{index}"))
        .build_global();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let (startup_tx, startup_rx) = mpsc::sync_channel(1);
    let (command_tx, command_rx) = mpsc::channel();
    let report = Arc::new(ServiceReport::default());
    let thread_report = Arc::clone(&report);
    let join = thread::Builder::new()
        .name("maski-output".into())
        .spawn(move || {
            let result = run_service(
                config,
                thread_stop,
                command_rx,
                startup_tx.clone(),
                thread_report,
            );
            if let Err(error) = result {
                let _ = startup_tx.try_send(Err(error.clone()));
            }
        })
        .map_err(|error| format!("No se pudo iniciar el pipeline: {error}"))?;

    match startup_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => Ok(ServiceHandle {
            stop,
            join: Some(join),
            command_tx,
            report,
        }),
        Ok(Err(error)) => {
            stop.store(true, Ordering::Release);
            let _ = join.join();
            Err(error)
        }
        Err(_) => {
            stop.store(true, Ordering::Release);
            let _ = join.join();
            Err("El pipeline no respondió durante el inicio".into())
        }
    }
}

fn run_service(
    config: ServiceConfig,
    stop: Arc<AtomicBool>,
    command_rx: Receiver<ServiceCommand>,
    startup_tx: SyncSender<Result<(), String>>,
    report: Arc<ServiceReport>,
) -> Result<(), String> {
    let ServiceConfig {
        output: config,
        source: SourceConfig::Camera(camera),
    } = config;
    let metrics: SharedStageMetrics = Arc::new(Mutex::new(StageMetrics::new()));
    let context = SourceContext {
        engine: Arc::clone(&config.engine),
        app: config.app.clone(),
        virtual_camera_path: config.virtual_camera_path.clone(),
        settings: Arc::clone(&config.settings),
        standby: Arc::clone(&config.standby),
        metrics: Arc::clone(&metrics),
        report,
    };
    let mut source =
        CameraSource::start(camera, (config.width, config.height, config.fps), context)?;
    let mut output = VirtualCameraOutput::open(
        &config.virtual_camera_path,
        config.width,
        config.height,
        config.fps,
    )?;
    let consumer_connected = Arc::new(AtomicBool::new(false));
    let consumer_thread = spawn_consumer_detection(
        &config,
        Arc::clone(&consumer_connected),
        Arc::clone(&stop),
        (std::process::id(), Some(output.descriptor())),
    );

    // PipeWire no siempre publica dispositivos v4l2loopback al WebView. La
    // vista previa viaja por un evento Tauri independiente, reducido a 640 px
    // y con un canal de capacidad 1 para nunca frenar la salida /dev/video10.
    let preview_stop = Arc::clone(&stop);
    let preview_enabled = Arc::clone(&config.preview_enabled);
    let (preview_tx, preview_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(1);
    let (preview_width, preview_height) = (config.width, config.height);
    let preview_thread = config.app.clone().map(|app| {
        thread::Builder::new()
            .name("maski-preview".into())
            .spawn(move || {
                let mut encoder = PreviewEncoder::default();
                while !preview_stop.load(Ordering::Acquire) {
                    let Ok(frame) = preview_rx.recv_timeout(Duration::from_millis(100)) else {
                        continue;
                    };
                    if preview_enabled.load(Ordering::Acquire)
                        && let Ok(payload) = encoder.encode(&frame, preview_width, preview_height)
                    {
                        let _ = app.emit("native-preview-frame", payload);
                    }
                }
            })
            .expect("no se pudo crear el hilo de la vista previa")
    });

    // Con exclusive_caps=1, v4l2loopback no se anuncia como dispositivo de
    // captura hasta que el productor abre la salida. No confirmamos el inicio
    // antes de publicar el primer frame: WebKit podría enumerar la cámara en
    // esa ventana y no encontrarla.
    let mut startup_reported = false;
    let width = config.width as usize;
    let height = config.height as usize;
    let mut compositor = OutputCompositor::new(config.width, config.height);
    // Vista previa puede conservar dos frames (cola + codificación). El tercero
    // queda para composición; ningún slot se sobrescribe mientras tenga lectores.
    let mut composed_frames = FramePool::new(3, width * height * 4);
    let mut frames = 0_u32;
    let mut fps_started = Instant::now();
    let mut output_error = None::<String>;
    let empty_foreground = Arc::new(vec![0; width * height * 4]);
    let frame_interval = Duration::from_secs_f64(1.0 / config.fps.max(1) as f64);
    let mut next_standby_frame = Instant::now();
    let mut was_standby = false;
    while !stop.load(Ordering::Acquire) {
        while let Ok(command) = command_rx.try_recv() {
            match command {
                ServiceCommand::SwapModel(model) => {
                    if let Err(error) = source.swap_model(model) {
                        crate::diagnostics::record_error(&error);
                    }
                }
            }
        }
        compositor.set_video_active(
            consumer_connected.load(Ordering::Acquire)
                || config.preview_enabled.load(Ordering::Acquire),
        );
        let standby = config.standby.load(Ordering::Acquire);
        if standby != was_standby {
            source.standby_changed();
            next_standby_frame = Instant::now();
            was_standby = standby;
        }
        let (frame, mask, settings) = if standby {
            // La salida sigue a sus FPS aunque la webcam se desconecte o deje
            // de entregar frames. Nunca se reutiliza una imagen de la persona.
            source.drain();
            let now = Instant::now();
            if now < next_standby_frame {
                thread::sleep((next_standby_frame - now).min(Duration::from_millis(10)));
                continue;
            }
            next_standby_frame = now + frame_interval;
            let settings = config
                .settings
                .read()
                .map(|value| value.clone())
                .unwrap_or_default();
            (Arc::clone(&empty_foreground), None, settings)
        } else {
            let frame = match source.poll(startup_reported) {
                CameraPoll::Frame(frame) => frame,
                CameraPoll::Pending => continue,
                CameraPoll::Failed(error) => {
                    let _ = startup_tx.try_send(Err(error.clone()));
                    output_error = Some(error);
                    break;
                }
            };
            let mask = source.latest_mask();
            let settings = config
                .settings
                .read()
                .map(|value| value.clone())
                .unwrap_or_default();
            source.apply_controls(&settings);
            (frame, mask, settings)
        };
        let compose_started = Instant::now();
        let Some(composed) = composed_frames.acquire() else {
            continue;
        };
        compositor.compose_output_into(
            &frame,
            mask.as_ref(),
            &settings,
            config.standby.load(Ordering::Acquire),
            Instant::now(),
            Arc::get_mut(composed).expect("slot exclusivo de composición"),
        );
        let convert_started = Instant::now();
        let published = output.convert(composed).and_then(|()| {
            let write_started = Instant::now();
            output.write()?;
            Ok(write_started)
        });
        let write_started = match published {
            Ok(write_started) => write_started,
            Err(error) => {
                output_error = Some(error);
                break;
            }
        };
        if let Ok(mut metrics) = metrics.lock() {
            metrics.record(Stage::Compose, convert_started - compose_started);
            metrics.record(Stage::Convert, write_started - convert_started);
            metrics.record(Stage::Write, write_started.elapsed());
        }
        if !startup_reported {
            let _ = startup_tx.send(Ok(()));
            startup_reported = true;
        }
        if config.preview_enabled.load(Ordering::Acquire) && frames.is_multiple_of(2) {
            let _ = preview_tx.try_send(Arc::clone(composed));
        }
        frames += 1;
        if fps_started.elapsed() >= Duration::from_secs(1) {
            source.per_second(standby, &settings);
            let latency = metrics
                .lock()
                .map(|metrics| metrics.summary())
                .unwrap_or_default();
            let status = config.engine.lock().ok().map(|mut engine| {
                engine.fps = (frames as f64 / fps_started.elapsed().as_secs_f64()).round() as u32;
                engine.latency = latency;
                engine.clone()
            });
            emit_engine_status(config.app.as_ref(), status);
            frames = 0;
            fps_started = Instant::now();
        }
    }

    stop.store(true, Ordering::Release);
    // Suelta los controles de la webcam, detiene la captura y la inferencia.
    drop(source);
    drop(preview_tx);
    // El hilo de consumidores ignora el número de descriptor de la salida: se
    // cierra después para que nunca ignore un descriptor reutilizado.
    let _ = consumer_thread.join();
    drop(output);
    if let Some(preview_thread) = preview_thread {
        let _ = preview_thread.join();
    }
    let mut unexpected_status = None;
    if let Ok(mut engine) = config.engine.lock()
        && engine.state == EngineState::Running
    {
        engine.state = EngineState::Error;
        engine.standby = false;
        engine.camera_connected = false;
        engine.consumer_connected = false;
        engine.fps = 0;
        engine.message = output_error.map_or_else(
            || "El pipeline de cámara se detuvo inesperadamente".into(),
            |error| format!("El pipeline de cámara se detuvo: {error}"),
        );
        unexpected_status = Some(engine.clone());
    }
    if let Some(status) = &unexpected_status {
        crate::diagnostics::record_error(&status.message);
    }
    if let (Some(app), Some(status)) = (config.app, unexpected_status) {
        let state = app.state::<crate::state::AppState>();
        crate::tray::sync_tray(&app, &state, &status);
        let _ = app.emit("engine-status-changed", status);
    }
    Ok(())
}

/// Observa cada 500 ms si alguien lee la cámara virtual, ignorando el
/// descriptor propio del productor.
fn spawn_consumer_detection(
    config: &OutputConfig,
    connected: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    producer: (u32, Option<i32>),
) -> JoinHandle<()> {
    let engine = Arc::clone(&config.engine);
    let app = config.app.clone();
    let path = config.virtual_camera_path.clone();
    thread::Builder::new()
        .name("maski-consumer".into())
        .spawn(move || {
            let mut tracker = ConsumerTracker::default();
            while !stop.load(Ordering::Acquire) {
                let detected =
                    maski_linux::video_device_has_readers(&path, &[producer]).unwrap_or(false);
                if let Some(state) = tracker.observe(detected) {
                    connected.store(state, Ordering::Release);
                    update_runtime_connections(
                        &engine,
                        app.as_ref(),
                        &path,
                        None,
                        Some(state),
                        None,
                    );
                }
                let sleep_started = Instant::now();
                while sleep_started.elapsed() < CONSUMER_POLL_INTERVAL
                    && !stop.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        })
        .expect("no se pudo crear el hilo de consumidores")
}

pub(crate) fn update_runtime_connections(
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    virtual_camera_path: &str,
    camera_connected: Option<bool>,
    consumer_connected: Option<bool>,
    selected_camera: Option<&str>,
) {
    let status = engine.lock().ok().map(|mut engine| {
        if let Some(connected) = camera_connected {
            engine.camera_connected = connected;
            if !connected {
                engine.fps = 0;
                engine.latency = StageLatencies::default();
            }
        }
        if let Some(connected) = consumer_connected {
            engine.consumer_connected = connected;
        }
        if let Some(path) = selected_camera {
            engine.selected_camera = Some(path.to_string());
        }
        if engine.state == EngineState::Running && engine.standby {
            engine.message = "En espera · cámara virtual activa con el fondo de pausa".into();
        } else if engine.state == EngineState::Running {
            engine.message = connection_message(
                engine.camera_connected,
                engine.consumer_connected,
                virtual_camera_path,
            );
        }
        engine.clone()
    });
    emit_engine_status(app, status);
}

fn connection_message(camera_connected: bool, consumer_connected: bool, output: &str) -> String {
    if !camera_connected {
        "Webcam desconectada · esperando reconexión…".to_string()
    } else if consumer_connected {
        format!("Cámara virtual en uso · {output}")
    } else {
        format!("Efectos publicados en {output} · esperando consumidor")
    }
}

pub(crate) fn emit_engine_status(app: Option<&AppHandle>, status: Option<EngineStatus>) {
    if let (Some(app), Some(status)) = (app, status) {
        let _ = app.emit("engine-status-changed", status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        background_video::VideoSource,
        models,
        pipeline::{BackgroundSource, CameraBrightnessSetting, RvmInput, RvmInputPolicy},
    };
    use maski_core::SegmentationQuality;

    fn current_rss_kib() -> Option<u64> {
        std::fs::read_to_string("/proc/self/status")
            .ok()?
            .lines()
            .find_map(|line| {
                line.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
    }

    #[test]
    #[ignore = "requiere una webcam, v4l2loopback y 10 minutos"]
    fn sustains_processed_frames_for_ten_minutes() {
        let duration_seconds = std::env::var("MASKI_SOAK_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(600);
        let physical = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| !device.is_virtual)
            .unwrap();
        let virtual_camera = maski_linux::maski_virtual_camera().unwrap();
        // Selectores sólo para comparar el mismo pipeline en CPU y CUDA.
        let model_id =
            std::env::var("MASKI_SOAK_MODEL").unwrap_or_else(|_| "rvm-mobilenetv3-fp32".into());
        let path = models::model_path(&model_id).unwrap();
        let descriptor = models::descriptor(&model_id).unwrap();
        let prefer_cuda =
            std::env::var_os("MASKI_SOAK_CPU").is_none() && maski_linux::cuda_available();
        let loaded = LoadedModel::load(descriptor.clone(), &path, prefer_cuda).unwrap();
        let swap_id = std::env::var("MASKI_SOAK_SWAP_MODEL").unwrap_or(model_id);
        let swap_path = models::model_path(&swap_id).unwrap();
        let swap_descriptor = models::descriptor(&swap_id).unwrap();
        // Permite cambiar en vivo entre CUDA y CPU para reevaluar la entrada.
        let swap_cuda = match std::env::var("MASKI_SOAK_SWAP_BACKEND").as_deref() {
            Ok("cpu") => false,
            Ok("cuda") => maski_linux::cuda_available(),
            _ => prefer_cuda,
        };
        let swap_loaded = LoadedModel::load(swap_descriptor, &swap_path, swap_cuda).unwrap();
        // Sin selector se usa la política del producto; 1/0 fijan la entrada.
        let quality = match std::env::var("MASKI_SOAK_REFINER").as_deref() {
            Ok("1") => SegmentationQuality::Detail,
            Ok("0") => SegmentationQuality::Performance,
            _ => SegmentationQuality::Auto,
        };
        // Cambio de calidad en vivo, simultáneo al cambio de modelo.
        let swapped_quality = match std::env::var("MASKI_SOAK_SWAP_REFINER").as_deref() {
            Ok("1") => SegmentationQuality::Detail,
            Ok("0") => SegmentationQuality::Performance,
            _ => quality,
        };
        // Brillo de la webcam: "auto" o un porcentaje del rango.
        let camera_brightness = match std::env::var("MASKI_SOAK_BRIGHTNESS").as_deref() {
            Ok("auto") => CameraBrightnessSetting::Automatic,
            Ok(percent) => CameraBrightnessSetting::Manual(percent.parse().unwrap()),
            Err(_) => CameraBrightnessSetting::Unchanged,
        };
        // brightness y auto_exposure de la webcam, para comprobar que se restauran.
        let camera_path = physical.path.clone();
        let camera_control = move |id: u32| match v4l::Device::with_path(&camera_path)
            .unwrap()
            .control(id)
            .unwrap()
            .value
        {
            v4l::control::Value::Integer(value) => value,
            other => panic!("control inesperado: {other:?}"),
        };
        let original_controls = (camera_control(0x0098_0900), camera_control(0x009a_0901));
        // Fondo de la biblioteca: una imagen o una carpeta `.video`.
        let background =
            match std::env::var_os("MASKI_SOAK_BACKGROUND").map(std::path::PathBuf::from) {
                Some(path)
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "video") =>
                {
                    BackgroundSource::Video(Arc::new(VideoSource::load(&path).unwrap()))
                }
                Some(path) => BackgroundSource::Image(Arc::new(
                    crate::background_cache::decode_background(&path).unwrap(),
                )),
                None => BackgroundSource::Blur,
            };
        let settings = Arc::new(RwLock::new(NativeEffectSettings {
            background,
            prioritize_frame_rate: std::env::var_os("MASKI_SOAK_PRIORITIZE_FPS").is_some(),
            quality,
            camera_brightness,
            ..NativeEffectSettings::default()
        }));
        // Revisión de exposición en vivo: cambia Fluidez cada diez segundos.
        let toggle_fluidity = std::env::var_os("MASKI_SOAK_TOGGLE_FLUIDITY").is_some();
        let mut next_fluidity_toggle = Duration::from_secs(10);
        let engine = Arc::new(Mutex::new(EngineStatus {
            state: EngineState::Running,
            standby: false,
            selected_camera: Some(physical.path.clone()),
            virtual_camera: Some(virtual_camera.clone()),
            camera_connected: true,
            consumer_connected: false,
            fps: 0,
            latency: StageLatencies::default(),
            backend: descriptor.name,
            message: "Prueba de pipeline".into(),
        }));
        let started = Instant::now();
        let handle = start(ServiceConfig {
            output: OutputConfig {
                virtual_camera_path: virtual_camera,
                width: 1280,
                height: 720,
                fps: 30,
                settings: Arc::clone(&settings),
                engine: Arc::clone(&engine),
                preview_enabled: Arc::new(AtomicBool::new(
                    std::env::var_os("MASKI_SOAK_PREVIEW").is_some(),
                )),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            source: SourceConfig::Camera(CameraConfig {
                camera_path: physical.path.clone(),
                model: loaded,
            }),
        })
        .unwrap();
        thread::sleep(Duration::from_secs(2));
        handle.swap_model(swap_loaded).unwrap();
        settings.write().unwrap().quality = swapped_quality;
        let mut fps_samples = Vec::new();
        let mut rss_samples = Vec::new();
        let mut mask_samples = Vec::new();
        while started.elapsed() < Duration::from_secs(duration_seconds) {
            let remaining = Duration::from_secs(duration_seconds).saturating_sub(started.elapsed());
            // Con brillo de webcam se muestrea más a menudo para ver su trayectoria.
            let interval =
                if camera_brightness == CameraBrightnessSetting::Unchanged && !toggle_fluidity {
                    30
                } else {
                    5
                };
            thread::sleep(remaining.min(Duration::from_secs(interval)));
            let measured_fps = engine.lock().unwrap().fps;
            if started.elapsed() >= Duration::from_secs(10) {
                fps_samples.push(measured_fps);
                mask_samples.push((Instant::now(), handle.published_masks()));
            }
            if let Some(rss_kib) = current_rss_kib() {
                rss_samples.push(rss_kib);
            }
            eprintln!(
                "soak: {} s, {measured_fps} FPS, RSS {} KiB, brillo {:?}, luminancia {:?}, modo de exposición {}",
                started.elapsed().as_secs(),
                current_rss_kib().unwrap_or_default(),
                handle.camera_brightness(),
                handle.person_luma().map(|luma| luma.round()),
                camera_control(0x009a_0901)
            );
            if toggle_fluidity {
                let prioritize_fps = settings.read().unwrap().prioritize_frame_rate;
                let mode = camera_control(0x009a_0901);
                assert!(
                    if prioritize_fps {
                        mode == 1
                    } else {
                        [0, 3].contains(&mode)
                    },
                    "Fluidez {prioritize_fps} no se aplicó: modo {mode}"
                );
                if started.elapsed() >= next_fluidity_toggle
                    && started.elapsed() < Duration::from_secs(duration_seconds)
                {
                    settings.write().unwrap().prioritize_frame_rate = !prioritize_fps;
                    eprintln!("cambio en vivo: Fluidez {}", !prioritize_fps);
                    next_fluidity_toggle += Duration::from_secs(10);
                }
            }
        }
        assert!(engine.lock().unwrap().message.contains("Modelo cambiado"));
        let backend = engine.lock().unwrap().backend.clone();
        let latency = engine.lock().unwrap().latency.clone();
        let rvm_width = handle.rvm_width();
        engine.lock().unwrap().state = EngineState::Stopping;
        handle.stop();
        // Detener restaura el brillo y el modo de exposición de la cámara.
        assert_eq!(
            (camera_control(0x0098_0900), camera_control(0x009a_0901)),
            original_controls
        );
        let min_fps = fps_samples.iter().copied().min().unwrap_or_default();
        let max_fps = fps_samples.iter().copied().max().unwrap_or_default();
        let average_fps = fps_samples.iter().map(|value| *value as u64).sum::<u64>() as f64
            / fps_samples.len().max(1) as f64;
        let rss_delta_kib = rss_samples
            .last()
            .zip(rss_samples.first())
            .map(|(last, first)| *last as i64 - *first as i64)
            .unwrap_or_default();
        // Máscaras nuevas por segundo entre la primera y la última muestra.
        let mask_rate = mask_samples
            .first()
            .zip(mask_samples.last())
            .filter(|(first, last)| last.0 > first.0)
            .map(|(first, last)| (last.1 - first.1) as f64 / (last.0 - first.0).as_secs_f64());
        eprintln!(
            "resultado soak: {backend}; calidad {quality:?} → {swapped_quality:?}, ancho final {rvm_width}; FPS min/prom/max {min_fps}/{average_fps:.1}/{max_fps}; máscaras/s {}; variación RSS {rss_delta_kib:+} KiB",
            mask_rate.map_or_else(|| "sin muestras".into(), |rate| format!("{rate:.1}"))
        );
        eprintln!("latencias por etapa (ms): {latency:?}");
        let expected = match RvmInputPolicy::from(swapped_quality) {
            RvmInputPolicy::Fixed(input) => input,
            RvmInputPolicy::Automatic if backend.ends_with("CUDA") => RvmInput::REFINED,
            RvmInputPolicy::Automatic => RvmInput::BASE,
        };
        assert_eq!(rvm_width, expected.width);
        // Sin Fluidez la cámara puede bajar los FPS con poca luz; sólo en ese
        // caso tiene sentido relajar el mínimo.
        let required_fps = std::env::var("MASKI_SOAK_MIN_FPS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(27);
        assert!(
            min_fps >= required_fps,
            "el pipeline no sostuvo {required_fps} FPS"
        );
        assert!(
            rss_delta_kib <= 64 * 1024,
            "el RSS creció más de 64 MiB durante la prueba"
        );
    }
}
