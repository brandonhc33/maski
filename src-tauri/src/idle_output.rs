//! Cámara virtual en reposo. Con el motor detenido, Maski mantiene abierta
//! «Maski Virtual Camera» y publica la vista de espera del último perfil: con
//! `exclusive_caps=1` el nodo sólo se anuncia como cámara mientras alguien
//! escribe en él, así que las llamadas y los navegadores la ven desde que se
//! abre Maski. Al Iniciar, el servicio recibe el mismo descriptor; al Detener,
//! o si el inicio falla, vuelve aquí. Sólo «Salir» la cierra.
//!
//! Todas las transiciones ocurren bajo `AppState::engine_operation`.
use crate::{
    capture::REST_INTERVAL,
    output::{OutputFormat, VirtualCameraOutput},
    pipeline::{BackgroundSource, NativeEffectSettings, OutputCompositor},
    state::AppState,
    types::{EngineState, EngineStatus},
};
use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

/// Formato del reposo sin perfiles guardados.
const DEFAULT_FORMAT: OutputFormat = OutputFormat {
    width: 1280,
    height: 720,
    fps: 30,
};

/// Qué hace Iniciar con la salida en reposo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handoff {
    /// El mismo formato: el servicio la recibe abierta.
    Reuse,
    /// Otro formato y nadie la lee: se cierra y el servicio la abre con el suyo.
    Reopen,
    /// Otro formato con una llamada leyendo: cambiarlo la cortaría.
    Reject,
}

fn handoff(current: OutputFormat, wanted: OutputFormat, reading: bool) -> Handoff {
    if current == wanted {
        Handoff::Reuse
    } else if reading {
        Handoff::Reject
    } else {
        Handoff::Reopen
    }
}

fn busy_format_error(current: OutputFormat, wanted: OutputFormat) -> String {
    format!(
        "Una llamada está usando la cámara virtual a {current}. Ciérrala o usa un perfil con \
         ese formato: iniciar a {wanted} la cortaría."
    )
}

/// Mensaje del motor detenido con la cámara virtual en reposo.
pub(crate) fn idle_message(consumer_connected: bool) -> String {
    if consumer_connected {
        "Motor detenido · una llamada ve la imagen de espera".into()
    } else {
        "Motor detenido · la cámara virtual muestra la imagen de espera".into()
    }
}

/// El hilo `maski-reposo` y su detección de consumidores.
pub(crate) struct IdleOutput {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<Option<VirtualCameraOutput>>>,
    path: String,
    format: OutputFormat,
    producer: (u32, Option<i32>),
}

impl IdleOutput {
    fn start(
        output: VirtualCameraOutput,
        settings: Arc<RwLock<NativeEffectSettings>>,
        engine: Arc<Mutex<EngineStatus>>,
        app: Option<AppHandle>,
    ) -> Result<Self, String> {
        let (path, format, producer) = (
            output.path().to_string(),
            output.format(),
            output.producer(),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("maski-reposo".into())
            .spawn(move || publish(output, &settings, &engine, app.as_ref(), &thread_stop))
            .map_err(|error| format!("No se pudo iniciar la cámara virtual en reposo: {error}"))?;
        Ok(Self {
            stop,
            join: Some(join),
            path,
            format,
            producer,
        })
    }

    /// Terminó por un error de escritura: la salida ya no sirve.
    fn finished(&self) -> bool {
        self.join.as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn has_readers(&self) -> bool {
        maski_linux::video_device_has_readers(&self.path, &[self.producer]).unwrap_or(true)
    }

    /// Detiene el hilo y devuelve la salida abierta, o `None` si dejó de
    /// funcionar.
    fn stop(mut self) -> Option<VirtualCameraOutput> {
        self.stop.store(true, Ordering::Release);
        self.join.take().and_then(|join| join.join().ok().flatten())
    }
}

impl Drop for IdleOutput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Lo que se ve en reposo; mientras no cambie, el frame convertido se repite.
#[derive(Clone)]
struct StandbyView {
    background: BackgroundSource,
    mirror_background: bool,
    mirror_composition: bool,
}

impl StandbyView {
    fn of(settings: &NativeEffectSettings) -> Self {
        Self {
            background: settings.standby_background.clone(),
            mirror_background: settings.mirror_standby_background,
            mirror_composition: settings.mirror_composition,
        }
    }
}

impl PartialEq for StandbyView {
    fn eq(&self, other: &Self) -> bool {
        // Una imagen es la misma si es el mismo `Arc` de la caché; un video,
        // si son las mismas variantes y la misma resolución elegida.
        let same_background = match (&self.background, &other.background) {
            (BackgroundSource::Color(a), BackgroundSource::Color(b)) => a == b,
            (BackgroundSource::Image(a), BackgroundSource::Image(b)) => Arc::ptr_eq(a, b),
            (BackgroundSource::Video(a), BackgroundSource::Video(b)) => a == b,
            (BackgroundSource::Transparent, BackgroundSource::Transparent)
            | (BackgroundSource::Blur, BackgroundSource::Blur) => true,
            _ => false,
        };
        same_background
            && self.mirror_background == other.mirror_background
            && self.mirror_composition == other.mirror_composition
    }
}

/// Sin nadie mirando, lo que se conserva abierto el decodificador del video.
const VIDEO_RELEASE_DELAY: Duration = Duration::from_secs(10);

/// La vista de espera del reposo. Sólo se recompone, y se vuelve a
/// convertir, si cambia lo que se ve, si hay un frame nuevo del video con
/// alguien mirando o mientras el fondo aún no está listo; si no, basta
/// reescribir el último frame convertido.
struct StandbyFrames {
    height: u32,
    compositor: OutputCompositor,
    blank: Vec<u8>,
    frame: Vec<u8>,
    /// Lo que muestra el último frame y cuántos del video se habían publicado.
    converted: Option<(StandbyView, Option<u64>)>,
    last_watched: Option<Instant>,
}

impl StandbyFrames {
    fn new(width: u32, height: u32) -> Self {
        let size = width as usize * height as usize * 4;
        Self {
            height,
            compositor: OutputCompositor::in_standby(width, height),
            blank: vec![0; size],
            frame: vec![0; size],
            converted: None,
            last_watched: None,
        }
    }

    /// El frame que hay que convertir, o `None` si el último convertido sigue
    /// valiendo. Como en Pausa, un video de espera sólo avanza si alguien
    /// mira (`watched`); si no, al rato se cierra su decodificador y queda la
    /// última imagen.
    fn next(
        &mut self,
        settings: &NativeEffectSettings,
        watched: bool,
        now: Instant,
    ) -> Option<&[u8]> {
        self.compositor.set_video_active(watched);
        let last_watched = self.last_watched.get_or_insert(now);
        if watched {
            *last_watched = now;
        }
        let unwatched = now.saturating_duration_since(*last_watched);
        let view = StandbyView::of(settings);
        let playing = watched && matches!(view.background, BackgroundSource::Video(_));
        let video_frames = self.compositor.standby_video_frames();
        if let Some((converted, converted_frames)) = &self.converted
            && *converted == view
            && (!playing || (video_frames.is_some() && video_frames == *converted_frames))
        {
            if unwatched >= VIDEO_RELEASE_DELAY {
                self.compositor.release_standby_video();
            }
            return None;
        }
        let settled = self.compositor.compose_standby_into(
            &self.blank,
            &without_oversized_video(settings, self.height),
            now,
            &mut self.frame,
        );
        self.converted = settled.then_some((view, video_frames));
        Some(&self.frame)
    }
}

/// Con la cámara apagada el video de espera usa la menor de sus resoluciones
/// que cubre la salida, aunque el perfil prefiera otra mayor: se iba a reducir
/// igualmente, y decodificarla cuesta más del doble.
fn without_oversized_video(settings: &NativeEffectSettings, height: u32) -> NativeEffectSettings {
    let mut settings = settings.clone();
    if let BackgroundSource::Video(video) = &mut settings.standby_background
        && video
            .preferred_height
            .is_some_and(|preferred| preferred > height)
    {
        Arc::make_mut(video).preferred_height = None;
    }
    settings
}

/// Publica la vista de espera a los FPS de la salida hasta que se pide parar.
/// Devuelve la salida para el servicio, o `None` si dejó de poder escribir.
fn publish(
    mut output: VirtualCameraOutput,
    settings: &RwLock<NativeEffectSettings>,
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    stop: &AtomicBool,
) -> Option<VirtualCameraOutput> {
    let OutputFormat { width, height, fps } = output.format();
    let watched = Arc::new(AtomicBool::new(false));
    let consumers_stop = Arc::new(AtomicBool::new(false));
    // Como en marcha: el estado del motor y la bandeja dicen si una llamada
    // está viendo la imagen de espera.
    let consumers = crate::service::spawn_consumer_detection(
        Arc::clone(engine),
        app.cloned(),
        output.path().to_string(),
        Arc::clone(&watched),
        Arc::clone(&consumers_stop),
        output.producer(),
    );
    let mut frames = StandbyFrames::new(width, height);
    let interval = Duration::from_secs_f64(1.0 / fps.max(1) as f64);
    let mut deadline = Instant::now();
    let mut failure = None;
    while !stop.load(Ordering::Acquire) {
        let current = settings
            .read()
            .map(|value| value.clone())
            .unwrap_or_default();
        let converted = match frames.next(&current, watched.load(Ordering::Acquire), Instant::now())
        {
            Some(frame) => output.convert(frame),
            None => Ok(()),
        };
        if let Err(error) = converted.and_then(|()| output.write()) {
            failure = Some(error);
            break;
        }
        // Sin ráfagas para recuperar frames perdidos: la cadencia sigue.
        // Sin nadie mirando basta con mantener viva la salida.
        let resting = !watched.load(Ordering::Acquire);
        let pause = if resting { REST_INTERVAL } else { interval };
        deadline = (deadline + pause).max(Instant::now());
        while !stop.load(Ordering::Acquire) {
            if resting && watched.load(Ordering::Acquire) {
                deadline = Instant::now();
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let step = Duration::from_millis(if resting { 25 } else { 10 });
            thread::sleep(remaining.min(step));
        }
    }
    // Ignora el número de descriptor de la salida: se une antes de soltarla.
    consumers_stop.store(true, Ordering::Release);
    let _ = consumers.join();
    match failure {
        None => Some(output),
        Some(error) => {
            crate::diagnostics::record_error(&format!("Cámara virtual en reposo: {error}"));
            mark_closed(engine, app);
            None
        }
    }
}

/// Tras un error de escritura en reposo.
fn mark_closed(engine: &Mutex<EngineStatus>, app: Option<&AppHandle>) {
    let status = engine.lock().ok().map(|mut engine| {
        engine.idle_output = false;
        engine.consumer_connected = false;
        engine.consumer_app = None;
        if engine.state == EngineState::Idle {
            engine.message = "Motor detenido".into();
        }
        engine.clone()
    });
    if let (Some(app), Some(status)) = (app, status) {
        publish_status(app, &status);
    }
}

fn publish_status(app: &AppHandle, status: &EngineStatus) {
    crate::tray::sync_tray(app, &app.state::<AppState>(), status);
    let _ = app.emit("engine-status-changed", status);
}

/// Deja la cámara virtual en reposo si el motor está detenido: con la salida
/// que devolvió el servicio, que conserva su formato, o abriéndola con el del
/// último perfil. Devuelve si quedó en reposo. No publica el estado: lo hace
/// quien la llama.
pub(crate) fn resume(
    app: &AppHandle,
    state: &AppState,
    output: Option<VirtualCameraOutput>,
) -> bool {
    let Ok(mut idle) = state.idle_output.lock() else {
        return false;
    };
    if idle.as_ref().is_some_and(|current| !current.finished()) {
        return true;
    }
    // Un reposo que falló se suelta; su salida ya no sirve.
    drop(idle.take());
    if state
        .service
        .lock()
        .map_or(true, |service| service.is_some())
    {
        return false;
    }
    let output = match output {
        Some(output) => output,
        None => match open(app) {
            Some(output) => output,
            None => return false,
        },
    };
    let path = output.path().to_string();
    match IdleOutput::start(
        output,
        Arc::clone(&state.settings),
        Arc::clone(&state.engine),
        Some(app.clone()),
    ) {
        Ok(started) => *idle = Some(started),
        Err(error) => {
            crate::diagnostics::record_error(&error);
            return false;
        }
    }
    drop(idle);
    if let Ok(mut engine) = state.engine.lock() {
        engine.idle_output = true;
        engine.virtual_camera = Some(path);
    }
    true
}

/// Con el formato del último perfil. Sin «Maski Virtual Camera» o sin
/// `exclusive_caps=1` no hay reposo: con `exclusive_caps=0` los navegadores
/// no la listan igualmente, y tenerla abierta impediría recargar el módulo
/// como propone la ventana.
fn open(app: &AppHandle) -> Option<VirtualCameraOutput> {
    let path = maski_linux::maski_virtual_camera()?;
    if maski_linux::virtual_camera_exclusive_caps(&path) == Ok(false) {
        return None;
    }
    let format = crate::preferences::last_active(app)
        .map(|profile| OutputFormat {
            width: profile.width,
            height: profile.height,
            fps: profile.fps,
        })
        .unwrap_or(DEFAULT_FORMAT);
    VirtualCameraOutput::open(&path, format.width, format.height, format.fps)
        .inspect_err(|error| {
            crate::diagnostics::record_error(&format!("Cámara virtual en reposo: {error}"))
        })
        .ok()
}

/// Al abrir Maski: los ajustes del último perfil (si la ventana aún no envió
/// los suyos) y la cámara virtual en reposo.
pub(crate) fn open_at_launch(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(_operation) = state.engine_operation.lock() else {
        return;
    };
    if let Ok(profile) = crate::preferences::last_active(app)
        && state
            .options_revision
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        && let Err(error) = crate::commands::apply_profile_options(app, &state, &profile, 1)
    {
        crate::diagnostics::record_error(&error);
    }
    publish_resumed(app, &state);
}

/// Cuando la vigilancia de dispositivos avisa de cambios, por ejemplo al
/// cargar el módulo: vuelve a intentar el reposo si no lo hay.
pub(crate) fn retry(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let Ok(_operation) = state.engine_operation.lock() else {
            return;
        };
        let resting = state
            .idle_output
            .lock()
            .is_ok_and(|idle| idle.as_ref().is_some_and(|idle| !idle.finished()));
        if !resting {
            publish_resumed(&app, &state);
        }
    });
}

fn publish_resumed(app: &AppHandle, state: &AppState) {
    if !resume(app, state, None) {
        return;
    }
    let status = state.engine.lock().ok().map(|mut engine| {
        if engine.state == EngineState::Idle {
            engine.message = idle_message(engine.consumer_connected);
        }
        engine.clone()
    });
    if let Some(status) = status {
        publish_status(app, &status);
    }
}

/// Antes de cargar el modelo al Iniciar: con una llamada leyendo otro
/// formato no se inicia.
pub(crate) fn check_start(state: &AppState, wanted: OutputFormat) -> Result<(), String> {
    let idle = state
        .idle_output
        .lock()
        .map_err(|_| "No se pudo acceder a la cámara virtual en reposo")?;
    match idle.as_ref() {
        Some(idle)
            if !idle.finished()
                && handoff(idle.format, wanted, idle.has_readers()) == Handoff::Reject =>
        {
            Err(busy_format_error(idle.format, wanted))
        }
        _ => Ok(()),
    }
}

/// Justo antes de arrancar el servicio: la salida en reposo, si sirve para
/// `path` y `wanted`. Con otro formato y nadie leyendo se cierra (el servicio
/// la abre con el suyo); con una llamada leyendo vuelve al reposo y el
/// inicio se rechaza.
pub(crate) fn claim(
    app: &AppHandle,
    state: &AppState,
    path: &str,
    wanted: OutputFormat,
) -> Result<Option<VirtualCameraOutput>, String> {
    let idle = state
        .idle_output
        .lock()
        .map_err(|_| "No se pudo acceder a la cámara virtual en reposo")?
        .take();
    if let Ok(mut engine) = state.engine.lock() {
        engine.idle_output = false;
    }
    let Some(output) = idle.and_then(IdleOutput::stop) else {
        return Ok(None);
    };
    if output.path() != path {
        return Ok(None);
    }
    match handoff(output.format(), wanted, output.has_readers()) {
        Handoff::Reuse => Ok(Some(output)),
        Handoff::Reopen => Ok(None),
        Handoff::Reject => {
            let current = output.format();
            resume(app, state, Some(output));
            Err(busy_format_error(current, wanted))
        }
    }
}

/// Al salir: la cámara virtual deja de anunciarse.
pub(crate) fn close(state: &AppState) {
    let idle = state
        .idle_output
        .lock()
        .ok()
        .and_then(|mut idle| idle.take());
    drop(idle.and_then(IdleOutput::stop));
    if let Ok(mut engine) = state.engine.lock() {
        engine.idle_output = false;
        engine.consumer_connected = false;
        engine.consumer_app = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    const HD: OutputFormat = OutputFormat {
        width: 1280,
        height: 720,
        fps: 30,
    };

    #[test]
    fn starting_reuses_reopens_or_rejects_the_idle_output() {
        let vga = OutputFormat {
            width: 640,
            height: 480,
            fps: 30,
        };
        let slower = OutputFormat { fps: 15, ..HD };
        assert_eq!(handoff(HD, HD, false), Handoff::Reuse);
        // Con una llamada leyendo, el mismo formato sigue sin cortarla.
        assert_eq!(handoff(HD, HD, true), Handoff::Reuse);
        assert_eq!(handoff(HD, vga, false), Handoff::Reopen);
        assert_eq!(handoff(HD, slower, false), Handoff::Reopen);
        assert_eq!(handoff(HD, vga, true), Handoff::Reject);
        assert_eq!(handoff(HD, slower, true), Handoff::Reject);
        assert_eq!(
            busy_format_error(HD, vga),
            "Una llamada está usando la cámara virtual a 1280×720 a 30 FPS. Ciérrala o usa un \
             perfil con ese formato: iniciar a 640×480 a 30 FPS la cortaría."
        );
    }

    fn pixel(frame: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let index = (y * width + x) * 4;
        frame[index..index + 4].try_into().unwrap()
    }

    #[test]
    fn idle_shows_the_standby_background_with_its_mirrors() {
        let (width, height) = (8, 4);
        let now = Instant::now();
        // Sin fondo de espera: el oscuro de siempre, sin fundido desde otro color.
        let mut frames = StandbyFrames::new(width, height);
        let settings = NativeEffectSettings::default();
        let frame = frames.next(&settings, false, now).unwrap().to_vec();
        assert!(
            frame
                .chunks_exact(4)
                .all(|pixel| pixel == [23, 25, 35, 255])
        );

        // Una imagen mitad roja (izquierda) y mitad azul, con el fondo
        // habitual distinto, que no debe verse.
        let image = Arc::new(RgbaImage::from_fn(width, height, |x, _| {
            if x < width / 2 {
                image::Rgba([220, 30, 30, 255])
            } else {
                image::Rgba([30, 30, 220, 255])
            }
        }));
        let mut settings = NativeEffectSettings {
            background: BackgroundSource::Color([0, 255, 0]),
            standby_background: BackgroundSource::Image(Arc::clone(&image)),
            ..NativeEffectSettings::default()
        };
        let mut frames = StandbyFrames::new(width, height);
        let left_and_right = |frame: &[u8]| {
            (
                pixel(frame, width as usize, 0, 1),
                pixel(frame, width as usize, width as usize - 1, 1),
            )
        };
        let frame = frames.next(&settings, false, now).unwrap();
        assert_eq!(
            left_and_right(frame),
            ([220, 30, 30, 255], [30, 30, 220, 255])
        );
        settings.mirror_standby_background = true;
        let frame = frames.next(&settings, false, now).unwrap();
        assert_eq!(
            left_and_right(frame),
            ([30, 30, 220, 255], [220, 30, 30, 255])
        );
        // El espejo de composición invierte también la espera: los dos se anulan.
        settings.mirror_composition = true;
        let frame = frames.next(&settings, false, now).unwrap();
        assert_eq!(
            left_and_right(frame),
            ([220, 30, 30, 255], [30, 30, 220, 255])
        );
    }

    /// «Maski Virtual Camera» sin productor: estas pruebas la ocupan.
    fn free_virtual_camera() -> String {
        let path = std::env::var("MASKI_VIRTUAL_CAMERA")
            .ok()
            .or_else(maski_linux::maski_virtual_camera)
            .expect("no hay «Maski Virtual Camera»");
        assert!(
            !maski_linux::is_capture_device(&path),
            "{path} ya se anuncia como cámara: otro programa publica en ella"
        );
        path
    }

    /// Espera hasta 3 s a que se cumpla la condición.
    fn eventually(condition: impl Fn() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) {
            if condition() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        condition()
    }

    #[test]
    #[ignore = "requiere v4l2loopback con exclusive_caps=1, PipeWire y FFmpeg; ocupa la cámara virtual"]
    fn keeps_the_virtual_camera_announced_from_idle_to_running_and_back() {
        use crate::{
            service::{self, OutputConfig, ServiceConfig, SourceConfig, tests::Reader},
            veadotube_source::VeadotubeConfig,
        };
        let path = free_virtual_camera();
        let red = [200, 40, 40];
        let settings = Arc::new(RwLock::new(NativeEffectSettings {
            standby_background: BackgroundSource::Color(red),
            ..NativeEffectSettings::default()
        }));
        let engine = Arc::new(Mutex::new(EngineStatus {
            idle_output: true,
            ..EngineStatus::default()
        }));
        let receives_standby = |label: &str| {
            let frame =
                std::env::temp_dir().join(format!("maski-reposo-{}.png", std::process::id()));
            crate::service::tests::dump_virtual_camera(&path, frame.as_os_str());
            let image = image::open(&frame).unwrap().to_rgb8();
            let _ = std::fs::remove_file(&frame);
            let pixel = image.get_pixel(20, 20).0;
            assert!(
                pixel
                    .iter()
                    .zip(red)
                    .all(|(got, want)| got.abs_diff(want) <= 12),
                "{label}: el lector recibió {pixel:?} y no la imagen de espera"
            );
        };

        let output = VirtualCameraOutput::open(&path, 640, 360, 30).unwrap();
        let descriptor = output.descriptor();
        let idle =
            IdleOutput::start(output, Arc::clone(&settings), Arc::clone(&engine), None).unwrap();
        assert!(
            eventually(|| maski_linux::is_capture_device(&path)),
            "en reposo no se anuncia como cámara"
        );
        receives_standby("en reposo");
        // La detección de consumidores sigue en reposo.
        let reader = Reader::start(&path, None);
        assert!(eventually(|| engine.lock().unwrap().consumer_connected));
        assert_eq!(engine.lock().unwrap().message, idle_message(true));
        reader.finish();
        assert!(eventually(|| !engine.lock().unwrap().consumer_connected));
        assert_eq!(engine.lock().unwrap().message, idle_message(false));

        // Mientras se inicia y se detiene no deja de anunciarse ni un momento.
        let sampling = Arc::new(AtomicBool::new(true));
        let sampler = {
            let (path, sampling) = (path.clone(), Arc::clone(&sampling));
            thread::spawn(move || {
                let (mut samples, mut gaps) = (0, 0);
                while sampling.load(Ordering::Acquire) {
                    samples += 1;
                    gaps += usize::from(!maski_linux::is_capture_device(&path));
                    thread::sleep(Duration::from_millis(5));
                }
                (samples, gaps)
            })
        };
        let output = idle.stop().expect("el reposo devuelve la salida");
        assert_eq!(output.descriptor(), descriptor);
        let instances =
            std::env::temp_dir().join(format!("maski-reposo-sin-veadotube-{}", std::process::id()));
        std::fs::create_dir_all(&instances).unwrap();
        let handle = service::start(ServiceConfig {
            output: OutputConfig {
                device: Some(output),
                virtual_camera_path: path.clone(),
                width: 640,
                height: 360,
                fps: 30,
                settings: Arc::clone(&settings),
                engine: Arc::clone(&engine),
                preview: Arc::new(crate::preview::Preview::new(false)),
                standby: Arc::new(AtomicBool::new(false)),
                app: None,
            },
            // Sin veadotube abierto publica el fondo de espera: ni webcam ni modelo.
            source: SourceConfig::Veadotube(VeadotubeConfig {
                node_prefix: "maski-prueba-sin-emisor".into(),
                instances_directory: Some(instances.clone()),
            }),
        })
        .unwrap();
        thread::sleep(Duration::from_secs(1));
        assert_eq!(
            std::fs::read_link(format!("/proc/self/fd/{descriptor}")).unwrap(),
            std::path::Path::new(&path),
            "el servicio no usa el descriptor del reposo"
        );
        receives_standby("en marcha");
        let output = handle.stop().expect("el servicio devuelve la salida");
        assert_eq!(output.descriptor(), descriptor);
        let idle = IdleOutput::start(output, settings, engine, None).unwrap();
        thread::sleep(Duration::from_millis(300));
        sampling.store(false, Ordering::Release);
        let (samples, gaps) = sampler.join().unwrap();
        eprintln!("reposo → en marcha → reposo: {samples} muestras, {gaps} sin anunciarse");
        assert_eq!(
            gaps, 0,
            "dejó de anunciarse en {gaps} de {samples} muestras"
        );
        receives_standby("de vuelta en reposo");
        let _ = std::fs::remove_dir_all(instances);

        // Sólo al cerrarla deja de anunciarse.
        drop(idle.stop());
        assert!(
            eventually(|| !maski_linux::is_capture_device(&path)),
            "sigue anunciándose tras cerrarla"
        );
    }

    #[test]
    #[ignore = "requiere v4l2loopback y FFmpeg; ocupa la cámara virtual 2 × MASKI_IDLE_SECONDS"]
    fn measures_the_idle_output_cpu() {
        use crate::service::tests::{Reader, thread_ticks};
        let seconds: u64 = std::env::var("MASKI_IDLE_SECONDS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(20);
        let path = free_virtual_camera();
        // Como tus perfiles: 1280×720 a 30 FPS con una imagen de espera mayor.
        let image = Arc::new(RgbaImage::from_fn(1920, 1080, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        }));
        let settings = Arc::new(RwLock::new(NativeEffectSettings {
            standby_background: BackgroundSource::Image(image),
            ..NativeEffectSettings::default()
        }));
        let engine = Arc::new(Mutex::new(EngineStatus::default()));
        let output = VirtualCameraOutput::open(&path, 1280, 720, 30).unwrap();
        let idle = IdleOutput::start(output, settings, Arc::clone(&engine), None).unwrap();
        thread::sleep(Duration::from_secs(1));
        let clock_ticks = std::process::Command::new("getconf")
            .arg("CLK_TCK")
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok()?.trim().parse().ok())
            .unwrap_or(100.0_f64);
        let measure = |label: &str| {
            let (started, before) = (Instant::now(), thread_ticks());
            thread::sleep(Duration::from_secs(seconds));
            let (window, after) = (started.elapsed().as_secs_f64(), thread_ticks());
            let cpu = |name: &str| {
                100.0
                    * after
                        .get(name)
                        .unwrap_or(&0)
                        .saturating_sub(*before.get(name).unwrap_or(&0))
                        as f64
                    / clock_ticks
                    / window
            };
            eprintln!(
                "reposo {label}, {seconds} s: maski-reposo {:.1} % · maski-consumer {:.1} %",
                cpu("maski-reposo"),
                cpu("maski-consumer")
            );
        };
        measure("sin consumidor");
        let reader = Reader::start(&path, None);
        assert!(eventually(|| engine.lock().unwrap().consumer_connected));
        measure("con consumidor");
        let (stream, frames, fps) = reader.finish();
        eprintln!("lector: {stream} · {frames} frames · {fps:.1} FPS");
        drop(idle.stop());
        assert!(fps >= 27.0, "el lector recibió {fps:.1} FPS");
    }

    #[test]
    fn an_unchanged_idle_view_is_converted_once() {
        let now = Instant::now();
        let image = Arc::new(RgbaImage::from_pixel(4, 2, image::Rgba([90, 60, 30, 255])));
        let mut settings = NativeEffectSettings {
            standby_background: BackgroundSource::Image(Arc::clone(&image)),
            ..NativeEffectSettings::default()
        };
        let mut frames = StandbyFrames::new(4, 2);
        assert!(frames.next(&settings, false, now).is_some());
        // Ni el tiempo, ni un consumidor, ni otros ajustes cambian la imagen.
        assert!(
            frames
                .next(&settings, true, now + Duration::from_secs(1))
                .is_none()
        );
        settings.brightness = 140;
        settings.background = BackgroundSource::Blur;
        settings.mirror_camera = true;
        assert!(frames.next(&settings, false, now).is_none());
        // La misma imagen en otro `Arc` (otra carga) se vuelve a convertir una vez.
        settings.standby_background = BackgroundSource::Image(Arc::new((*image).clone()));
        assert!(frames.next(&settings, false, now).is_some());
        assert!(frames.next(&settings, false, now).is_none());
        settings.standby_background = BackgroundSource::Color([10, 20, 30]);
        let frame = frames.next(&settings, false, now).unwrap();
        assert_eq!(pixel(frame, 4, 3, 1), [10, 20, 30, 255]);
        assert!(frames.next(&settings, false, now).is_none());
        settings.mirror_composition = true;
        assert!(frames.next(&settings, false, now).is_some());
    }

    #[test]
    fn an_idle_video_advances_only_while_watched_and_then_closes_its_decoder() {
        use crate::background_video::{VideoSource, VideoVariant, tests as videos};
        if !videos::ffmpeg_available() {
            return;
        }
        let directory =
            std::env::temp_dir().join(format!("maski-reposo-video-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("720.mp4");
        // Medio segundo rojo y medio azul, en bucle. La variante mayor no
        // existe: si se eligiera, no habría imagen.
        videos::write_test_video(&path, 32, 16, 30, 30);
        let settings = NativeEffectSettings {
            standby_background: BackgroundSource::Video(Arc::new(VideoSource {
                variants: vec![
                    VideoVariant { height: 16, path },
                    VideoVariant {
                        height: 1080,
                        path: directory.join("1080.mp4"),
                    },
                ],
                fps: 30.0,
                preferred_height: Some(u32::MAX),
            })),
            ..NativeEffectSettings::default()
        };
        let red = |frame: &[u8]| frame[0] > 200 && frame[2] < 60;
        let blue = |frame: &[u8]| frame[2] > 200 && frame[0] < 60;
        let mut frames = StandbyFrames::new(32, 16);
        let wait_for =
            |frames: &mut StandbyFrames, watched, now, wanted: &dyn Fn(&[u8]) -> bool| {
                let started = Instant::now();
                while !frames.next(&settings, watched, now).is_some_and(wanted) {
                    assert!(started.elapsed() < Duration::from_secs(10));
                    thread::sleep(Duration::from_millis(5));
                }
            };
        let now = Instant::now();
        wait_for(&mut frames, false, now, &red);
        // Sin nadie mirando no avanza.
        thread::sleep(Duration::from_millis(200));
        assert!(frames.next(&settings, false, now).is_none());

        // Mirando avanza, pero cada frame del video se convierte una vez.
        wait_for(&mut frames, true, now, &blue);
        let (started, mut converted) = (Instant::now(), 0);
        while started.elapsed() < Duration::from_millis(500) {
            converted += u32::from(frames.next(&settings, true, now).is_some());
            thread::sleep(Duration::from_millis(1));
        }
        assert!((5..=20).contains(&converted), "{converted}");

        // Al rato sin nadie se cierra FFmpeg y queda la última imagen.
        while frames.next(&settings, false, now).is_some() {}
        assert!(frames.compositor.standby_video_frames().is_some());
        let later = now + VIDEO_RELEASE_DELAY;
        assert!(frames.next(&settings, false, later).is_none());
        assert!(frames.compositor.standby_video_frames().is_none());
        assert!(frames.next(&settings, false, later).is_none());
        let last = frames.frame.clone();
        // Quien vuelva a mirar ve esa imagen hasta que el video arranca.
        assert_eq!(frames.next(&settings, true, later).unwrap(), last);
        wait_for(&mut frames, true, later, &blue);
        wait_for(&mut frames, true, later, &red);
        drop(frames);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
