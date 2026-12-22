//! Fuente de cámara del servicio de salida: captura V4L2, inferencia RVM,
//! exposición y brillo de la webcam. Entrega al servicio cada frame nuevo y la
//! última máscara publicada; nunca escribe en la cámara virtual.
use crate::{
    capture::{
        AutomaticExposure, CameraBrightness, CaptureSession, CaptureSignals, CaptureTarget,
        ExposureUpdate, FrameRateExposure,
    },
    pipeline::{
        CameraBrightnessSetting, InferencePreprocessor, LoadedModel, LumaMeter, MODEL_STAGES,
        NativeEffectSettings, Stage, TemporalMaskSmoother, person_luma, process_alpha,
    },
    service::{SourceContext, emit_engine_status, update_runtime_connections},
    types::EngineStatus,
};
use maski_core::{InputSize, Mask};
use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::AppHandle;

const CAPTURE_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const CAPTURE_STALL_TIMEOUT: Duration = Duration::from_secs(3);
/// Espera de la máscara propia de un frame en reposo.
const FRESH_MASK_TIMEOUT: Duration = Duration::from_millis(400);

/// Webcam y modelo con que arranca la fuente.
pub(crate) struct CameraConfig {
    pub camera_path: String,
    pub model: LoadedModel,
}

enum InferenceCommand {
    Swap(LoadedModel),
}

/// Resultado de esperar el siguiente frame de la webcam.
pub(crate) enum CameraPoll {
    /// Frame nuevo, ya enviado a la inferencia.
    Frame(Arc<Vec<u8>>),
    /// Sin frame todavía (espera corta o reconexión): el servicio vuelve a
    /// preguntar sin publicar.
    Pending,
    /// La captura falló antes del primer frame publicado.
    Failed(String),
}

pub(crate) struct CameraSource {
    context: SourceContext,
    width: u32,
    height: u32,
    fps: u32,
    /// Propio de la fuente: detiene captura e inferencia sin parar la salida.
    stop: Arc<AtomicBool>,
    /// La captura decodifica sólo un frame cada `REST_INTERVAL`.
    capture_resting: Arc<AtomicBool>,
    /// El siguiente frame espera su propia máscara: en reposo la anterior es
    /// de medio segundo antes y podría destapar la habitación.
    align_mask: bool,
    capture_target: CaptureTarget,
    capture: Option<CaptureSession>,
    current_camera_path: String,
    camera_connected: bool,
    next_capture_attempt: Instant,
    last_capture_frame: Instant,
    // Exposición fija mientras el perfil prioriza la fluidez; al soltarla se
    // restaura la configuración original de la cámara.
    exposure: Option<FrameRateExposure>,
    exposure_unavailable: bool,
    // Sin Fluidez la cámara elige la exposición: mejor imagen con poca luz a
    // costa de FPS. También se restaura al soltarla.
    auto_exposure: Option<AutomaticExposure>,
    auto_exposure_unavailable: bool,
    // Brillo de la webcam; se abre al elegir Manual o Automático.
    brightness: Option<CameraBrightness>,
    brightness_unavailable: bool,
    brightness_settling: bool,
    latest_mask: Arc<RwLock<Option<Mask>>>,
    reset_stream: Arc<AtomicBool>,
    stream_generation: Arc<AtomicU64>,
    luma_meter: Arc<Mutex<LumaMeter>>,
    inference_tx: Option<SyncSender<Arc<Vec<u8>>>>,
    command_tx: mpsc::Sender<InferenceCommand>,
    inference_thread: Option<JoinHandle<()>>,
}

impl CameraSource {
    pub(crate) fn start(
        config: CameraConfig,
        (width, height, fps): (u32, u32, u32),
        context: SourceContext,
    ) -> Result<Self, String> {
        let (inference_tx, inference_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(1);
        let (command_tx, command_rx) = mpsc::channel();
        let mut source = Self {
            capture_target: CaptureTarget::new(&config.camera_path),
            current_camera_path: config.camera_path.clone(),
            context,
            width,
            height,
            fps,
            stop: Arc::new(AtomicBool::new(false)),
            capture_resting: Arc::new(AtomicBool::new(false)),
            align_mask: false,
            capture: None,
            camera_connected: false,
            next_capture_attempt: Instant::now(),
            last_capture_frame: Instant::now(),
            exposure: None,
            exposure_unavailable: false,
            auto_exposure: None,
            auto_exposure_unavailable: false,
            brightness: None,
            brightness_unavailable: false,
            brightness_settling: false,
            latest_mask: Arc::new(RwLock::new(None)),
            reset_stream: Arc::new(AtomicBool::new(false)),
            stream_generation: Arc::new(AtomicU64::new(0)),
            luma_meter: Arc::new(Mutex::new(LumaMeter::default())),
            inference_tx: Some(inference_tx),
            command_tx,
            inference_thread: None,
        };
        // Se aplica antes de abrir la captura porque algunas cámaras sólo
        // adoptan la exposición al iniciar el stream.
        if source
            .context
            .settings
            .read()
            .is_ok_and(|settings| settings.prioritize_frame_rate)
        {
            match FrameRateExposure::apply(&config.camera_path, fps) {
                Ok(applied) => source.exposure = Some(applied),
                Err(error) => {
                    source.exposure_unavailable = true;
                    publish_exposure_message(
                        &source.context.engine,
                        source.context.app.as_ref(),
                        &error,
                    );
                }
            }
        } else {
            match AutomaticExposure::apply(&config.camera_path) {
                Ok(applied) => source.auto_exposure = Some(applied),
                Err(error) => {
                    source.auto_exposure_unavailable = true;
                    publish_auto_exposure_message(
                        &source.context.engine,
                        source.context.app.as_ref(),
                        &error,
                    );
                }
            }
        }
        source.capture = Some(CaptureSession::spawn(
            width,
            height,
            fps,
            &config.camera_path,
            source.capture_signals(),
            Arc::clone(&source.context.metrics),
        )?);
        source.inference_thread =
            Some(source.spawn_inference(config.model, inference_rx, command_rx));
        Ok(source)
    }

    pub(crate) fn swap_model(&self, model: LoadedModel) -> Result<(), String> {
        self.command_tx
            .send(InferenceCommand::Swap(model))
            .map_err(|_| "El pipeline dejó de aceptar modelos".to_string())
    }

    fn capture_signals(&self) -> CaptureSignals {
        CaptureSignals {
            stop: Arc::clone(&self.stop),
            resting: Arc::clone(&self.capture_resting),
        }
    }

    /// En reposo o en pausa la captura decodifica lo mínimo. La webcam sigue
    /// abierta para volver con el siguiente frame.
    pub(crate) fn set_pace(&mut self, resting: bool, standby: bool) {
        self.capture_resting
            .store(resting || standby, Ordering::Release);
        self.align_mask = !standby && (resting || self.align_mask);
    }

    /// Espera una máscara posterior a `published`; devuelve si llegó.
    fn wait_for_fresh_mask(&self, published: u64) -> bool {
        let started = Instant::now();
        while self.context.report.published_masks.load(Ordering::Acquire) == published {
            if started.elapsed() >= FRESH_MASK_TIMEOUT {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
        true
    }

    fn spawn_inference(
        &self,
        mut model: LoadedModel,
        inference_rx: Receiver<Arc<Vec<u8>>>,
        command_rx: Receiver<InferenceCommand>,
    ) -> JoinHandle<()> {
        let inference_stop = Arc::clone(&self.stop);
        let inference_reset = Arc::clone(&self.reset_stream);
        let inference_generation = Arc::clone(&self.stream_generation);
        let inference_settings = Arc::clone(&self.context.settings);
        let inference_standby = Arc::clone(&self.context.standby);
        let inference_mask = Arc::clone(&self.latest_mask);
        let inference_metrics = Arc::clone(&self.context.metrics);
        let engine_for_inference = Arc::clone(&self.context.engine);
        let inference_meter = Arc::clone(&self.luma_meter);
        let report = Arc::clone(&self.context.report);
        let (width, height) = (self.width as usize, self.height as usize);
        thread::Builder::new()
            .name("maski-inference".into())
            .spawn(move || {
                // Se resuelve con los ajustes de cada frame, empezando por el primero.
                let mut active_input = None::<(InputSize, InferencePreprocessor)>;
                let mut temporal_smoother = TemporalMaskSmoother::default();
                while !inference_stop.load(Ordering::Acquire) {
                    if inference_reset.swap(false, Ordering::AcqRel) {
                        model.segmenter.reset();
                        temporal_smoother.clear();
                        if let Ok(mut metrics) = inference_metrics.lock() {
                            metrics.clear_all();
                        }
                        if let Ok(mut latest) = inference_mask.write() {
                            *latest = None;
                        }
                    }
                    while let Ok(command) = command_rx.try_recv() {
                        match command {
                            InferenceCommand::Swap(next) => {
                                model = next;
                                temporal_smoother.clear();
                                if let Ok(mut metrics) = inference_metrics.lock() {
                                    metrics.clear(&MODEL_STAGES);
                                }
                                if let Ok(mut engine) = engine_for_inference.lock() {
                                    engine.backend =
                                        format!("{} · {}", model.descriptor.name, model.backend);
                                    engine.message = "Modelo cambiado en vivo".into();
                                }
                            }
                        }
                    }
                    let Ok(frame) = inference_rx.recv_timeout(Duration::from_millis(30)) else {
                        continue;
                    };
                    if inference_standby.load(Ordering::Acquire) {
                        continue;
                    }
                    let generation = inference_generation.load(Ordering::Acquire);
                    let settings = inference_settings
                        .read()
                        .map(|value| value.clone())
                        .unwrap_or_default();
                    // La calidad puede cambiar en vivo y otro modelo puede usar
                    // otro backend. Al cambiar la entrada, el motor descarta su
                    // estado y se reinicia el historial; el compositor se adapta
                    // a la nueva máscara.
                    let (next_input, changed) =
                        model
                            .segmenter
                            .configure(settings.quality, width as u32, height as u32);
                    if changed
                        || active_input
                            .as_ref()
                            .is_none_or(|(input, _)| *input != next_input)
                    {
                        if active_input.is_some() {
                            temporal_smoother.clear();
                            if let Ok(mut metrics) = inference_metrics.lock() {
                                metrics.clear(&MODEL_STAGES);
                            }
                        }
                        active_input = Some((next_input, InferencePreprocessor::new(next_input)));
                        report.rvm_width.store(next_input.width, Ordering::Release);
                    }
                    let (_, preprocessor) = active_input.as_mut().expect("entrada resuelta");
                    let started = Instant::now();
                    let source = preprocessor.preprocess(&frame, width as u32, height as u32);
                    let preprocessed = Instant::now();
                    let result = source.and_then(|source| {
                        model
                            .segmenter
                            .segment(source)
                            .map_err(|error| error.to_string())
                    });
                    let inferred = Instant::now();
                    match result {
                        Ok(alpha) => {
                            let mask = process_alpha(
                                alpha,
                                settings.detection_sensitivity,
                                settings.edge_softness,
                            );
                            let mask = temporal_smoother.smooth(mask, settings.temporal_smoothing);
                            // El brillo automático mide el frame reducido que vio
                            // el modelo, sin el tono de Maski; tiene el tamaño de
                            // la máscara.
                            if settings.camera_brightness == CameraBrightnessSetting::Automatic
                                && let Some(luma) = person_luma(&preprocessor.reduced_rgba, &mask)
                                && let Ok(mut meter) = inference_meter.lock()
                            {
                                meter.sum += luma;
                                meter.count += 1;
                            }
                            if let Ok(mut metrics) = inference_metrics.lock() {
                                metrics.record(Stage::Preprocess, preprocessed - started);
                                metrics.record(Stage::Inference, inferred - preprocessed);
                                metrics.record(Stage::Postprocess, inferred.elapsed());
                            }
                            if !inference_standby.load(Ordering::Acquire)
                                && !inference_reset.load(Ordering::Acquire)
                                && generation == inference_generation.load(Ordering::Acquire)
                                && let Ok(mut latest) = inference_mask.write()
                            {
                                *latest = Some(mask);
                                report.published_masks.fetch_add(1, Ordering::AcqRel);
                            }
                        }
                        Err(error) => {
                            if let Ok(mut engine) = engine_for_inference.lock() {
                                engine.message = format!("Error de inferencia: {error}");
                                crate::diagnostics::record_error(&engine.message);
                            }
                        }
                    }
                }
            })
            .expect("no se pudo crear el hilo de inferencia")
    }

    /// Al entrar o salir de la espera se descarta la máscara anterior: nunca se
    /// reutiliza una imagen de la persona de antes de la pausa.
    pub(crate) fn standby_changed(&mut self) {
        self.stream_generation.fetch_add(1, Ordering::AcqRel);
        self.reset_stream.store(true, Ordering::Release);
        if let Ok(mut mask) = self.latest_mask.write() {
            *mask = None;
        }
        self.drain();
        self.last_capture_frame = Instant::now();
    }

    /// Descarta los frames de la webcam sin usarlos.
    pub(crate) fn drain(&self) {
        if let Some(session) = self.capture.as_ref() {
            while session.frame_rx.try_recv().is_ok() {}
        }
    }

    /// Espera el siguiente frame (hasta 100 ms) y lo envía a la inferencia.
    /// Reabre la webcam cada segundo si se desconectó.
    pub(crate) fn poll(&mut self, startup_reported: bool) -> CameraPoll {
        if self.capture.is_none() {
            if self.next_capture_attempt <= Instant::now() {
                if let Some(path) = self.capture_target.resolve() {
                    match CaptureSession::spawn(
                        self.width,
                        self.height,
                        self.fps,
                        &path,
                        self.capture_signals(),
                        Arc::clone(&self.context.metrics),
                    ) {
                        Ok(session) => {
                            self.current_camera_path = path;
                            self.capture = Some(session);
                            self.last_capture_frame = Instant::now();
                        }
                        Err(error) => {
                            update_recovery_message(
                                &self.context.engine,
                                self.context.app.as_ref(),
                                &error,
                            );
                        }
                    }
                }
                self.next_capture_attempt = Instant::now() + CAPTURE_RETRY_INTERVAL;
            }
            thread::sleep(Duration::from_millis(50));
            return CameraPoll::Pending;
        }

        let received = self
            .capture
            .as_ref()
            .expect("la sesión fue comprobada")
            .frame_rx
            .recv_timeout(Duration::from_millis(100));
        let frame = match received {
            Ok(frame) => frame,
            Err(error) => {
                if error == RecvTimeoutError::Timeout {
                    let exited = self
                        .capture
                        .as_mut()
                        .is_some_and(CaptureSession::has_exited);
                    if !exited && self.last_capture_frame.elapsed() < CAPTURE_STALL_TIMEOUT {
                        return CameraPoll::Pending;
                    }
                }
                let capture_error = self.disconnect();
                if !startup_reported && let Some(error) = capture_error {
                    return CameraPoll::Failed(format!(
                        "FFmpeg no pudo iniciar la captura: {error}"
                    ));
                }
                self.exposure = None;
                self.exposure_unavailable = false;
                self.auto_exposure = None;
                self.auto_exposure_unavailable = false;
                self.brightness = None;
                self.brightness_unavailable = false;
                self.next_capture_attempt = Instant::now() + CAPTURE_RETRY_INTERVAL;
                return CameraPoll::Pending;
            }
        };
        self.last_capture_frame = Instant::now();
        if !self.camera_connected {
            self.camera_connected = true;
            update_runtime_connections(
                &self.context.engine,
                self.context.app.as_ref(),
                &self.context.virtual_camera_path,
                Some(true),
                None,
                Some(&self.current_camera_path),
            );
        }
        let published = self.context.report.published_masks.load(Ordering::Acquire);
        let sent = self
            .inference_tx
            .as_ref()
            .is_some_and(|inference_tx| inference_tx.try_send(Arc::clone(&frame)).is_ok());
        if std::mem::take(&mut self.align_mask) && !(sent && self.wait_for_fresh_mask(published)) {
            return CameraPoll::Pending;
        }
        CameraPoll::Frame(frame)
    }

    pub(crate) fn latest_mask(&self) -> Option<Mask> {
        self.latest_mask.read().ok().and_then(|value| value.clone())
    }

    fn disconnect(&mut self) -> Option<String> {
        let error = self
            .capture
            .take()
            .and_then(CaptureSession::stop_with_error);
        self.reset_stream.store(true, Ordering::Release);
        if let Ok(mut mask) = self.latest_mask.write() {
            *mask = None;
        }
        self.camera_connected = false;
        update_runtime_connections(
            &self.context.engine,
            self.context.app.as_ref(),
            &self.context.virtual_camera_path,
            Some(false),
            None,
            None,
        );
        if let Some(error) = &error {
            update_recovery_message(
                &self.context.engine,
                self.context.app.as_ref(),
                &format!("FFmpeg: {error}"),
            );
        }
        error
    }

    /// Aplica exposición y brillo de la webcam con los ajustes del frame.
    pub(crate) fn apply_controls(&mut self, settings: &NativeEffectSettings) {
        let engine = Arc::clone(&self.context.engine);
        let app = self.context.app.clone();
        let (engine, app) = (&engine, app.as_ref());
        // Se suelta un control antes de aplicar el otro: cada uno restaura el
        // modo que encontró y ambos parten del estado original de la cámara.
        let mut restart_capture = false;
        if !settings.prioritize_frame_rate {
            // Soltar Fluidez también cambia el modo. Aunque apply encuentre
            // ya el automático restaurado, la LifeCam necesita otro stream.
            restart_capture = self.exposure.take().is_some();
            self.exposure_unavailable = false;
            if self.auto_exposure.is_none() && !self.auto_exposure_unavailable {
                match AutomaticExposure::apply(&self.current_camera_path) {
                    Ok(applied) => {
                        restart_capture |= applied.changed();
                        self.auto_exposure = Some(applied);
                    }
                    Err(error) => {
                        self.auto_exposure_unavailable = true;
                        publish_auto_exposure_message(engine, app, &error);
                    }
                }
            }
        } else if self.exposure.is_none() && !self.exposure_unavailable {
            restart_capture = self
                .auto_exposure
                .take()
                .is_some_and(|control| control.changed());
            self.auto_exposure_unavailable = false;
            match FrameRateExposure::apply(&self.current_camera_path, self.fps) {
                Ok(applied) => {
                    self.exposure = Some(applied);
                    restart_capture = true;
                }
                Err(error) => {
                    self.exposure_unavailable = true;
                    publish_exposure_message(engine, app, &error);
                }
            }
        }
        if restart_capture {
            self.respawn_capture();
        }
        // Al volver a «Sin cambios», desconectar o detener, soltar el control
        // restaura el brillo que tenía la cámara.
        if settings.camera_brightness == CameraBrightnessSetting::Unchanged {
            self.brightness = None;
            self.brightness_unavailable = false;
        } else if self.brightness.is_none() && !self.brightness_unavailable {
            match CameraBrightness::open(&self.current_camera_path) {
                Ok(control) => {
                    self.brightness = Some(control);
                    self.brightness_settling = false;
                    if let Ok(mut meter) = self.luma_meter.lock() {
                        meter.take_average();
                    }
                }
                Err(error) => {
                    self.brightness_unavailable = true;
                    publish_brightness_message(engine, app, &error);
                }
            }
        }
        if let (Some(control), CameraBrightnessSetting::Manual(percent)) =
            (self.brightness.as_mut(), settings.camera_brightness)
            && let Err(error) = control.set_percent(percent)
        {
            self.brightness = None;
            self.brightness_unavailable = true;
            publish_brightness_message(engine, app, &format!("no se pudo ajustar ({error})"));
        }
        self.context.report.camera_brightness.store(
            self.brightness
                .as_ref()
                .map_or(i64::MIN, CameraBrightness::value),
            Ordering::Release,
        );
    }

    /// Ajustes una vez por segundo: exposición según la cadencia de la cámara
    /// y brillo automático según la luminancia de la persona.
    pub(crate) fn per_second(&mut self, standby: bool, settings: &NativeEffectSettings) {
        if !standby && let Some(control) = self.exposure.as_mut() {
            let (cadence, samples) = self
                .context
                .metrics
                .lock()
                .map(|metrics| metrics.capture_cadence())
                .unwrap_or((None, 0));
            match control.observe(cadence, samples) {
                ExposureUpdate::Unchanged => {}
                ExposureUpdate::Adjusted => self.respawn_capture(),
                ExposureUpdate::Failed(error) => {
                    self.exposure = None;
                    self.exposure_unavailable = true;
                    publish_exposure_message(
                        &self.context.engine,
                        self.context.app.as_ref(),
                        &error,
                    );
                }
            }
        }
        // Una corrección por segundo con la luminancia media de la persona.
        // Tras cada cambio se descarta un segundo: la cámara tarda algunos
        // frames en aplicarlo y la máscara llega con un frame de retraso.
        let measured = self
            .luma_meter
            .lock()
            .ok()
            .and_then(|mut meter| meter.take_average());
        if let Some(luma) = measured {
            self.context
                .report
                .person_luma
                .store(luma.to_bits(), Ordering::Release);
        }
        if !standby
            && settings.camera_brightness == CameraBrightnessSetting::Automatic
            && let Some(control) = self.brightness.as_mut()
        {
            if self.brightness_settling {
                self.brightness_settling = false;
            } else if let Some(luma) = measured {
                match control.observe(luma) {
                    Ok(changed) => self.brightness_settling = changed,
                    Err(error) => {
                        self.brightness = None;
                        self.brightness_unavailable = true;
                        publish_brightness_message(
                            &self.context.engine,
                            self.context.app.as_ref(),
                            &format!("no se pudo ajustar ({error})"),
                        );
                    }
                }
            }
        }
    }

    /// Reinicia sólo la captura, conservando máscara, salida e inferencia. Si
    /// la cámara no vuelve, `poll` la reintenta como en una desconexión.
    fn respawn_capture(&mut self) {
        let frames = self
            .capture
            .take()
            .and_then(CaptureSession::stop_and_recycle);
        self.capture = CaptureSession::spawn_with_frames(
            self.width,
            self.height,
            self.fps,
            &self.current_camera_path,
            self.capture_signals(),
            Arc::clone(&self.context.metrics),
            frames,
        )
        .ok();
        if let Ok(mut metrics) = self.context.metrics.lock() {
            metrics.clear(&[Stage::Capture]);
        }
        self.last_capture_frame = Instant::now();
    }
}

impl Drop for CameraSource {
    /// Suelta los controles (restaura la webcam), detiene la captura y espera
    /// a la inferencia.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.exposure = None;
        self.auto_exposure = None;
        self.brightness = None;
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
        self.inference_tx = None;
        if let Some(inference) = self.inference_thread.take() {
            let _ = inference.join();
        }
    }
}

fn update_recovery_message(
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    error: &str,
) {
    let status = engine.lock().ok().map(|mut engine| {
        engine.camera_connected = false;
        engine.fps = 0;
        engine.message = format!("Esperando reconexión de la webcam: {error}");
        crate::diagnostics::record_error(&engine.message);
        engine.clone()
    });
    emit_engine_status(app, status);
}

fn publish_auto_exposure_message(
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    detail: &str,
) {
    let status = engine.lock().ok().map(|mut engine| {
        engine.message = format!("Exposición automática: {detail}");
        crate::diagnostics::record_error(&engine.message);
        engine.clone()
    });
    emit_engine_status(app, status);
}

fn publish_brightness_message(
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    detail: &str,
) {
    let status = engine.lock().ok().map(|mut engine| {
        engine.message = format!("Brillo de la webcam: {detail}");
        crate::diagnostics::record_error(&engine.message);
        engine.clone()
    });
    emit_engine_status(app, status);
}

fn publish_exposure_message(
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    detail: &str,
) {
    let status = engine.lock().ok().map(|mut engine| {
        engine.message = format!("Priorizar fluidez: {detail}");
        crate::diagnostics::record_error(&engine.message);
        engine.clone()
    });
    emit_engine_status(app, status);
}
