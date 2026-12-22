//! Servicio de salida: dueño de la cámara virtual, la detección de
//! consumidores, el compositor, la vista previa y el reloj. La fuente (la
//! webcam con RVM o el avatar de veadotube) entrega el primer plano; el
//! servicio lo compone sobre el fondo, lo convierte a YUYV y lo publica.
//! Cambiar de fuente no cierra `/dev/video10`, y el descriptor llega del
//! reposo (`idle_output`) y vuelve a él al detenerse.
use crate::{
    camera_source::{CameraConfig, CameraPoll, CameraSource},
    capture::REST_INTERVAL,
    frame_pool::FramePool,
    output::VirtualCameraOutput,
    pipeline::{
        ConsumerTracker, LoadedModel, NativeEffectSettings, OutputCompositor, PreviewEncoder,
        SharedStageMetrics, Stage, StageMetrics,
    },
    preview::{PREVIEW_INTERVAL, Preview},
    types::{EngineState, EngineStatus, SourceKind, StageLatencies},
    veadotube_source::{VeadotubeConfig, VeadotubePoll, VeadotubeSource, VeadotubeState},
};
use maski_core::Mask;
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
/// Con los avisos de apertura, un barrido de respaldo para los descriptores
/// heredados o pasados entre procesos, que no avisan.
const CONSUMER_FALLBACK_INTERVAL: Duration = Duration::from_secs(5);
/// Margen antes de bajar el ritmo: las apps abren y cierran la cámara al
/// enumerarla o al cambiar de ajustes.
const REST_AFTER: Duration = Duration::from_secs(3);

/// Decide el reposo: nadie lee la cámara virtual ni ve la ventana.
#[derive(Default)]
struct RestClock {
    unwatched_since: Option<Instant>,
}

impl RestClock {
    fn resting(&mut self, watched: bool, now: Instant) -> bool {
        if watched {
            self.unwatched_since = None;
            return false;
        }
        now - *self.unwatched_since.get_or_insert(now) >= REST_AFTER
    }
}

/// Fuente con que arranca el servicio o a la que cambia.
pub(crate) enum SourceConfig {
    Camera(Box<CameraConfig>),
    Veadotube(VeadotubeConfig),
}

pub(crate) struct ServiceConfig {
    pub output: OutputConfig,
    pub source: SourceConfig,
}

/// Formato de la cámara virtual y estado compartido con la aplicación.
pub(crate) struct OutputConfig {
    /// La salida ya abierta en reposo, con este formato; sin ella se abre aquí.
    pub device: Option<VirtualCameraOutput>,
    pub virtual_camera_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub settings: Arc<RwLock<NativeEffectSettings>>,
    pub engine: Arc<Mutex<EngineStatus>>,
    pub preview: Arc<Preview>,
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
    SwapModel(Box<LoadedModel>),
    SetSource(SourceConfig, SyncSender<Result<(), String>>),
}

/// Respuesta del servicio a un cambio de fuente.
pub(crate) struct SourceSwitch(Receiver<Result<(), String>>);

impl SourceSwitch {
    /// Espera a que la nueva fuente sustituya a la anterior o al error que
    /// dejó la actual.
    pub(crate) fn wait(self) -> Result<(), String> {
        self.0
            .recv()
            .map_err(|_| "El pipeline se detuvo durante el cambio de fuente".to_string())?
    }
}

/// Un inicio fallido devuelve la salida que recibió o abrió, para que vuelva
/// al reposo sin cerrarse.
pub(crate) struct StartError {
    pub message: String,
    pub output: Option<VirtualCameraOutput>,
}

impl std::fmt::Debug for StartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

pub struct ServiceHandle {
    stop: Arc<AtomicBool>,
    /// El hilo devuelve la salida al terminar; `None` si dejó de poder escribir.
    join: Option<JoinHandle<Option<VirtualCameraOutput>>>,
    command_tx: mpsc::Sender<ServiceCommand>,
    #[cfg_attr(not(test), allow(dead_code))]
    report: Arc<ServiceReport>,
}

impl ServiceHandle {
    pub fn swap_model(&self, model: LoadedModel) -> Result<(), String> {
        self.command_tx
            .send(ServiceCommand::SwapModel(Box::new(model)))
            .map_err(|_| "El pipeline dejó de aceptar modelos".to_string())
    }

    /// Cambia de fuente en caliente; la cámara virtual sigue abierta. La
    /// respuesta se espera aparte, sin retener el handle.
    pub(crate) fn set_source(&self, source: SourceConfig) -> Result<SourceSwitch, String> {
        let (reply_tx, reply) = mpsc::sync_channel(1);
        self.command_tx
            .send(ServiceCommand::SetSource(source, reply_tx))
            .map_err(|_| "El pipeline dejó de aceptar fuentes".to_string())?;
        Ok(SourceSwitch(reply))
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

    /// Devuelve la salida abierta para el reposo.
    pub(crate) fn stop(mut self) -> Option<VirtualCameraOutput> {
        self.stop.store(true, Ordering::Release);
        self.join.take().and_then(|join| join.join().ok().flatten())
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

pub(crate) fn start(mut config: ServiceConfig) -> Result<ServiceHandle, Box<StartError>> {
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
    // Si el hilo no llega a crearse, la salida vuelve con el error.
    let device = Arc::new(Mutex::new(config.output.device.take()));
    let thread_device = Arc::clone(&device);
    let join = thread::Builder::new()
        .name("maski-output".into())
        .spawn(move || {
            let mut device = thread_device
                .lock()
                .ok()
                .and_then(|mut device| device.take());
            let result = run_service(
                config,
                &mut device,
                thread_stop,
                command_rx,
                startup_tx.clone(),
                thread_report,
            );
            if let Err(error) = result {
                let _ = startup_tx.try_send(Err(error.clone()));
            }
            device
        })
        .map_err(|error| {
            Box::new(StartError {
                message: format!("No se pudo iniciar el pipeline: {error}"),
                output: device.lock().ok().and_then(|mut device| device.take()),
            })
        })?;

    let message = match startup_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => {
            return Ok(ServiceHandle {
                stop,
                join: Some(join),
                command_tx,
                report,
            });
        }
        Ok(Err(error)) => error,
        Err(_) => "El pipeline no respondió durante el inicio".into(),
    };
    stop.store(true, Ordering::Release);
    Err(Box::new(StartError {
        message,
        output: join.join().ok().flatten(),
    }))
}

/// Fuente activa del servicio.
enum ActiveSource {
    Camera(Box<CameraSource>),
    Veadotube(VeadotubeSource),
}

/// Primer plano recibido de la fuente.
enum SourceFrame {
    /// Webcam: imagen opaca y la última máscara del modelo, si hay.
    Camera(Arc<Vec<u8>>, Option<Mask>),
    /// veadotube: RGBA premultiplicado, ya encajado al tamaño de salida.
    Avatar(Arc<Vec<u8>>),
}

enum SourcePoll {
    Frame(SourceFrame),
    /// Sin frame nuevo: se conserva la última salida.
    Pending,
    /// La fuente perdió la señal: se publica el fondo de espera.
    NoSignal,
    /// La captura falló antes del primer frame publicado.
    Failed(String),
}

impl ActiveSource {
    fn start(
        source: SourceConfig,
        format: (u32, u32, u32),
        context: SourceContext,
    ) -> Result<Self, String> {
        Ok(match source {
            SourceConfig::Camera(camera) => {
                Self::Camera(Box::new(CameraSource::start(*camera, format, context)?))
            }
            SourceConfig::Veadotube(veadotube) => Self::Veadotube(VeadotubeSource::start(
                veadotube,
                (format.0, format.1),
                format.2,
                Some(context.metrics),
            )),
        })
    }

    fn kind(&self) -> SourceKind {
        match self {
            Self::Camera(_) => SourceKind::Camera,
            Self::Veadotube(_) => SourceKind::Veadotube,
        }
    }

    /// `deadline`: sin señal, cuándo toca publicar el siguiente frame del
    /// fondo de espera.
    fn poll(&mut self, startup_reported: bool, deadline: Option<Instant>) -> SourcePoll {
        match self {
            Self::Camera(camera) => match camera.poll(startup_reported) {
                CameraPoll::Frame(frame) => {
                    SourcePoll::Frame(SourceFrame::Camera(frame, camera.latest_mask()))
                }
                CameraPoll::Pending => SourcePoll::Pending,
                CameraPoll::Failed(error) => SourcePoll::Failed(error),
            },
            Self::Veadotube(veadotube) => match veadotube.poll(deadline) {
                VeadotubePoll::Frame(frame) => SourcePoll::Frame(SourceFrame::Avatar(frame)),
                VeadotubePoll::Pending => SourcePoll::Pending,
                VeadotubePoll::NoSignal => SourcePoll::NoSignal,
            },
        }
    }

    /// veadotube no usa modelo: el elegido se carga al volver a la cámara.
    fn swap_model(&self, model: LoadedModel) -> Result<(), String> {
        match self {
            Self::Camera(camera) => camera.swap_model(model),
            Self::Veadotube(_) => Ok(()),
        }
    }

    fn standby_changed(&mut self) {
        if let Self::Camera(camera) = self {
            camera.standby_changed();
        }
    }

    fn set_pace(&mut self, resting: bool, standby: bool) {
        if let Self::Camera(camera) = self {
            camera.set_pace(resting, standby);
        }
    }

    fn drain(&self) {
        match self {
            Self::Camera(camera) => camera.drain(),
            Self::Veadotube(veadotube) => veadotube.drain(),
        }
    }

    fn apply_controls(&mut self, settings: &NativeEffectSettings) {
        if let Self::Camera(camera) = self {
            camera.apply_controls(settings);
        }
    }

    fn per_second(
        &mut self,
        standby: bool,
        settings: &NativeEffectSettings,
        no_signal: bool,
        context: &SourceContext,
    ) {
        match self {
            Self::Camera(camera) => camera.per_second(standby, settings),
            Self::Veadotube(veadotube) => {
                let report = veadotube.report();
                if let Ok(mut engine) = context.engine.lock() {
                    engine.camera_connected =
                        report.state == VeadotubeState::Streaming && !no_signal;
                    if engine.state == EngineState::Running && !engine.standby {
                        engine.message = veadotube_message(
                            &report,
                            no_signal,
                            engine.consumer_connected,
                            &context.virtual_camera_path,
                        );
                    }
                }
            }
        }
    }
}

/// Estado de veadotube para el usuario, con la causa y qué hacer.
fn veadotube_message(
    report: &crate::veadotube_source::VeadotubeReport,
    no_signal: bool,
    consumer_connected: bool,
    output: &str,
) -> String {
    match &report.state {
        VeadotubeState::NotFound => {
            "veadotube no está abierto · se muestra el fondo de espera".into()
        }
        VeadotubeState::NoPipeWireOutput => {
            "veadotube no publica video: activa su servidor PipeWire en los ajustes del programa"
                .into()
        }
        VeadotubeState::Connecting => "Conectando con veadotube…".into(),
        VeadotubeState::NodeError => "El video de veadotube falló: reinicia veadotube".into(),
        VeadotubeState::Unavailable(error) => format!("veadotube no disponible: {error}"),
        VeadotubeState::Streaming if no_signal => {
            "veadotube sin señal · se muestra el fondo de espera".into()
        }
        VeadotubeState::Streaming if report.opaque => {
            "veadotube envía un fondo de color: elige el fondo «transparente» en su visualización"
                .into()
        }
        VeadotubeState::Streaming if report.fps > 0.0 && report.fps < 25.0 => format!(
            "veadotube envía {:.0} FPS: elige «limitado a 30» en sus ajustes",
            report.fps
        ),
        VeadotubeState::Streaming => {
            connection_message(SourceKind::Veadotube, true, consumer_connected, output)
        }
    }
}

/// `device`: la salida recibida del reposo o la que se abre aquí; queda ahí
/// al terminar, salvo si falló una escritura.
fn run_service(
    config: ServiceConfig,
    device: &mut Option<VirtualCameraOutput>,
    stop: Arc<AtomicBool>,
    command_rx: Receiver<ServiceCommand>,
    startup_tx: SyncSender<Result<(), String>>,
    report: Arc<ServiceReport>,
) -> Result<(), String> {
    let ServiceConfig {
        output: config,
        source: initial_source,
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
    let format = (config.width, config.height, config.fps);
    let mut source = ActiveSource::start(initial_source, format, context.clone())?;
    if let Ok(mut engine) = config.engine.lock() {
        engine.source = source.kind();
    }
    let output = match device {
        Some(output) => output,
        None => device.insert(VirtualCameraOutput::open(
            &config.virtual_camera_path,
            config.width,
            config.height,
            config.fps,
        )?),
    };
    let consumer_connected = Arc::new(AtomicBool::new(false));
    let consumer_thread = spawn_consumer_detection(
        Arc::clone(&config.engine),
        config.app.clone(),
        config.virtual_camera_path.clone(),
        Arc::clone(&consumer_connected),
        Arc::clone(&stop),
        output.producer(),
    );

    // PipeWire no siempre publica dispositivos v4l2loopback al WebView. La
    // vista previa viaja aparte, reducida a 640 px y sólo cuando la ventana
    // pide un frame; el canal de capacidad 1 nunca frena /dev/video10.
    let preview_stop = Arc::clone(&stop);
    let preview = Arc::clone(&config.preview);
    let (preview_tx, preview_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(1);
    let (preview_width, preview_height) = (config.width, config.height);
    let preview_thread = thread::Builder::new()
        .name("maski-preview".into())
        .spawn(move || {
            let mut encoder = PreviewEncoder::default();
            while !preview_stop.load(Ordering::Acquire) {
                let Ok(frame) = preview_rx.recv_timeout(Duration::from_millis(100)) else {
                    continue;
                };
                if let Ok(jpeg) = encoder.encode(&frame, preview_width, preview_height) {
                    preview.publish(jpeg);
                }
            }
        })
        .expect("no se pudo crear el hilo de la vista previa");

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
    let mut write_failed = false;
    let empty_foreground = Arc::new(vec![0; width * height * 4]);
    let frame_interval = Duration::from_secs_f64(1.0 / config.fps.max(1) as f64);
    let mut next_standby_frame = Instant::now();
    let mut was_standby = false;
    // La fuente perdió la señal (sólo veadotube): se muestra el fondo de espera.
    let mut no_signal = false;
    let mut last_preview = None::<Instant>;
    let mut rest = RestClock::default();
    let mut was_resting = false;
    let mut next_rest_frame = Instant::now();
    while !stop.load(Ordering::Acquire) {
        while let Ok(command) = command_rx.try_recv() {
            match command {
                ServiceCommand::SwapModel(model) => {
                    if let Err(error) = source.swap_model(*model) {
                        crate::diagnostics::record_error(&error);
                    }
                }
                ServiceCommand::SetSource(next, reply) => {
                    // La nueva arranca antes de soltar la anterior: si falla,
                    // sigue la actual. La salida nunca se cierra.
                    let result = ActiveSource::start(next, format, context.clone())
                        .map(|started| {
                            drop(std::mem::replace(&mut source, started));
                            if let Ok(mut metrics) = metrics.lock() {
                                metrics.clear_all();
                            }
                            no_signal = false;
                            source_changed(&config, source.kind());
                        })
                        .map_err(|error| format!("No se pudo cambiar de fuente: {error}"));
                    let _ = reply.send(result);
                }
            }
        }
        let watched = consumer_connected.load(Ordering::Acquire) || config.preview.visible();
        compositor.set_video_active(watched);
        let resting = startup_reported && rest.resting(watched, Instant::now());
        if resting != was_resting {
            was_resting = resting;
            // Al despertar se publica ya, y los FPS se miden desde aquí.
            next_standby_frame = Instant::now();
            frames = 0;
            fps_started = Instant::now();
            let status = config.engine.lock().ok().map(|mut engine| {
                engine.resting = resting;
                engine.clone()
            });
            emit_engine_status(config.app.as_ref(), status);
        }
        let standby = config.standby.load(Ordering::Acquire);
        source.set_pace(resting, standby);
        if standby != was_standby {
            source.standby_changed();
            next_standby_frame = Instant::now();
            was_standby = standby;
        }
        // La webcam ya entrega menos frames en reposo; veadotube, no.
        if resting && source.kind() == SourceKind::Veadotube && Instant::now() < next_rest_frame {
            source.drain();
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        let foreground = if standby {
            // La salida sigue a sus FPS aunque la fuente no entregue frames.
            // Nunca se reutiliza una imagen de la persona.
            source.drain();
            None
        } else {
            match source.poll(startup_reported, no_signal.then_some(next_standby_frame)) {
                SourcePoll::Frame(frame) => {
                    no_signal = false;
                    Some(frame)
                }
                SourcePoll::Pending => continue,
                SourcePoll::NoSignal => {
                    no_signal = true;
                    None
                }
                SourcePoll::Failed(error) => {
                    let _ = startup_tx.try_send(Err(error.clone()));
                    output_error = Some(error);
                    break;
                }
            }
        };
        if foreground.is_none() {
            let now = Instant::now();
            if now < next_standby_frame {
                thread::sleep((next_standby_frame - now).min(Duration::from_millis(10)));
                continue;
            }
            next_standby_frame = now
                + if resting {
                    REST_INTERVAL
                } else {
                    frame_interval
                };
        }
        let settings = config
            .settings
            .read()
            .map(|value| value.clone())
            .unwrap_or_default();
        if let Some(SourceFrame::Camera(..)) = &foreground {
            source.apply_controls(&settings);
        }
        let compose_started = Instant::now();
        let Some(composed) = composed_frames.acquire() else {
            continue;
        };
        let target = Arc::get_mut(composed).expect("slot exclusivo de composición");
        // Comprobar la pausa justo antes de componer evita publicar la fuente
        // si el usuario pausó mientras se esperaba el frame.
        let standby_now = config.standby.load(Ordering::Acquire);
        match &foreground {
            Some(SourceFrame::Camera(frame, mask)) => compositor.compose_output_into(
                frame,
                mask.as_ref(),
                &settings,
                standby_now,
                Instant::now(),
                target,
            ),
            Some(SourceFrame::Avatar(frame)) => compositor.compose_avatar_output_into(
                frame,
                &settings,
                standby_now,
                Instant::now(),
                target,
            ),
            None => compositor.compose_output_into(
                &empty_foreground,
                None,
                &settings,
                true,
                Instant::now(),
                target,
            ),
        }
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
                write_failed = true;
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
        if config.preview.wanted()
            && last_preview.is_none_or(|last| last.elapsed() >= PREVIEW_INTERVAL)
            && preview_tx.try_send(Arc::clone(composed)).is_ok()
        {
            last_preview = Some(Instant::now());
        }
        next_rest_frame = Instant::now() + REST_INTERVAL;
        frames += 1;
        if fps_started.elapsed() >= Duration::from_secs(1) {
            source.per_second(standby, &settings, no_signal, &context);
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
    // une antes de soltarla para que nunca ignore un descriptor reutilizado.
    let _ = consumer_thread.join();
    // Tras un error de escritura la salida no sirve para el reposo.
    if write_failed {
        *device = None;
    }
    let _ = preview_thread.join();
    let mut unexpected_status = None;
    if let Ok(mut engine) = config.engine.lock()
        && engine.state == EngineState::Running
    {
        engine.state = EngineState::Error;
        engine.standby = false;
        engine.camera_connected = false;
        engine.consumer_connected = false;
        engine.consumer_app = None;
        engine.resting = false;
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

/// Observa si alguien lee la cámara virtual, ignorando el descriptor propio
/// del productor. La usan el servicio y el reposo. Cada barrido de `/proc`
/// cuesta ~17 ms de CPU: se hace cuando alguien abre o cierra el nodo, cada
/// 500 ms mientras se confirma un cambio y, si no, cada 5 s. Sin inotify,
/// cada 500 ms. `connected` se activa con el primer lector visto, para salir
/// del reposo cuanto antes; el estado publicado espera a la confirmación.
pub(crate) fn spawn_consumer_detection(
    engine: Arc<Mutex<EngineStatus>>,
    app: Option<AppHandle>,
    path: String,
    connected: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    producer: (u32, Option<i32>),
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("maski-consumer".into())
        .spawn(move || {
            let opens = maski_linux::DeviceOpenWatcher::new(&path).ok();
            let mut tracker = ConsumerTracker::default();
            let mut current_app = None::<maski_linux::Application>;
            while !stop.load(Ordering::Acquire) {
                let reader = maski_linux::video_device_reader(&path, &[producer]).unwrap_or(None);
                let detected = reader.is_some();
                let confirmed = tracker.observe(detected);
                connected.store(detected || tracker.connected(), Ordering::Release);
                if let Some(state) = confirmed {
                    update_runtime_connections(
                        &engine,
                        app.as_ref(),
                        &path,
                        None,
                        Some(state),
                        None,
                    );
                }
                let reader_app = tracker
                    .connected()
                    .then(|| reader.and_then(maski_linux::application_of))
                    .flatten();
                if reader_app != current_app && (detected || !tracker.connected()) {
                    current_app = reader_app;
                    let status = engine.lock().ok().map(|mut engine| {
                        engine.consumer_app = current_app.as_ref().map(|app| app.name.clone());
                        engine.clone()
                    });
                    emit_engine_status(app.as_ref(), status);
                    if let (Some(app), Some(reader_app)) = (&app, &current_app) {
                        crate::commands::follow_application(app, Some(reader_app.id.clone()));
                    }
                }
                if let Some(app) = app.as_ref().filter(|_| !detected && !tracker.connected()) {
                    crate::commands::follow_application(app, None);
                }
                let settled = opens.is_some() && !tracker.pending();
                let interval = if settled {
                    CONSUMER_FALLBACK_INTERVAL
                } else {
                    CONSUMER_POLL_INTERVAL
                };
                let sleep_started = Instant::now();
                while sleep_started.elapsed() < interval && !stop.load(Ordering::Acquire) {
                    match &opens {
                        // Los avisos durante una confirmación sólo se descartan:
                        // el siguiente barrido ve el estado actual.
                        Some(opens) => {
                            let opened_or_closed =
                                opens.wait(Duration::from_millis(50)).unwrap_or(false);
                            if opened_or_closed && settled {
                                break;
                            }
                        }
                        None => thread::sleep(Duration::from_millis(50)),
                    }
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
                engine.source,
                engine.camera_connected,
                engine.consumer_connected,
                virtual_camera_path,
            );
        } else if engine.state == EngineState::Idle && engine.idle_output {
            engine.message = crate::idle_output::idle_message(engine.consumer_connected);
        }
        engine.clone()
    });
    // En reposo, el tooltip de la bandeja dice si una llamada ve la imagen de
    // espera.
    if let (Some(app), Some(status)) = (app, &status)
        && status.idle_output
    {
        crate::tray::sync_tray(app, &app.state::<crate::state::AppState>(), status);
    }
    emit_engine_status(app, status);
}

/// `source_connected`: la webcam entrega frames o veadotube tiene señal.
fn connection_message(
    source: SourceKind,
    source_connected: bool,
    consumer_connected: bool,
    output: &str,
) -> String {
    match (source, source_connected) {
        (SourceKind::Camera, false) => "Webcam desconectada · esperando reconexión…".to_string(),
        (SourceKind::Veadotube, false) => {
            "veadotube sin señal · se muestra el fondo de espera".to_string()
        }
        (_, true) if consumer_connected => format!("Cámara virtual en uso · {output}"),
        (SourceKind::Camera, true) => {
            format!("Efectos publicados en {output} · esperando consumidor")
        }
        (SourceKind::Veadotube, true) => {
            format!("Avatar publicado en {output} · esperando consumidor")
        }
    }
}

/// Tras cambiar de fuente: hasta el primer frame no hay señal ni métricas.
fn source_changed(config: &OutputConfig, kind: SourceKind) {
    let status = config.engine.lock().ok().map(|mut engine| {
        engine.source = kind;
        engine.camera_connected = false;
        engine.fps = 0;
        engine.latency = StageLatencies::default();
        engine.message = match kind {
            SourceKind::Camera => "Abriendo la webcam…",
            SourceKind::Veadotube => "Buscando veadotube…",
        }
        .into();
        engine.clone()
    });
    emit_engine_status(config.app.as_ref(), status);
}

pub(crate) fn emit_engine_status(app: Option<&AppHandle>, status: Option<EngineStatus>) {
    if let (Some(app), Some(status)) = (app, status) {
        let _ = app.emit("engine-status-changed", status);
    }
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// `(descriptor, destino)` de los descriptores abiertos del proceso.
    fn open_descriptors() -> Vec<(String, std::path::PathBuf)> {
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let target = std::fs::read_link(entry.path()).ok()?;
                Some((entry.file_name().to_string_lossy().into_owned(), target))
            })
            .collect()
    }

    /// Proceso hijo que se termina al soltarlo, también si la prueba falla:
    /// un FFmpeg huérfano dejaría ocupada la cámara virtual.
    pub(crate) struct ChildGuard(std::process::Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// TID de los hilos del proceso con ese nombre, de menor a mayor. Los
    /// hilos que crean las bibliotecas (CUDA) heredan el nombre del hilo
    /// donde se crean: el propio es el de menor TID, el más antiguo.
    fn threads_named(name: &str) -> Vec<u32> {
        let mut threads = std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                std::fs::read_to_string(entry.path().join("comm"))
                    .is_ok_and(|comm| comm.trim() == name)
            })
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect::<Vec<u32>>();
        threads.sort_unstable();
        threads
    }

    /// FFmpeg que lee la cámara virtual como una videollamada; `seconds`
    /// limita la lectura. Informa por `-progress` en un archivo (una tubería
    /// se llenaría en las lecturas largas y lo bloquearía).
    pub(crate) struct Reader {
        child: ChildGuard,
        progress: std::path::PathBuf,
    }

    impl Reader {
        pub(crate) fn start(path: &str, seconds: Option<u32>) -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let progress = std::env::temp_dir().join(format!(
                "maski-lector-{}-{}.txt",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut command = std::process::Command::new("ffmpeg");
            command
                .args(["-hide_banner", "-nostats", "-f", "v4l2", "-i"])
                .arg(path);
            if let Some(seconds) = seconds {
                command.args(["-t", &seconds.to_string()]);
            }
            let child = command
                .arg("-progress")
                .arg(&progress)
                .args(["-f", "null", "-"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            Self {
                child: ChildGuard(child),
                progress,
            }
        }

        fn running(&mut self) -> bool {
            self.child.0.try_wait().unwrap().is_none()
        }

        /// Termina la lectura si sigue y devuelve el stream anunciado, los
        /// frames recibidos y los FPS medios según sus marcas de tiempo.
        pub(crate) fn finish(mut self) -> (String, u64, f64) {
            let _ = self.child.0.kill();
            let _ = self.child.0.wait();
            let mut stderr = String::new();
            let _ =
                std::io::Read::read_to_string(self.child.0.stderr.as_mut().unwrap(), &mut stderr);
            let progress = std::fs::read_to_string(&self.progress).unwrap_or_default();
            let _ = std::fs::remove_file(&self.progress);
            let last = |key: &str| -> u64 {
                progress
                    .lines()
                    .filter_map(|line| line.strip_prefix(key))
                    .filter_map(|value| value.trim().parse().ok())
                    .next_back()
                    .unwrap_or_default()
            };
            let frames = last("frame=");
            let seconds = last("out_time_us=") as f64 / 1e6;
            let stream = stderr
                .lines()
                .find(|line| line.contains("Video:"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let fps = if seconds > 0.0 {
                frames as f64 / seconds
            } else {
                0.0
            };
            (stream, frames, fps)
        }
    }

    /// Guarda un frame de la cámara virtual tal como lo recibe quien la lee.
    pub(crate) fn dump_virtual_camera(path: &str, target: &std::ffi::OsStr) {
        let status = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "v4l2", "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-update", "1", "-y"])
            .arg(target)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "requiere webcam, v4l2loopback, PipeWire y FFmpeg; lee la cámara virtual"]
    fn switches_sources_without_closing_the_virtual_camera() {
        use crate::veadotube_source::{
            VeadotubeConfig,
            tests::{Producer, TempDirectory},
        };
        let physical = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| !device.is_virtual)
            .unwrap();
        let virtual_camera = maski_linux::maski_virtual_camera().unwrap();
        let descriptor = models::descriptor("rvm-mobilenetv3-fp32").unwrap();
        let model_path = models::model_path("rvm-mobilenetv3-fp32").unwrap();
        let load = || {
            LoadedModel::load(
                descriptor.clone(),
                &model_path,
                maski_linux::cuda_available(),
            )
            .unwrap()
        };
        // MASKI_VEADOTUBE_INSTANCES apunta a la carpeta de una instancia real
        // y aislada (HOME=/tmp/... veadotube-mini); sin ella, un emisor
        // sintético enlazado por el PID de un archivo de instancia.
        let real = std::env::var_os("MASKI_VEADOTUBE_INSTANCES").map(std::path::PathBuf::from);
        let directory = TempDirectory::new();
        directory.write_instance(0x10, std::process::id());
        let name = format!("maski-test-servicio-{}", std::process::id());
        let producer = real
            .is_none()
            .then(|| Producer::start(name.clone(), (320, 180), [0, 64, 128, 128]));
        let veadotube = || match &real {
            Some(instances) => SourceConfig::Veadotube(VeadotubeConfig {
                instances_directory: Some(instances.clone()),
                ..VeadotubeConfig::default()
            }),
            None => {
                directory.write_instance(0x10, std::process::id());
                SourceConfig::Veadotube(VeadotubeConfig {
                    node_prefix: name.clone(),
                    instances_directory: Some(directory.0.clone()),
                })
            }
        };
        let engine = Arc::new(Mutex::new(EngineStatus {
            state: EngineState::Running,
            ..EngineStatus::default()
        }));
        let handle = start(ServiceConfig {
            output: OutputConfig {
                device: None,
                virtual_camera_path: virtual_camera.clone(),
                width: 1280,
                height: 720,
                fps: 30,
                settings: Arc::new(RwLock::new(NativeEffectSettings {
                    // Claro, para que un halo oscuro en los bordes se vea.
                    background: BackgroundSource::Color([225, 225, 225]),
                    prioritize_frame_rate: true,
                    ..NativeEffectSettings::default()
                })),
                engine: Arc::clone(&engine),
                preview: Arc::new(Preview::new(false)),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            source: veadotube(),
        })
        .unwrap();
        let output_descriptor = || {
            open_descriptors()
                .into_iter()
                .filter(|(_, target)| target.to_str() == Some(virtual_camera.as_str()))
                .map(|(fd, _)| fd)
                .collect::<Vec<_>>()
        };
        let webcam_open = || {
            open_descriptors()
                .iter()
                .any(|(_, target)| target.to_str() == Some(physical.path.as_str()))
        };
        let settle = |label: &str| {
            thread::sleep(Duration::from_secs(4));
            let engine = engine.lock().unwrap().clone();
            eprintln!(
                "{label}: {:?}, {} FPS, señal {}, «{}»",
                engine.source, engine.fps, engine.camera_connected, engine.message
            );
            engine
        };
        // El servicio responde cuando la nueva fuente sustituye a la
        // anterior; mientras arranca una y se suelta la otra no publica.
        let switch = |source: SourceConfig, label: &str| {
            let started = Instant::now();
            handle.set_source(source).unwrap().wait().unwrap();
            eprintln!("cambio a {label}: {} ms", started.elapsed().as_millis());
        };
        let output = output_descriptor();
        assert_eq!(output.len(), 1);

        let status = settle("veadotube");
        assert_eq!(status.source, SourceKind::Veadotube);
        assert!(status.camera_connected && status.fps >= 27);
        assert!(!webcam_open() && threads_named("maski-inference").is_empty());
        // Quien lee recibe 720p a 30 FPS. v4l2loopback no admite dos
        // lectores a la vez: la muestra y el volcado van antes de la llamada.
        let mut sample = Reader::start(&virtual_camera, Some(5));
        let deadline = Instant::now() + Duration::from_secs(15);
        while sample.running() {
            assert!(Instant::now() < deadline, "FFmpeg no terminó de leer");
            thread::sleep(Duration::from_millis(100));
        }
        let (stream, frames, fps) = sample.finish();
        eprintln!("lector de 5 s: {frames} frames, {fps:.1} FPS · {stream}");
        assert!(stream.contains("1280x720") && fps >= 27.0, "{stream}");
        // MASKI_OUTPUT_DUMP guarda el frame publicado (fondo claro) para ver
        // los bordes del avatar.
        if let Some(target) = std::env::var_os("MASKI_OUTPUT_DUMP") {
            dump_virtual_camera(&virtual_camera, &target);
        }
        // Una «videollamada»: lee la cámara virtual durante todos los cambios.
        let mut consumer = Reader::start(&virtual_camera, None);

        let masks = handle.published_masks();
        switch(
            SourceConfig::Camera(Box::new(CameraConfig {
                camera_path: physical.path.clone(),
                model: load(),
            })),
            "la cámara",
        );
        let status = settle("cámara");
        assert_eq!(status.source, SourceKind::Camera);
        assert!(status.camera_connected && status.fps >= 27);
        assert!(handle.published_masks() > masks + 30);
        assert!(webcam_open());
        let inference = *threads_named("maski-inference")
            .first()
            .expect("hilo de inferencia");

        switch(veadotube(), "veadotube");
        let status = settle("veadotube otra vez");
        assert!(status.camera_connected && status.fps >= 27);
        // Soltar la cámara cierra la webcam y termina la inferencia, que
        // posee la sesión ONNX. CUDA conserva sus hilos de trabajo, creados
        // en la primera inferencia con el nombre de ese hilo.
        assert!(!webcam_open());
        assert!(!threads_named("maski-inference").contains(&inference));

        if let Some(producer) = producer {
            // veadotube se cierra (sin emisor ni archivo de instancia): fondo
            // de espera a los mismos FPS.
            drop(producer);
            for entry in std::fs::read_dir(&directory.0).unwrap() {
                std::fs::remove_file(entry.unwrap().path()).unwrap();
            }
            let status = settle("sin veadotube");
            assert!(!status.camera_connected && status.fps >= 27);
            assert!(
                status.message.contains("fondo de espera"),
                "{}",
                status.message
            );
        } else if std::env::var_os("MASKI_VEADOTUBE_RESTART").is_some() {
            // Quien lanzó la instancia real la cierra y la vuelve a abrir al
            // ver este aviso: Maski lo indica y se reconecta sola.
            eprintln!("reinicia veadotube ahora");
            let started = Instant::now();
            let mut message = String::new();
            let mut lost = false;
            let mut back = false;
            // Sin frames, el último se conserva 1 s sin publicar: los FPS
            // de ese segundo bajan y se informan, no se exigen.
            let mut lowest_fps = u32::MAX;
            while started.elapsed() < Duration::from_secs(90) && !back {
                thread::sleep(Duration::from_millis(250));
                let status = engine.lock().unwrap().clone();
                if status.message != message {
                    message = status.message.clone();
                    eprintln!(
                        "{:>5} ms: {} FPS, señal {}, «{message}»",
                        started.elapsed().as_millis(),
                        status.fps,
                        status.camera_connected
                    );
                }
                lowest_fps = lowest_fps.min(status.fps);
                lost |= !status.camera_connected;
                back = lost && status.camera_connected;
            }
            eprintln!("FPS mínimos durante el reinicio: {lowest_fps}");
            assert!(lost && back, "veadotube no se cerró o no volvió");
        }

        // Ni un cierre de la salida ni un corte para quien la lee.
        assert_eq!(output_descriptor(), output);
        assert!(consumer.running(), "FFmpeg perdió la cámara virtual");
        let (_, frames, fps) = consumer.finish();
        eprintln!("videollamada: {frames} frames, {fps:.1} FPS de media");
        engine.lock().unwrap().state = EngineState::Stopping;
        handle.stop();
    }

    /// Fondo de los soaks: `MASKI_SOAK_BACKGROUND` con una imagen o una
    /// carpeta `.video` de la biblioteca; sin ella, desenfoque.
    fn soak_background() -> BackgroundSource {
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
        }
    }

    /// Ticks de CPU (usuario y sistema) de un `stat` de `/proc`.
    fn cpu_ticks(stat: &std::path::Path) -> Option<u64> {
        let text = std::fs::read_to_string(stat).ok()?;
        // El nombre va entre paréntesis y puede llevar espacios.
        let fields: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
        Some(fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?)
    }

    /// Ticks de CPU por nombre de hilo, sumando los que lo comparten.
    pub(crate) fn thread_ticks() -> std::collections::BTreeMap<String, u64> {
        let mut ticks = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
            let Ok(name) = std::fs::read_to_string(entry.path().join("comm")) else {
                continue;
            };
            if let Some(used) = cpu_ticks(&entry.path().join("stat")) {
                *ticks.entry(name.trim().to_string()).or_default() += used;
            }
        }
        ticks
    }

    #[test]
    #[ignore = "requiere veadotube abierto (instancia aislada), v4l2loopback y FFmpeg; lee la cámara virtual 30 minutos"]
    fn sustains_the_veadotube_avatar_for_thirty_minutes() {
        use crate::veadotube_source::VeadotubeConfig;
        let duration = Duration::from_secs(
            std::env::var("MASKI_SOAK_SECONDS")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(1800),
        );
        // MASKI_VEADOTUBE_INSTANCES apunta a la carpeta de una instancia
        // aislada (HOME=/tmp/... veadotube-mini) para no usar la del usuario.
        let instances = std::env::var_os("MASKI_VEADOTUBE_INSTANCES")
            .map(std::path::PathBuf::from)
            .or_else(crate::veadotube::instances_directory);
        let virtual_camera = maski_linux::maski_virtual_camera().unwrap();
        let webcams: Vec<String> = maski_linux::list_video_devices()
            .into_iter()
            .filter(|device| !device.is_virtual)
            .map(|device| device.path)
            .collect();
        let webcam_open = || {
            open_descriptors().iter().any(|(_, target)| {
                webcams
                    .iter()
                    .any(|webcam| target.to_str() == Some(webcam.as_str()))
            })
        };
        let engine = Arc::new(Mutex::new(EngineStatus {
            state: EngineState::Running,
            source: SourceKind::Veadotube,
            ..EngineStatus::default()
        }));
        let handle = start(ServiceConfig {
            output: OutputConfig {
                device: None,
                virtual_camera_path: virtual_camera.clone(),
                width: 1280,
                height: 720,
                fps: 30,
                settings: Arc::new(RwLock::new(NativeEffectSettings {
                    background: soak_background(),
                    ..NativeEffectSettings::default()
                })),
                engine: Arc::clone(&engine),
                preview: Arc::new(Preview::new(
                    std::env::var_os("MASKI_SOAK_PREVIEW").is_some(),
                )),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            source: SourceConfig::Veadotube(VeadotubeConfig {
                instances_directory: instances,
                ..VeadotubeConfig::default()
            }),
        })
        .unwrap();
        let started = Instant::now();
        while !engine.lock().unwrap().camera_connected {
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "sin señal de veadotube: «{}»",
                engine.lock().unwrap().message
            );
            thread::sleep(Duration::from_millis(100));
        }
        // Una videollamada que lee la cámara virtual durante todo el soak.
        let mut consumer = Reader::start(&virtual_camera, None);
        thread::sleep(Duration::from_secs(10));
        let clock_ticks = std::process::Command::new("getconf")
            .arg("CLK_TCK")
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok()?.trim().parse().ok())
            .unwrap_or(100.0_f64);
        let process_stat = std::path::Path::new("/proc/self/stat");
        let window_start = (
            Instant::now(),
            cpu_ticks(process_stat).unwrap(),
            thread_ticks(),
        );
        let mut previous = (window_start.0, window_start.1);
        let mut fps_samples = Vec::new();
        let mut rss_samples = Vec::new();
        let mut without_signal = 0;
        let measured_until = window_start.0 + duration;
        while Instant::now() < measured_until {
            thread::sleep(
                measured_until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_secs(30)),
            );
            let status = engine.lock().unwrap().clone();
            let now = (Instant::now(), cpu_ticks(process_stat).unwrap());
            let cpu = 100.0 * (now.1 - previous.1) as f64
                / clock_ticks
                / (now.0 - previous.0).as_secs_f64();
            previous = now;
            let rss = current_rss_kib().unwrap_or_default();
            fps_samples.push(status.fps);
            rss_samples.push(rss);
            without_signal += usize::from(!status.camera_connected);
            eprintln!(
                "soak veadotube: {} s, {} FPS, señal {}, RSS {rss} KiB, CPU {cpu:.0} %, «{}»",
                (now.0 - window_start.0).as_secs(),
                status.fps,
                status.camera_connected,
                status.message
            );
            // Con veadotube nunca se abre la webcam ni se crea la inferencia.
            assert!(!webcam_open(), "se abrió una webcam");
            assert!(threads_named("maski-inference").is_empty());
            assert!(consumer.running(), "FFmpeg perdió la cámara virtual");
        }
        let window = window_start.0.elapsed().as_secs_f64();
        let process_cpu = 100.0 * (cpu_ticks(process_stat).unwrap() - window_start.1) as f64
            / clock_ticks
            / window;
        let threads_after = thread_ticks();
        let threads: Vec<String> = threads_after
            .iter()
            .filter_map(|(name, after)| {
                let cpu = 100.0 * after.saturating_sub(*window_start.2.get(name)?) as f64
                    / clock_ticks
                    / window;
                (cpu >= 0.5).then(|| format!("{name} {cpu:.1} %"))
            })
            .collect();
        let latency = engine.lock().unwrap().latency.clone();
        engine.lock().unwrap().state = EngineState::Stopping;
        handle.stop();
        let (stream, frames, consumer_fps) = consumer.finish();
        let min_fps = fps_samples.iter().copied().min().unwrap_or_default();
        let max_fps = fps_samples.iter().copied().max().unwrap_or_default();
        let average_fps = fps_samples.iter().map(|&fps| f64::from(fps)).sum::<f64>()
            / fps_samples.len().max(1) as f64;
        let rss_delta_kib = rss_samples
            .last()
            .zip(rss_samples.first())
            .map(|(last, first)| *last as i64 - *first as i64)
            .unwrap_or_default();
        eprintln!(
            "resultado soak veadotube: {:.0} s; FPS min/prom/max {min_fps}/{average_fps:.1}/{max_fps}; sin señal en {without_signal} de {} muestras; variación RSS {rss_delta_kib:+} KiB; CPU del proceso {process_cpu:.0} %; hilos: {}",
            window,
            fps_samples.len(),
            threads.join(", ")
        );
        eprintln!("lector: {frames} frames, {consumer_fps:.1} FPS · {stream}");
        eprintln!("latencias por etapa (ms): {latency:?}");
        let required_fps = std::env::var("MASKI_SOAK_MIN_FPS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(27);
        assert!(
            min_fps >= required_fps,
            "la salida no sostuvo {required_fps} FPS"
        );
        assert_eq!(without_signal, 0, "veadotube dejó de llegar");
        assert!(
            stream.contains("1280x720") && consumer_fps >= f64::from(required_fps),
            "{stream}"
        );
        assert!(
            rss_delta_kib <= 64 * 1024,
            "el RSS creció más de 64 MiB durante la prueba"
        );
    }

    /// Lo que capta `BurstOnsets`: los inicios de ráfaga y, para saber si la
    /// fuente va a tiempo real, las muestras llegadas tras el primer buffer y
    /// la hora del primero y del último.
    #[derive(Clone, Default)]
    struct Captured {
        onsets: Vec<Instant>,
        samples: u64,
        first: Option<Instant>,
        last: Option<Instant>,
    }

    impl Captured {
        /// Muestras por segundo según el reloj del sistema.
        fn rate(&self) -> Option<f64> {
            let seconds = (self.last? - self.first?).as_secs_f64();
            (seconds > 1.0).then(|| self.samples as f64 / seconds)
        }
    }

    /// Inicios de ráfaga en una fuente de audio: capta con el cuanto pedido
    /// (256 muestras, como en V0) y fecha cada inicio por su muestra.
    struct BurstOnsets {
        quit: pipewire::channel::Sender<()>,
        captured: Arc<Mutex<Captured>>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl BurstOnsets {
        fn start(target: String, quantum: u32) -> Self {
            use pipewire as pw;
            use pw::{properties::properties, spa};
            let (quit, quit_rx) = pw::channel::channel::<()>();
            let captured = Arc::new(Mutex::new(Captured::default()));
            let found = Arc::clone(&captured);
            let thread = thread::spawn(move || {
                pw::init();
                let mainloop = pw::main_loop::MainLoopRc::new(None).unwrap();
                let context = pw::context::ContextRc::new(&mainloop, None).unwrap();
                let core = context.connect_rc(None).unwrap();
                let latency = format!("{quantum}/48000");
                let stream = pw::stream::StreamRc::new(
                    core,
                    "maski-prueba-voz",
                    properties! {
                        *pw::keys::MEDIA_TYPE => "Audio",
                        *pw::keys::MEDIA_CATEGORY => "Capture",
                        "target.object" => target.as_str(),
                        // Sin la fuente no capta nada, ni el micrófono real.
                        "node.dont-fallback" => "true",
                        "node.latency" => latency.as_str(),
                    },
                )
                .unwrap();
                const RATE: f64 = 48_000.0;
                let mut loud = false;
                // Una ráfaga empieza tras 300 ms de silencio y acaba tras 50 ms.
                let mut quiet = 14_400_u64;
                let listener = stream
                    .add_local_listener_with_user_data(())
                    .process(move |stream, _| {
                        let Some(mut buffer) = stream.dequeue_buffer() else {
                            return;
                        };
                        let now = Instant::now();
                        let data = &mut buffer.datas_mut()[0];
                        let size = data.chunk().size() as usize;
                        let Some(bytes) = data.data() else {
                            return;
                        };
                        let samples: Vec<f32> = bytes[..size.min(bytes.len())]
                            .chunks_exact(4)
                            .map(|sample| f32::from_le_bytes(sample.try_into().unwrap()))
                            .collect();
                        let mut captured = found.lock().unwrap();
                        if captured.first.is_none() {
                            captured.first = Some(now);
                        } else {
                            captured.samples += samples.len() as u64;
                        }
                        captured.last = Some(now);
                        for (index, sample) in samples.iter().enumerate() {
                            if sample.abs() > 0.2 {
                                if !loud && quiet >= 14_400 {
                                    let ago = (samples.len() - index) as f64 / RATE;
                                    captured.onsets.push(now - Duration::from_secs_f64(ago));
                                }
                                loud = true;
                                quiet = 0;
                            } else {
                                quiet += 1;
                                loud &= quiet < 2_400;
                            }
                        }
                    })
                    .register()
                    .unwrap();
                let mut info = spa::param::audio::AudioInfoRaw::new();
                info.set_format(spa::param::audio::AudioFormat::F32LE);
                info.set_rate(48_000);
                info.set_channels(1);
                let format = spa::pod::serialize::PodSerializer::serialize(
                    std::io::Cursor::new(Vec::new()),
                    &spa::pod::Value::Object(spa::pod::Object {
                        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
                        id: spa::param::ParamType::EnumFormat.as_raw(),
                        properties: info.into(),
                    }),
                )
                .unwrap()
                .0
                .into_inner();
                let mut params = [spa::pod::Pod::from_bytes(&format).unwrap()];
                stream
                    .connect(
                        spa::utils::Direction::Input,
                        None,
                        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
                        &mut params,
                    )
                    .unwrap();
                let quit_loop = mainloop.clone();
                let _quit = quit_rx.attach(mainloop.loop_(), move |()| quit_loop.quit());
                mainloop.run();
                drop(listener);
            });
            Self {
                quit,
                captured,
                thread: Some(thread),
            }
        }

        fn finish(mut self) -> Captured {
            let _ = self.quit.send(());
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
            self.captured.lock().unwrap().clone()
        }
    }

    #[test]
    #[ignore = "requiere veadotube abierto (instancia aislada) con un micrófono virtual, v4l2loopback y ráfagas de audio en él"]
    fn measures_voice_to_virtual_camera_latency() {
        use crate::veadotube_source::VeadotubeConfig;
        use v4l::{io::traits::CaptureStream, video::Capture};
        // La fuente que oye veadotube; las ráfagas las reproduce otro proceso
        // en su entrada al ver «reproduce las ráfagas ahora». Una fuente
        // virtual necesita un reloj (p. ej. un pw-loopback con -g
        // pipewire.dummy): sin él, PipeWire la asigna al nodo de video de
        // veadotube, que avanza 1024 muestras por frame.
        let source =
            std::env::var("MASKI_VOICE_SOURCE").unwrap_or_else(|_| "maski-sin-microfono".into());
        // Las 18 ráfagas de la prueba duran 47,9 s: la ventana las cubre
        // enteras, también si enlazar el reproductor tarda un poco.
        let seconds = std::env::var("MASKI_VOICE_SECONDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(55);
        // 256 como en V0; el habitual del sistema es 1024.
        let quantum = std::env::var("MASKI_VOICE_QUANTUM")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(256);
        let instances = std::env::var_os("MASKI_VEADOTUBE_INSTANCES")
            .map(std::path::PathBuf::from)
            .or_else(crate::veadotube::instances_directory);
        let virtual_camera = maski_linux::maski_virtual_camera().unwrap();
        let engine = Arc::new(Mutex::new(EngineStatus {
            state: EngineState::Running,
            source: SourceKind::Veadotube,
            ..EngineStatus::default()
        }));
        let handle = start(ServiceConfig {
            output: OutputConfig {
                device: None,
                virtual_camera_path: virtual_camera.clone(),
                width: 1280,
                height: 720,
                fps: 30,
                settings: Arc::new(RwLock::new(NativeEffectSettings::default())),
                engine: Arc::clone(&engine),
                preview: Arc::new(Preview::new(false)),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            source: SourceConfig::Veadotube(VeadotubeConfig {
                instances_directory: instances,
                ..VeadotubeConfig::default()
            }),
        })
        .unwrap();
        let started = Instant::now();
        while !engine.lock().unwrap().camera_connected {
            assert!(started.elapsed() < Duration::from_secs(15), "sin señal");
            thread::sleep(Duration::from_millis(100));
        }
        // Quien lee la cámara virtual: la hora de llegada de cada frame y una
        // firma de su luma (una muestra cada 8 píxeles de cada 4 filas).
        let reading = Arc::new(AtomicBool::new(true));
        let reader = {
            let reading = Arc::clone(&reading);
            let path = virtual_camera.clone();
            thread::spawn(move || {
                let device = v4l::Device::with_path(&path).unwrap();
                let format = device.format().unwrap();
                assert_eq!((format.width, format.height), (1280, 720));
                let stride = format.stride as usize;
                let mut stream = v4l::io::mmap::Stream::with_buffers(
                    &device,
                    v4l::buffer::Type::VideoCapture,
                    4,
                )
                .unwrap();
                let mut frames = Vec::new();
                while reading.load(Ordering::Acquire) {
                    let (data, _) = stream.next().unwrap();
                    let arrived = Instant::now();
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    for row in data.chunks(stride).step_by(4) {
                        // YUYV: la luma va en los bytes pares.
                        for luma in row.iter().step_by(16) {
                            std::hash::Hasher::write_u8(&mut hasher, *luma);
                        }
                    }
                    frames.push((arrived, std::hash::Hasher::finish(&hasher)));
                }
                frames
            })
        };
        let capture = BurstOnsets::start(source, quantum);
        thread::sleep(Duration::from_secs(1));
        eprintln!("reproduce las ráfagas ahora");
        thread::sleep(Duration::from_secs(seconds));
        let captured = capture.finish();
        reading.store(false, Ordering::Release);
        let frames = reader.join().unwrap();
        engine.lock().unwrap().state = EngineState::Stopping;
        handle.stop();
        // Con otro ritmo, la hora de cada inicio no sería la de su muestra.
        let rate = captured.rate().expect("la fuente no entregó audio");
        assert!(
            (rate / 48_000.0 - 1.0).abs() < 0.02,
            "la fuente va a {rate:.0} muestras/s y no a 48 000: ¿tiene reloj propio?"
        );
        let onsets = captured.onsets;
        // Cambios de imagen que ve quien lee la cámara virtual.
        let changes: Vec<Instant> = frames
            .windows(2)
            .filter(|pair| pair[0].1 != pair[1].1)
            .map(|pair| pair[1].0)
            .collect();
        eprintln!(
            "{} frames leídos, {} cambios de imagen, {} ráfagas, fuente a {rate:.0} muestras/s",
            frames.len(),
            changes.len(),
            onsets.len()
        );
        let mut latencies = Vec::new();
        let mut moving = 0;
        for onset in &onsets {
            // Un parpadeo o la animación de la ráfaga anterior en curso haría
            // pasar su cambio por la respuesta a la voz.
            if changes
                .iter()
                .any(|change| *change <= *onset && *onset - *change < Duration::from_millis(300))
            {
                moving += 1;
                continue;
            }
            if let Some(change) = changes.iter().find(|change| **change > *onset) {
                let latency = (*change - *onset).as_secs_f64() * 1000.0;
                eprintln!("ráfaga → primer cambio en la cámara virtual: {latency:.1} ms");
                latencies.push(latency);
            }
        }
        latencies.sort_by(f64::total_cmp);
        assert!(latencies.len() >= 5, "pocas ráfagas medidas: {latencies:?}");
        eprintln!(
            "voz → cámara virtual con cuanto {quantum}: n={} p50={:.1} mín={:.1} máx={:.1} ms ({moving} descartadas con la imagen en movimiento)",
            latencies.len(),
            latencies[latencies.len() / 2],
            latencies[0],
            latencies[latencies.len() - 1]
        );
    }

    #[test]
    fn rests_only_after_a_while_without_viewers_and_wakes_at_once() {
        let start = Instant::now();
        let mut rest = RestClock::default();
        assert!(!rest.resting(true, start));
        assert!(!rest.resting(false, start + Duration::from_secs(1)));
        assert!(!rest.resting(false, start + Duration::from_millis(3900)));
        assert!(rest.resting(false, start + Duration::from_secs(4)));
        assert!(!rest.resting(true, start + Duration::from_secs(5)));
        // La cuenta vuelve a empezar.
        assert!(!rest.resting(false, start + Duration::from_secs(6)));
        assert!(rest.resting(false, start + Duration::from_secs(9)));
    }

    /// Compara en el mismo proceso la CPU con la ventana a la vista (el ritmo
    /// de antes, también sin nadie mirando), en reposo y con un lector.
    #[test]
    #[ignore = "requiere una webcam, v4l2loopback, FFmpeg y un minuto; ocupa la cámara virtual"]
    fn measures_the_cost_with_and_without_viewers() {
        let physical = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| !device.is_virtual)
            .expect("no hay webcam");
        let virtual_camera = maski_linux::maski_virtual_camera().expect("no hay cámara virtual");
        let model_id =
            std::env::var("MASKI_SOAK_MODEL").unwrap_or_else(|_| "rvm-mobilenetv3-fp32".into());
        let path = models::model_path(&model_id).unwrap();
        let descriptor = models::descriptor(&model_id).unwrap();
        let model =
            LoadedModel::load(descriptor.clone(), &path, maski_linux::cuda_available()).unwrap();
        let engine = Arc::new(Mutex::new(EngineStatus {
            state: EngineState::Running,
            backend: descriptor.name,
            ..EngineStatus::default()
        }));
        let preview = Arc::new(Preview::new(true));
        let handle = start(ServiceConfig {
            output: OutputConfig {
                device: None,
                virtual_camera_path: virtual_camera.clone(),
                width: 1280,
                height: 720,
                fps: 30,
                settings: Arc::new(RwLock::new(NativeEffectSettings {
                    background: soak_background(),
                    ..NativeEffectSettings::default()
                })),
                engine: Arc::clone(&engine),
                preview: Arc::clone(&preview),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            source: SourceConfig::Camera(Box::new(CameraConfig {
                camera_path: physical.path,
                model,
            })),
        })
        .unwrap();
        // CPU de un núcleo (100 ticks por segundo) y máscaras por segundo.
        let measure = |label: &str| {
            thread::sleep(Duration::from_secs(5));
            let (ticks, masks, started) =
                (thread_ticks(), handle.published_masks(), Instant::now());
            thread::sleep(Duration::from_secs(10));
            let seconds = started.elapsed().as_secs_f64();
            let mut threads: Vec<_> = thread_ticks()
                .into_iter()
                .map(|(name, used)| {
                    let before = ticks.get(&name).copied().unwrap_or_default();
                    (used.saturating_sub(before) as f64 / seconds, name)
                })
                .collect();
            threads.sort_by(|a, b| b.0.total_cmp(&a.0));
            let total: f64 = threads.iter().map(|(used, _)| used).sum();
            let rate = (handle.published_masks() - masks) as f64 / seconds;
            threads.truncate(5);
            eprintln!("{label}: {total:.1} % de un núcleo, {rate:.1} máscaras/s · {threads:.1?}");
            (total, rate)
        };
        let (watched, _) = measure("a la vista");
        preview.set_visible(false);
        let (resting, resting_rate) = measure("en reposo");
        assert!(engine.lock().unwrap().resting);
        let reader = Reader::start(&virtual_camera, None);
        let opened = Instant::now();
        while engine.lock().unwrap().resting {
            assert!(opened.elapsed() < Duration::from_secs(5), "no despertó");
            thread::sleep(Duration::from_millis(5));
        }
        eprintln!(
            "despierta {} ms después de lanzar el lector",
            opened.elapsed().as_millis()
        );
        measure("con un lector");
        let (stream, frames, fps) = reader.finish();
        eprintln!("lector: {stream} · {frames} frames · {fps:.1} FPS");
        engine.lock().unwrap().state = EngineState::Stopping;
        handle.stop();
        assert!(resting_rate < 3.0, "{resting_rate:.1} máscaras/s en reposo");
        assert!(resting < watched / 2.0, "{watched:.1} % → {resting:.1} %");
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
        let settings = Arc::new(RwLock::new(NativeEffectSettings {
            background: soak_background(),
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
            source: crate::types::SourceKind::Camera,
            standby: false,
            selected_camera: Some(physical.path.clone()),
            virtual_camera: Some(virtual_camera.clone()),
            idle_output: false,
            camera_connected: true,
            consumer_connected: false,
            consumer_app: None,
            resting: false,
            fps: 0,
            latency: StageLatencies::default(),
            backend: descriptor.name,
            message: "Prueba de pipeline".into(),
        }));
        let started = Instant::now();
        let handle = start(ServiceConfig {
            output: OutputConfig {
                device: None,
                virtual_camera_path: virtual_camera,
                width: 1280,
                height: 720,
                fps: 30,
                settings: Arc::clone(&settings),
                engine: Arc::clone(&engine),
                // Sin lector: a la vista, para que no entre en reposo.
                preview: Arc::new(Preview::new(true)),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            source: SourceConfig::Camera(Box::new(CameraConfig {
                camera_path: physical.path.clone(),
                model: loaded,
            })),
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
