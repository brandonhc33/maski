//! Captura de la webcam. La ruta normal lee V4L2 por mmap y decodifica MJPG o
//! YUYV en Rust; FFmpeg queda como respaldo para formatos que no soportamos.

use crate::{
    frame_pool::FramePool,
    pipeline::{SharedStageMetrics, Stage, record_stage},
};
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use std::{
    io::{self, Read},
    process::{Child, Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use v4l::{
    Device, FourCC,
    buffer::{Flags, Type},
    control::{Control, Value},
    io::{mmap::Stream as MmapStream, traits::CaptureStream},
    video::{Capture, capture::Parameters},
};
use yuvutils_rs::{YuvPackedImage, YuvRange, YuvStandardMatrix, yuyv422_to_rgba};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const V4L_BUFFERS: u32 = 4;
// Dos en captura, uno en composición y dos en inferencia (cola + trabajo),
// más el slot que se está decodificando. No se bloquea esperando lectores.
const CAPTURE_FRAME_SLOTS: usize = 6;
// Corto para que detener la sesión no espere a la cámara. v4l no permite
// reintentar `next()` tras un timeout, así que el stream se recrea.
const V4L_POLL_TIMEOUT: Duration = Duration::from_millis(500);
// Tiempo máximo para que la captura directa entregue su primer frame válido
// antes de recurrir a FFmpeg.
const DIRECT_STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
// Frames consecutivos sin decodificar que delatan un formato incompatible.
const DIRECT_STARTUP_MAX_FAILURES: u32 = 5;

/// Ubica de nuevo la webcam tras una reconexión, aunque cambie `/dev/videoN`.
pub(crate) struct CaptureTarget {
    original_path: String,
    identity: Option<String>,
    name: Option<String>,
}

impl CaptureTarget {
    pub(crate) fn new(path: &str) -> Self {
        let name = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| device.path == path)
            .map(|device| device.name);
        Self {
            original_path: path.to_string(),
            identity: maski_linux::video_device_identity(path),
            name,
        }
    }

    pub(crate) fn resolve(&self) -> Option<String> {
        let physical: Vec<_> = maski_linux::list_video_devices()
            .into_iter()
            .filter(|device| !device.is_virtual)
            .collect();
        if let Some(identity) = self.identity.as_deref()
            && let Some(device) = physical.iter().find(|device| {
                maski_linux::video_device_identity(&device.path).as_deref() == Some(identity)
            })
        {
            return Some(device.path.clone());
        }
        if let Some(device) = physical.iter().find(|device| {
            device.path == self.original_path
                && self.name.as_deref().is_none_or(|name| device.name == name)
        }) {
            return Some(device.path.clone());
        }
        let mut matching_names = physical
            .iter()
            .filter(|device| self.name.as_deref().is_some_and(|name| device.name == name));
        let candidate = matching_names.next()?;
        matching_names
            .next()
            .is_none()
            .then(|| candidate.path.clone())
    }
}

const CID_EXPOSURE_AUTO: u32 = 0x009a_0901;
const CID_EXPOSURE_ABSOLUTE: u32 = 0x009a_0902;
const EXPOSURE_AUTO: i64 = 0;
const EXPOSURE_MANUAL: i64 = 1;
const EXPOSURE_APERTURE_PRIORITY: i64 = 3;
// `exposure_time_absolute` se expresa en unidades de 100 µs.
const EXPOSURE_UNITS_PER_SECOND: i64 = 10_000;
// Cada ajuste espera este tiempo y estas muestras antes de evaluar la cadencia.
const EXPOSURE_SETTLE_TIME: Duration = Duration::from_secs(1);
const EXPOSURE_MIN_SAMPLES: usize = 10;
// Tolerancia sobre la duración de un frame antes de acortar la exposición.
const EXPOSURE_CADENCE_TOLERANCE: f64 = 1.25;
const EXPOSURE_MAX_REDUCTIONS: u32 = 3;

#[derive(Debug, PartialEq, Eq)]
enum ExposureDecision {
    Settled,
    /// Bajar al peldaño indicado de la escala de exposición.
    Reduce(u32),
    GiveUp,
}

/// Valor de exposición en el peldaño `step` de la escala `máximo / 2^step`.
/// Algunas cámaras sólo respetan esos valores exactos: la LifeCam HD-3000
/// acepta 156 o 78 y entrega 30 FPS, pero con 150 o 160 cae a 7,5 FPS. En
/// cámaras con exposición continua la escala sigue siendo válida.
fn exposure_at(maximum: i64, step: u32) -> i64 {
    maximum.checked_shr(step).unwrap_or(0)
}

/// Primer peldaño cuya exposición ocupa como mucho el 90 % de un frame.
fn initial_exposure_step(maximum: i64, minimum: i64, fps: i64) -> u32 {
    let limit = (EXPOSURE_UNITS_PER_SECOND * 9 / 10 / fps.max(1)).max(minimum);
    (0..63)
        .find(|step| exposure_at(maximum, *step) <= limit)
        .unwrap_or(0)
}

/// Decide el siguiente paso a partir de la cadencia medida: la cuenta teórica
/// no basta para saber si la cámara mantiene los FPS.
fn exposure_decision(
    maximum: i64,
    minimum: i64,
    step: u32,
    reductions: u32,
    cadence_ms: f64,
    frame_ms: f64,
) -> ExposureDecision {
    if cadence_ms <= frame_ms * EXPOSURE_CADENCE_TOLERANCE {
        return ExposureDecision::Settled;
    }
    let next = step + 1;
    if reductions >= EXPOSURE_MAX_REDUCTIONS || exposure_at(maximum, next) < minimum {
        return ExposureDecision::GiveUp;
    }
    ExposureDecision::Reduce(next)
}

pub(crate) enum ExposureUpdate {
    /// La exposición cambió: la ventana de captura debe empezar de nuevo.
    Adjusted,
    Unchanged,
    /// La cámara no alcanza los FPS; se restauró su exposición original.
    Failed(String),
}

/// Fija una exposición manual que quepa en un frame para que la cámara no baje
/// los FPS con poca luz. Restaura la configuración original al soltarse.
pub(crate) struct FrameRateExposure {
    device: Device,
    original_mode: i64,
    original_time: Option<i64>,
    minimum: i64,
    maximum: i64,
    step: u32,
    frame_ms: f64,
    reductions: u32,
    changed_at: Instant,
    settled: bool,
}

impl FrameRateExposure {
    pub(crate) fn apply(camera_path: &str, fps: u32) -> Result<Self, String> {
        let unsupported =
            |error: io::Error| format!("la cámara no permite fijar la exposición ({error})");
        let device = Device::with_path(camera_path).map_err(unsupported)?;
        let original_mode = integer_control(&device, CID_EXPOSURE_AUTO).map_err(unsupported)?;
        let original_time = integer_control(&device, CID_EXPOSURE_ABSOLUTE).ok();
        let range = device
            .query_controls()
            .map_err(unsupported)?
            .into_iter()
            .find(|control| control.id == CID_EXPOSURE_ABSOLUTE)
            .map(|control| (control.minimum.max(1), control.maximum))
            .ok_or("la cámara no expone el tiempo de exposición")?;
        let fps = fps.max(1) as i64;
        let step = initial_exposure_step(range.1, range.0, fps);
        // Primero el modo manual: en modo automático el tiempo está inactivo y
        // el driver rechaza escribirlo.
        set_integer_control(&device, CID_EXPOSURE_AUTO, EXPOSURE_MANUAL).map_err(unsupported)?;
        let mut exposure = Self {
            device,
            original_mode,
            original_time,
            minimum: range.0,
            maximum: range.1,
            step,
            frame_ms: 1_000.0 / fps as f64,
            reductions: 0,
            changed_at: Instant::now(),
            settled: false,
        };
        if let Err(error) = exposure.set_step(step) {
            exposure.restore();
            return Err(unsupported(error));
        }
        Ok(exposure)
    }

    /// Evalúa la cadencia de captura (p50 en ms) medida desde el último ajuste.
    pub(crate) fn observe(&mut self, cadence_ms: Option<f64>, samples: usize) -> ExposureUpdate {
        if self.settled
            || self.changed_at.elapsed() < EXPOSURE_SETTLE_TIME
            || samples < EXPOSURE_MIN_SAMPLES
        {
            return ExposureUpdate::Unchanged;
        }
        let Some(cadence_ms) = cadence_ms else {
            return ExposureUpdate::Unchanged;
        };
        match exposure_decision(
            self.maximum,
            self.minimum,
            self.step,
            self.reductions,
            cadence_ms,
            self.frame_ms,
        ) {
            ExposureDecision::Settled => {
                self.settled = true;
                ExposureUpdate::Unchanged
            }
            ExposureDecision::Reduce(next) => {
                self.reductions += 1;
                match self.set_step(next) {
                    Ok(()) => ExposureUpdate::Adjusted,
                    Err(error) => {
                        self.restore();
                        ExposureUpdate::Failed(format!(
                            "no se pudo ajustar la exposición ({error})"
                        ))
                    }
                }
            }
            ExposureDecision::GiveUp => {
                self.restore();
                ExposureUpdate::Failed(format!(
                    "la cámara no alcanza {:.0} FPS ni con exposición corta",
                    1_000.0 / self.frame_ms
                ))
            }
        }
    }

    fn set_step(&mut self, step: u32) -> io::Result<()> {
        let value = exposure_at(self.maximum, step).max(self.minimum);
        set_integer_control(&self.device, CID_EXPOSURE_ABSOLUTE, value)?;
        self.step = step;
        self.changed_at = Instant::now();
        Ok(())
    }

    fn restore(&mut self) {
        // Orden inverso al de `apply`: el tiempo sólo se acepta en modo manual.
        if let Some(time) = self.original_time.take() {
            let _ = set_integer_control(&self.device, CID_EXPOSURE_ABSOLUTE, time);
        }
        let _ = set_integer_control(&self.device, CID_EXPOSURE_AUTO, self.original_mode);
        self.settled = true;
    }
}

impl Drop for FrameRateExposure {
    fn drop(&mut self) {
        self.restore();
    }
}

const CID_BRIGHTNESS: u32 = 0x0098_0900;
/// Luminancia media buscada para la persona (valores BT.601 de 0 a 255).
const BRIGHTNESS_TARGET_LUMA: f64 = 118.0;
/// Error tolerado antes de corregir: evita oscilar por ruido o movimiento.
const BRIGHTNESS_DEADBAND: f64 = 12.0;

/// Valor válido más cercano: `mínimo + n · paso`, sin superar el máximo.
fn snap_to_step(value: i64, minimum: i64, maximum: i64, step: i64) -> i64 {
    let step = step.max(1);
    let top = minimum + (maximum - minimum) / step * step;
    let snapped = minimum + ((value - minimum) as f64 / step as f64).round() as i64 * step;
    snapped.clamp(minimum, top)
}

/// Brillo para un porcentaje del rango que anuncia la cámara.
fn brightness_from_percent(minimum: i64, maximum: i64, step: i64, percent: u8) -> i64 {
    let span = (maximum - minimum) as f64;
    let value = minimum + (span * percent.min(100) as f64 / 100.0).round() as i64;
    snap_to_step(value, minimum, maximum, step)
}

/// Límites del modo automático: ±25 % del rango alrededor del valor de
/// fábrica. En la LifeCam el control desplaza más que amplifica; con poca luz
/// el automático llegó a 255 y lavó la imagen, haciendo visible el ruido.
fn auto_brightness_limits(minimum: i64, maximum: i64, step: i64, default: i64) -> (i64, i64) {
    let quarter = (maximum - minimum) / 4;
    let center = default.clamp(minimum, maximum);
    (
        snap_to_step(center - quarter, minimum, maximum, step),
        snap_to_step(center + quarter, minimum, maximum, step),
    )
}

/// Siguiente brillo para acercar la luminancia medida al objetivo, o `None`
/// dentro de la zona muerta o en el límite. Cada paso corrige la mitad del
/// error expresado en el rango del control, con un máximo de un octavo del
/// rango: converge en pocos segundos sin sobrepasar el objetivo. Un valor
/// previo fuera de `limits` vuelve al límite más cercano.
fn auto_brightness(
    current: i64,
    minimum: i64,
    maximum: i64,
    step: i64,
    (lower, upper): (i64, i64),
    measured_luma: f64,
) -> Option<i64> {
    let error = BRIGHTNESS_TARGET_LUMA - measured_luma;
    if !error.is_finite() {
        return None;
    }
    if current < lower || current > upper {
        return Some(current.clamp(lower, upper));
    }
    if error.abs() <= BRIGHTNESS_DEADBAND {
        return None;
    }
    let span = (maximum - minimum) as f64;
    let change = (error / 255.0 * span * 0.5).clamp(-span / 8.0, span / 8.0);
    let mut next = snap_to_step(
        (current as f64 + change).round() as i64,
        minimum,
        maximum,
        step,
    )
    .clamp(lower, upper);
    if next == current {
        // Un cambio menor que el paso del control avanza un paso completo.
        next = snap_to_step(
            current + step.max(1) * error.signum() as i64,
            minimum,
            maximum,
            step,
        )
        .clamp(lower, upper);
    }
    (next != current).then_some(next)
}

/// Control `brightness` de la webcam, manual o ajustado a la luminancia de la
/// persona. En la LifeCam HD-3000 actúa sobre todo como desplazamiento: sube
/// también los negros. Restaura el valor original al soltarse.
pub(crate) struct CameraBrightness {
    device: Device,
    original: i64,
    current: i64,
    minimum: i64,
    maximum: i64,
    step: i64,
    auto_limits: (i64, i64),
}

impl CameraBrightness {
    pub(crate) fn open(camera_path: &str) -> Result<Self, String> {
        let unsupported =
            |error: io::Error| format!("la cámara no permite ajustar el brillo ({error})");
        let device = Device::with_path(camera_path).map_err(unsupported)?;
        let original = integer_control(&device, CID_BRIGHTNESS).map_err(unsupported)?;
        let (minimum, maximum, step, default) = device
            .query_controls()
            .map_err(unsupported)?
            .into_iter()
            .find(|control| control.id == CID_BRIGHTNESS)
            .filter(|control| control.maximum > control.minimum)
            .map(|control| {
                (
                    control.minimum,
                    control.maximum,
                    control.step.max(1) as i64,
                    control.default,
                )
            })
            .ok_or("la cámara no expone un rango de brillo")?;
        Ok(Self {
            device,
            original,
            current: original,
            minimum,
            maximum,
            step,
            // Se centra en el valor de fábrica: el actual puede ser un extremo
            // que dejó otra aplicación.
            auto_limits: auto_brightness_limits(minimum, maximum, step, default),
        })
    }

    pub(crate) fn value(&self) -> i64 {
        self.current
    }

    pub(crate) fn set_percent(&mut self, percent: u8) -> io::Result<()> {
        self.set(brightness_from_percent(
            self.minimum,
            self.maximum,
            self.step,
            percent,
        ))
    }

    /// Corrige hacia la luminancia objetivo; devuelve si cambió el control.
    pub(crate) fn observe(&mut self, measured_luma: f64) -> io::Result<bool> {
        match auto_brightness(
            self.current,
            self.minimum,
            self.maximum,
            self.step,
            self.auto_limits,
            measured_luma,
        ) {
            Some(next) => self.set(next).map(|()| true),
            None => Ok(false),
        }
    }

    fn set(&mut self, value: i64) -> io::Result<()> {
        if value != self.current {
            set_integer_control(&self.device, CID_BRIGHTNESS, value)?;
            self.current = value;
        }
        Ok(())
    }
}

impl Drop for CameraBrightness {
    fn drop(&mut self) {
        // Si la cámara se desconectó, el valor vuelve a su estado de fábrica.
        let _ = self.set(self.original);
    }
}

/// Modo automático preferido entre los que anuncia la cámara: prioridad de
/// apertura (el de la LifeCam) o automático completo. Prioridad de obturador
/// fija el tiempo de exposición y no sirve para captar más luz.
fn automatic_exposure_mode(supported: &[i64]) -> Option<i64> {
    [EXPOSURE_APERTURE_PRIORITY, EXPOSURE_AUTO]
        .into_iter()
        .find(|mode| supported.contains(mode))
}

/// Exposición elegida por la cámara cuando el perfil no prioriza la fluidez:
/// con poca luz expone más tiempo (menos ruido, mejor color) a costa de FPS.
/// Restaura el modo y el tiempo originales al soltarse.
pub(crate) struct AutomaticExposure {
    device: Device,
    original_mode: i64,
    original_time: Option<i64>,
    changed: bool,
}

impl AutomaticExposure {
    pub(crate) fn apply(camera_path: &str) -> Result<Self, String> {
        let unsupported =
            |error: io::Error| format!("la cámara no permite la exposición automática ({error})");
        let device = Device::with_path(camera_path).map_err(unsupported)?;
        let original_mode = integer_control(&device, CID_EXPOSURE_AUTO).map_err(unsupported)?;
        let original_time = integer_control(&device, CID_EXPOSURE_ABSOLUTE).ok();
        let supported: Vec<i64> = device
            .query_controls()
            .map_err(unsupported)?
            .into_iter()
            .find(|control| control.id == CID_EXPOSURE_AUTO)
            .and_then(|control| control.items)
            .map(|items| items.into_iter().map(|(index, _)| index as i64).collect())
            .unwrap_or_default();
        let mode = automatic_exposure_mode(&supported)
            .ok_or("la cámara no ofrece un modo de exposición automática")?;
        let changed = original_mode != mode;
        if changed {
            set_integer_control(&device, CID_EXPOSURE_AUTO, mode).map_err(unsupported)?;
        }
        Ok(Self {
            device,
            original_mode,
            original_time,
            changed,
        })
    }

    /// Algunas cámaras sólo adoptan el modo al iniciar el stream: si cambió,
    /// la captura debe reiniciarse.
    pub(crate) fn changed(&self) -> bool {
        self.changed
    }
}

impl Drop for AutomaticExposure {
    fn drop(&mut self) {
        if !self.changed {
            return;
        }
        // Primero el modo: el tiempo sólo se acepta en modo manual.
        let _ = set_integer_control(&self.device, CID_EXPOSURE_AUTO, self.original_mode);
        if let Some(time) = self.original_time {
            let _ = set_integer_control(&self.device, CID_EXPOSURE_ABSOLUTE, time);
        }
    }
}

fn integer_control(device: &Device, id: u32) -> io::Result<i64> {
    match device.control(id)?.value {
        Value::Integer(value) => Ok(value),
        Value::Boolean(value) => Ok(value as i64),
        _ => Err(io::Error::other("control sin valor entero")),
    }
}

fn set_integer_control(device: &Device, id: u32, value: i64) -> io::Result<()> {
    device.set_control(Control {
        id,
        value: Value::Integer(value),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectFormat {
    Mjpeg,
    Yuyv,
}

impl DirectFormat {
    fn fourcc(self) -> FourCC {
        match self {
            Self::Mjpeg => FourCC::new(b"MJPG"),
            Self::Yuyv => FourCC::new(b"YUYV"),
        }
    }
}

#[derive(Clone, Copy)]
struct DirectLayout {
    format: DirectFormat,
    width: u32,
    height: u32,
    /// Bytes por fila que reporta el driver; puede incluir relleno en YUYV.
    stride: u32,
}

enum CaptureBackend {
    Direct,
    Ffmpeg(crate::ffmpeg_stderr::FfmpegCapture),
}

pub(crate) struct CaptureSession {
    backend: CaptureBackend,
    session_stop: Arc<AtomicBool>,
    pub(crate) frame_rx: Receiver<Arc<Vec<u8>>>,
    join: JoinHandle<FramePool>,
}

/// Ritmo de la cámara cuando nadie mira o está en pausa: la webcam sigue
/// abierta, pero sólo se decodifica un frame cada tanto.
pub(crate) const REST_INTERVAL: Duration = Duration::from_millis(500);

/// Lo que la fuente comunica a su captura.
#[derive(Clone, Default)]
pub(crate) struct CaptureSignals {
    pub stop: Arc<AtomicBool>,
    pub resting: Arc<AtomicBool>,
}

/// Decide qué frames se descartan sin decodificar.
#[derive(Default)]
struct RestPacer {
    last: Option<Instant>,
}

impl RestPacer {
    fn skip(&mut self, resting: bool, now: Instant) -> bool {
        if resting && self.last.is_some_and(|last| now - last < REST_INTERVAL) {
            return true;
        }
        self.last = Some(now);
        false
    }
}

impl CaptureSession {
    pub(crate) fn spawn(
        width: u32,
        height: u32,
        fps: u32,
        camera_path: &str,
        signals: CaptureSignals,
        metrics: SharedStageMetrics,
    ) -> Result<Self, String> {
        Self::spawn_with_frames(width, height, fps, camera_path, signals, metrics, None)
    }

    /// Recupera los buffers de la captura anterior sin sobrescribir los frames
    /// que todavía conservan composición o inferencia.
    pub(crate) fn spawn_with_frames(
        width: u32,
        height: u32,
        fps: u32,
        camera_path: &str,
        signals: CaptureSignals,
        metrics: SharedStageMetrics,
        frames: Option<FramePool>,
    ) -> Result<Self, String> {
        let mut frames = frames.unwrap_or_else(|| {
            FramePool::new(CAPTURE_FRAME_SLOTS, width as usize * height as usize * 4)
        });
        let session_stop = Arc::new(AtomicBool::new(false));
        let (frame_tx, frame_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(2);
        let candidates = capture_candidates(width, height, fps, camera_path);
        let direct_format = candidates.iter().find_map(|format| match format.as_str() {
            "MJPG" | "JPEG" => Some(DirectFormat::Mjpeg),
            "YUYV" => Some(DirectFormat::Yuyv),
            _ => None,
        });
        // Sin formatos anunciados se intenta MJPG, el modo habitual a 720p.
        let direct_format = match (direct_format, candidates.is_empty()) {
            (Some(format), _) => Some(format),
            (None, true) => Some(DirectFormat::Mjpeg),
            (None, false) => None,
        };
        if let Some(format) = direct_format {
            match open_direct(camera_path, width, height, fps, format) {
                Ok((device, stride)) => {
                    let layout = DirectLayout {
                        format,
                        width,
                        height,
                        stride,
                    };
                    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
                    let thread_stop = Arc::clone(&session_stop);
                    let thread_signals = signals.clone();
                    let thread_metrics = Arc::clone(&metrics);
                    let thread_frame_tx = frame_tx.clone();
                    let join = thread::spawn(move || {
                        let pace = || {
                            let stopped = thread_signals.stop.load(Ordering::Acquire)
                                || thread_stop.load(Ordering::Acquire);
                            (!stopped).then(|| thread_signals.resting.load(Ordering::Acquire))
                        };
                        run_direct_capture(
                            device,
                            layout,
                            thread_frame_tx,
                            ready_tx,
                            pace,
                            thread_metrics,
                            frames,
                        )
                    });
                    let ready = ready_rx
                        .recv_timeout(DIRECT_STARTUP_TIMEOUT)
                        .unwrap_or_else(|_| Err("sin frames de la cámara".into()));
                    match ready {
                        Ok(()) => {
                            return Ok(Self {
                                backend: CaptureBackend::Direct,
                                session_stop,
                                frame_rx,
                                join,
                            });
                        }
                        Err(error) => {
                            session_stop.store(true, Ordering::Release);
                            frames = join.join().map_err(|_| "el hilo de captura falló")?;
                            session_stop.store(false, Ordering::Release);
                            eprintln!("maski: captura V4L2 directa falló ({error}); uso FFmpeg");
                        }
                    }
                }
                Err(error) => {
                    eprintln!("maski: captura V4L2 directa no disponible ({error}); uso FFmpeg");
                }
            }
        }

        let input_format = candidates.first().map(|format| ffmpeg_input_format(format));
        let mut child = spawn_ffmpeg_capture(width, height, fps, camera_path, input_format)?;
        let stdout = child.stdout.take().ok_or("FFmpeg no expuso la captura")?;
        let fallback = crate::ffmpeg_stderr::FfmpegCapture::new(child)?;
        let join = thread::spawn(move || {
            run_ffmpeg_capture(stdout, width, height, frame_tx, signals, metrics, frames)
        });
        Ok(Self {
            backend: CaptureBackend::Ffmpeg(fallback),
            session_stop,
            frame_rx,
            join,
        })
    }

    /// Indica si la fuente terminó por sí sola (cámara desconectada o FFmpeg caído).
    pub(crate) fn has_exited(&mut self) -> bool {
        match &mut self.backend {
            CaptureBackend::Direct => self.join.is_finished(),
            CaptureBackend::Ffmpeg(child) => child.has_exited(),
        }
    }

    pub(crate) fn stop(self) {
        let _ = self.stop_and_recycle();
    }

    pub(crate) fn stop_and_recycle(self) -> Option<FramePool> {
        self.finish().0
    }

    pub(crate) fn stop_with_error(self) -> Option<String> {
        self.finish().1
    }

    fn finish(mut self) -> (Option<FramePool>, Option<String>) {
        self.session_stop.store(true, Ordering::Release);
        let error = match &mut self.backend {
            CaptureBackend::Ffmpeg(child) => child.finish(),
            CaptureBackend::Direct => None,
        };
        (self.join.join().ok(), error)
    }
}

fn open_direct(
    camera_path: &str,
    width: u32,
    height: u32,
    fps: u32,
    format: DirectFormat,
) -> io::Result<(Device, u32)> {
    let device = Device::with_path(camera_path)?;
    let mut requested = device.format()?;
    requested.width = width;
    requested.height = height;
    requested.fourcc = format.fourcc();
    let actual = device.set_format(&requested)?;
    if actual.width != width || actual.height != height || actual.fourcc != format.fourcc() {
        return Err(io::Error::other(format!(
            "la cámara entregó {}x{} {} en lugar de {width}x{height} {}",
            actual.width,
            actual.height,
            actual.fourcc,
            format.fourcc()
        )));
    }
    // Algunas cámaras no aceptan fijar FPS; se conserva su valor por defecto.
    let _ = device.set_params(&Parameters::with_fps(fps));
    Ok((device, actual.stride))
}

/// `pace`: `None` al detenerse; si no, si está en reposo.
fn run_direct_capture(
    device: Device,
    layout: DirectLayout,
    frame_tx: SyncSender<Arc<Vec<u8>>>,
    ready_tx: SyncSender<Result<(), String>>,
    pace: impl Fn() -> Option<bool>,
    metrics: SharedStageMetrics,
    mut frames: FramePool,
) -> FramePool {
    let DirectLayout {
        format,
        width,
        height,
        stride,
    } = layout;
    let mut previous_timestamp = None::<Duration>;
    let mut jpeg_scratch = Vec::new();
    let mut pacer = RestPacer::default();
    // Hasta el primer frame válido, el hilo informa a `spawn` si la captura
    // directa sirve; después los errores sólo descartan frames.
    let mut ready_tx = Some(ready_tx);
    let mut startup_failures = 0;
    'session: while pace().is_some() {
        let mut stream = match MmapStream::with_buffers(&device, Type::VideoCapture, V4L_BUFFERS) {
            Ok(stream) => stream,
            Err(error) => {
                if let Some(ready_tx) = ready_tx.take() {
                    let _ = ready_tx.send(Err(error.to_string()));
                }
                break;
            }
        };
        stream.set_timeout(V4L_POLL_TIMEOUT);
        loop {
            let Some(resting) = pace() else {
                break 'session;
            };
            let (buffer, meta) = match stream.next() {
                Ok(next) => next,
                Err(error) if error.kind() == io::ErrorKind::TimedOut => continue 'session,
                Err(error) => {
                    if let Some(ready_tx) = ready_tx.take() {
                        let _ = ready_tx.send(Err(error.to_string()));
                    }
                    break 'session;
                }
            };
            if meta.flags.contains(Flags::ERROR) {
                continue;
            }
            // El timestamp del driver separa la cadencia real de la cámara del
            // tiempo que tardamos en leerla.
            let timestamp = Duration::from_secs(meta.timestamp.sec as u64)
                + Duration::from_micros(meta.timestamp.usec as u64);
            if let Some(previous) = previous_timestamp
                && let Some(interval) = timestamp.checked_sub(previous)
            {
                record_stage(&metrics, Stage::Capture, interval);
            }
            previous_timestamp = Some(timestamp);
            if ready_tx.is_none() && pacer.skip(resting, Instant::now()) {
                continue;
            }

            let used = (meta.bytesused as usize).min(buffer.len());
            let decode_started = Instant::now();
            let Some(frame) = frames.acquire() else {
                continue;
            };
            let rgba = Arc::get_mut(frame).expect("slot exclusivo de captura");
            let decoded = match format {
                DirectFormat::Mjpeg => {
                    let jpeg = with_huffman_tables(&buffer[..used], &mut jpeg_scratch);
                    decode_mjpeg(jpeg, width, height, rgba)
                }
                DirectFormat::Yuyv => decode_yuyv(&buffer[..used], width, height, stride, rgba),
            };
            // Frames MJPG corruptos aparecen ocasionalmente en USB; se descartan.
            if let Err(error) = decoded {
                if ready_tx.is_some() {
                    startup_failures += 1;
                    if startup_failures >= DIRECT_STARTUP_MAX_FAILURES {
                        let _ = ready_tx.take().map(|ready| ready.send(Err(error)));
                        break 'session;
                    }
                }
                continue;
            }
            if let Some(ready_tx) = ready_tx.take() {
                let _ = ready_tx.send(Ok(()));
            }
            record_stage(&metrics, Stage::Decode, decode_started.elapsed());
            match frame_tx.try_send(Arc::clone(frame)) {
                Ok(()) | Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => break 'session,
            }
        }
    }
    frames
}

/// Muchas webcams omiten las tablas Huffman en MJPG porque el estándar
/// (OpenDML) fija las del Anexo K.3. Si el frame no trae DHT, se insertan antes
/// del SOS, como hace FFmpeg.
fn with_huffman_tables<'a>(jpeg: &'a [u8], scratch: &'a mut Vec<u8>) -> &'a [u8] {
    let mut start_of_scan = None;
    for (marker, position) in jpeg_segments(jpeg) {
        if marker == 0xC4 {
            return jpeg;
        }
        if marker == 0xDA {
            start_of_scan = Some(position);
            break;
        }
    }
    let Some(start_of_scan) = start_of_scan else {
        return jpeg;
    };
    scratch.clear();
    scratch.extend_from_slice(&jpeg[..start_of_scan]);
    scratch.extend_from_slice(standard_huffman_tables());
    scratch.extend_from_slice(&jpeg[start_of_scan..]);
    scratch
}

/// Marcadores y posiciones de los segmentos de cabecera, hasta el SOS incluido.
fn jpeg_segments(jpeg: &[u8]) -> impl Iterator<Item = (u8, usize)> + '_ {
    let mut position = 2;
    let mut finished = !jpeg.starts_with(&[0xFF, 0xD8]);
    std::iter::from_fn(move || {
        loop {
            if finished || position + 4 > jpeg.len() || jpeg[position] != 0xFF {
                return None;
            }
            let marker = jpeg[position + 1];
            if marker == 0xFF {
                position += 1;
                continue;
            }
            let start = position;
            if marker == 0xDA {
                finished = true;
            } else {
                let length = u16::from_be_bytes([jpeg[position + 2], jpeg[position + 3]]) as usize;
                position += 2 + length;
            }
            return Some((marker, start));
        }
    })
}

/// Segmentos DHT del Anexo K.3, tomados del codificador de `image`, que usa
/// exactamente esas tablas.
fn standard_huffman_tables() -> &'static [u8] {
    static TABLES: OnceLock<Vec<u8>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut jpeg = Vec::new();
        let _ = JpegEncoder::new(&mut jpeg).encode(&[0; 8 * 8 * 3], 8, 8, ExtendedColorType::Rgb8);
        jpeg_segments(&jpeg)
            .filter(|(marker, _)| *marker == 0xC4)
            .flat_map(|(_, start)| {
                let length = u16::from_be_bytes([jpeg[start + 2], jpeg[start + 3]]) as usize;
                jpeg[start..start + 2 + length].to_vec()
            })
            .collect()
    })
}

fn decode_mjpeg(jpeg: &[u8], width: u32, height: u32, rgba: &mut [u8]) -> Result<(), String> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(width as usize)
        .set_max_height(height as usize);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder
        .decode_headers()
        .map_err(|error| error.to_string())?;
    let dimensions = decoder.dimensions().ok_or("JPEG sin dimensiones")?;
    if dimensions != (width as usize, height as usize) {
        return Err(format!(
            "JPEG de {dimensions:?}, se esperaba {width}x{height}"
        ));
    }
    decoder.decode_into(rgba).map_err(|error| error.to_string())
}

fn decode_yuyv(
    yuyv: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    rgba: &mut [u8],
) -> Result<(), String> {
    let stride = stride.max(width * 2);
    if yuyv.len() < (stride * height) as usize {
        return Err("frame YUYV incompleto".into());
    }
    let image = YuvPackedImage {
        yuy: yuyv,
        yuy_stride: stride,
        width,
        height,
    };
    yuyv422_to_rgba(
        &image,
        rgba,
        width * 4,
        YuvRange::Limited,
        YuvStandardMatrix::Bt601,
    )
    .map_err(|error| error.to_string())
}

fn run_ffmpeg_capture(
    mut stdout: impl Read,
    width: u32,
    height: u32,
    frame_tx: SyncSender<Arc<Vec<u8>>>,
    signals: CaptureSignals,
    metrics: SharedStageMetrics,
    mut frames: FramePool,
) -> FramePool {
    let frame_bytes = width as usize * height as usize * 4;
    let mut previous_frame = None::<Instant>;
    let mut discarded = vec![0; frame_bytes];
    let mut pacer = RestPacer::default();
    while !signals.stop.load(Ordering::Acquire) {
        let mut frame = frames.acquire();
        let rgba = match frame.as_mut() {
            Some(slot) => Arc::get_mut(slot).expect("slot exclusivo de captura"),
            None => &mut discarded,
        };
        if stdout.read_exact(rgba).is_err() {
            break;
        }
        let received = Instant::now();
        if let Some(previous) = previous_frame {
            record_stage(&metrics, Stage::Capture, received - previous);
        }
        previous_frame = Some(received);
        let Some(frame) = frame else { continue };
        if pacer.skip(signals.resting.load(Ordering::Acquire), received) {
            continue;
        }
        match frame_tx.try_send(Arc::clone(frame)) {
            Ok(()) | Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
    frames
}

fn spawn_ffmpeg_capture(
    width: u32,
    height: u32,
    fps: u32,
    camera_path: &str,
    input_format: Option<String>,
) -> Result<Child, String> {
    let size = format!("{width}x{height}");
    let fps_string = fps.to_string();
    let mut command = Command::new("ffmpeg");
    maski_linux::prevent_descriptor_inheritance(&mut command);
    command.args(["-hide_banner", "-loglevel", "error", "-f", "v4l2"]);
    if let Some(input_format) = input_format.as_deref() {
        command.args(["-input_format", input_format]);
    }
    command
        .args([
            "-framerate",
            &fps_string,
            "-video_size",
            &size,
            "-i",
            camera_path,
            "-an",
            "-vf",
            "format=rgba",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_capture_fallback(command, camera_path)
}

fn spawn_capture_fallback(mut command: Command, camera_path: &str) -> Result<Child, String> {
    command.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => format!(
            "La captura de {camera_path} necesita FFmpeg como respaldo, pero no está instalado o no está en PATH. Instala FFmpeg para usar este respaldo."
        ),
        _ => format!("No se pudo abrir {camera_path} con FFmpeg: {error}"),
    })
}

/// Formatos de pixel que la cámara anuncia para el modo pedido, del preferido
/// (MJPG) al menos conveniente.
fn capture_candidates(width: u32, height: u32, fps: u32, camera_path: &str) -> Vec<String> {
    let Ok(formats) = maski_linux::list_video_formats(camera_path) else {
        return Vec::new();
    };
    let mut candidates: Vec<_> = formats
        .into_iter()
        .filter(|format| {
            format.width == width
                && format.height == height
                && (format.frame_rates.is_empty() || format.frame_rates.contains(&fps))
        })
        .map(|format| format.pixel_format)
        .collect();
    candidates.sort_by_key(|format| match format.as_str() {
        "MJPG" | "JPEG" => 0,
        "YUYV" => 1,
        _ => 2,
    });
    candidates.dedup();
    candidates
}

fn ffmpeg_input_format(pixel_format: &str) -> String {
    match pixel_format {
        "MJPG" | "JPEG" => "mjpeg".to_string(),
        "YUYV" => "yuyv422".to_string(),
        "H264" => "h264".to_string(),
        value => value.to_ascii_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    #[test]
    fn missing_ffmpeg_is_reported_only_when_spawning_the_fallback() {
        // PATH pertenece al proceso hijo; no se altera el entorno de las
        // otras pruebas ni se abre ningún nodo V4L2.
        let directory = std::env::temp_dir().join(format!(
            "maski-empty-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let mut command = Command::new("ffmpeg");
        command.env("PATH", &directory);
        let result = spawn_capture_fallback(command, "/dev/video-test");
        std::fs::remove_dir(directory).unwrap();
        let error = result.unwrap_err();
        assert!(error.contains("/dev/video-test"));
        assert!(error.contains("necesita FFmpeg como respaldo"));
        assert!(error.contains("no está instalado o no está en PATH"));
        assert!(error.contains("Instala FFmpeg"));
    }

    #[test]
    fn fallback_capture_drops_full_queue_frames_without_overwriting_readers() {
        let input: Vec<u8> = (1..=20).flat_map(|value| [value; 8]).collect();
        let (tx, rx) = mpsc::sync_channel(2);
        run_ffmpeg_capture(
            io::Cursor::new(input),
            2,
            1,
            tx,
            CaptureSignals::default(),
            Arc::new(std::sync::Mutex::new(crate::pipeline::StageMetrics::new())),
            FramePool::new(CAPTURE_FRAME_SLOTS, 8),
        );
        assert_eq!(rx.recv().unwrap().as_slice(), [1; 8]);
        assert_eq!(rx.recv().unwrap().as_slice(), [2; 8]);
        assert!(rx.recv().is_err());
    }

    #[test]
    fn resting_capture_spaces_frames_and_wakes_with_the_next_one() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pacer = RestPacer::default();
        assert!(!pacer.skip(false, at(0)));
        // Entra en reposo: el último frame decodificado cuenta.
        assert!(pacer.skip(true, at(33)));
        assert!(pacer.skip(true, at(499)));
        assert!(!pacer.skip(true, at(500)));
        assert!(pacer.skip(true, at(533)));
        // Al despertar no espera al siguiente turno.
        assert!(!pacer.skip(false, at(566)));
        assert!(!pacer.skip(false, at(599)));

        let (tx, rx) = mpsc::sync_channel(2);
        let signals = CaptureSignals::default();
        signals.resting.store(true, Ordering::Release);
        run_ffmpeg_capture(
            io::Cursor::new([[1; 8], [2; 8], [3; 8]].concat()),
            2,
            1,
            tx,
            signals,
            Arc::new(std::sync::Mutex::new(crate::pipeline::StageMetrics::new())),
            FramePool::new(CAPTURE_FRAME_SLOTS, 8),
        );
        assert_eq!(rx.recv().unwrap().as_slice(), [1; 8]);
        assert!(rx.recv().is_err());
    }

    #[test]
    fn fallback_capture_reuses_frames_across_sessions_with_live_readers() {
        let mut frames = FramePool::new(2, 8);
        let initial: Vec<_> = (0..2)
            .map(|_| Arc::clone(frames.acquire().unwrap()))
            .collect();
        let mut initial_pointers: Vec<_> = initial.iter().map(|frame| frame.as_ptr()).collect();
        initial_pointers.sort_unstable();
        drop(initial);
        let metrics = Arc::new(std::sync::Mutex::new(crate::pipeline::StageMetrics::new()));
        let capture = |frames, value| {
            let (tx, rx) = mpsc::sync_channel(2);
            let frames = run_ffmpeg_capture(
                io::Cursor::new(vec![value; 8]),
                2,
                1,
                tx,
                CaptureSignals::default(),
                Arc::clone(&metrics),
                frames,
            );
            (frames, rx.recv().unwrap())
        };
        let (frames, previous) = capture(frames, 17);
        // Una sesión nueva debe respetar al lector de la sesión anterior.
        let (mut frames, current) = capture(frames, 23);
        assert_eq!(previous.as_slice(), [17; 8]);
        assert_eq!(current.as_slice(), [23; 8]);
        assert_ne!(previous.as_ptr(), current.as_ptr());
        assert!(frames.acquire().is_none());
        drop(previous);
        drop(current);
        let recycled: Vec<_> = (0..2)
            .map(|_| Arc::clone(frames.acquire().unwrap()))
            .collect();
        let mut recycled_pointers: Vec<_> = recycled.iter().map(|frame| frame.as_ptr()).collect();
        recycled_pointers.sort_unstable();
        assert_eq!(recycled_pointers, initial_pointers);
    }

    fn encode_jpeg(image: &RgbImage) -> Vec<u8> {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(image)
            .unwrap();
        jpeg
    }

    /// Simula una webcam que omite las tablas Huffman (LifeCam HD-3000).
    fn strip_huffman_tables(jpeg: &[u8]) -> Vec<u8> {
        let segments: Vec<_> = jpeg_segments(jpeg).collect();
        let mut stripped = jpeg.to_vec();
        for &(_, start) in segments.iter().rev().filter(|(marker, _)| *marker == 0xC4) {
            let length = u16::from_be_bytes([jpeg[start + 2], jpeg[start + 3]]) as usize;
            stripped.drain(start..start + 2 + length);
        }
        stripped
    }

    #[test]
    fn decodes_mjpeg_frames_without_huffman_tables() {
        let jpeg = encode_jpeg(&RgbImage::from_pixel(16, 8, image::Rgb([30, 160, 220])));
        let stripped = strip_huffman_tables(&jpeg);
        assert!(!jpeg_segments(&stripped).any(|(marker, _)| marker == 0xC4));

        let mut scratch = Vec::new();
        let mut rgba = vec![0; 16 * 8 * 4];
        decode_mjpeg(
            with_huffman_tables(&stripped, &mut scratch),
            16,
            8,
            &mut rgba,
        )
        .unwrap();
        assert!(rgba[0].abs_diff(30) <= 4 && rgba[1].abs_diff(160) <= 4);
    }

    #[test]
    fn keeps_jpeg_frames_that_already_have_huffman_tables() {
        let jpeg = encode_jpeg(&RgbImage::new(8, 8));
        let mut scratch = Vec::new();
        assert_eq!(with_huffman_tables(&jpeg, &mut scratch), jpeg.as_slice());
    }

    #[test]
    fn decodes_mjpeg_frames_to_rgba() {
        let jpeg = encode_jpeg(&RgbImage::from_pixel(16, 8, image::Rgb([200, 40, 40])));
        let mut rgba = vec![0; 16 * 8 * 4];
        decode_mjpeg(&jpeg, 16, 8, &mut rgba).unwrap();
        let pixel = &rgba[..4];
        assert!(pixel[0].abs_diff(200) <= 4 && pixel[1].abs_diff(40) <= 4);
        assert_eq!(pixel[3], 255);
    }

    #[test]
    fn rejects_mjpeg_frames_with_unexpected_size() {
        let jpeg = encode_jpeg(&RgbImage::new(16, 8));
        let mut rgba = vec![0; 32 * 8 * 4];
        assert!(decode_mjpeg(&jpeg, 32, 8, &mut rgba).is_err());
    }

    #[test]
    fn decodes_yuyv_gray_to_rgba() {
        // Y=126, U=V=128 es gris medio en rango limitado BT.601.
        let yuyv = [126, 128, 126, 128].repeat(4);
        let mut rgba = vec![0; 4 * 2 * 4];
        decode_yuyv(&yuyv, 4, 2, 8, &mut rgba).unwrap();
        for pixel in rgba.chunks_exact(4) {
            assert!(pixel[0].abs_diff(128) <= 3);
            assert_eq!(pixel[0], pixel[1]);
            assert_eq!(pixel[1], pixel[2]);
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn prefers_aperture_priority_for_automatic_exposure() {
        // LifeCam HD-3000: sólo manual (1) y prioridad de apertura (3).
        assert_eq!(automatic_exposure_mode(&[1, 3]), Some(3));
        assert_eq!(automatic_exposure_mode(&[0, 1, 2, 3]), Some(3));
        assert_eq!(automatic_exposure_mode(&[0, 1]), Some(0));
        // Prioridad de obturador fija el tiempo: no cuenta como automática.
        assert_eq!(automatic_exposure_mode(&[1, 2]), None);
        assert_eq!(automatic_exposure_mode(&[]), None);
    }

    #[test]
    #[ignore = "requiere una webcam libre con exposición automática"]
    fn applies_and_restores_automatic_exposure() {
        let camera = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| !device.is_virtual)
            .unwrap();
        let read = |id| integer_control(&Device::with_path(&camera.path).unwrap(), id).unwrap();
        let (mode, time) = (read(CID_EXPOSURE_AUTO), read(CID_EXPOSURE_ABSOLUTE));
        let applied = AutomaticExposure::apply(&camera.path).unwrap();
        assert!([EXPOSURE_APERTURE_PRIORITY, EXPOSURE_AUTO].contains(&read(CID_EXPOSURE_AUTO)));
        assert_eq!(applied.changed(), mode != read(CID_EXPOSURE_AUTO));
        drop(applied);
        assert_eq!(
            (read(CID_EXPOSURE_AUTO), read(CID_EXPOSURE_ABSOLUTE)),
            (mode, time)
        );
        // Fuerza la transición aunque la webcam ya estuviera en automático.
        // Ambos guardias restauran también si una comprobación falla.
        let manual = FrameRateExposure::apply(&camera.path, 30).unwrap();
        let manual_time = read(CID_EXPOSURE_ABSOLUTE);
        assert_eq!(read(CID_EXPOSURE_AUTO), EXPOSURE_MANUAL);
        let automatic = AutomaticExposure::apply(&camera.path).unwrap();
        assert!(automatic.changed());
        assert!([EXPOSURE_APERTURE_PRIORITY, EXPOSURE_AUTO].contains(&read(CID_EXPOSURE_AUTO)));
        drop(automatic);
        assert_eq!(
            (read(CID_EXPOSURE_AUTO), read(CID_EXPOSURE_ABSOLUTE)),
            (EXPOSURE_MANUAL, manual_time)
        );
        drop(manual);
        assert_eq!(
            (read(CID_EXPOSURE_AUTO), read(CID_EXPOSURE_ABSOLUTE)),
            (mode, time)
        );
    }

    #[test]
    fn maps_brightness_percentages_to_the_camera_range() {
        // LifeCam HD-3000: 30..=255, paso 1.
        assert_eq!(brightness_from_percent(30, 255, 1, 0), 30);
        assert_eq!(brightness_from_percent(30, 255, 1, 50), 143);
        assert_eq!(brightness_from_percent(30, 255, 1, 100), 255);
        assert_eq!(brightness_from_percent(30, 255, 1, 250), 255);
        // Respeta el paso anunciado y no sale del rango.
        assert_eq!(brightness_from_percent(-64, 64, 8, 50), 0);
        assert_eq!(brightness_from_percent(0, 10, 4, 100), 8);
    }

    #[test]
    fn automatic_brightness_stays_near_the_factory_value() {
        // LifeCam HD-3000: 30..=255, valor de fábrica 133.
        let limits = auto_brightness_limits(30, 255, 1, 133);
        assert_eq!(limits, (77, 189));
        assert_eq!(auto_brightness_limits(0, 10, 4, 5), (4, 8));
        assert_eq!(auto_brightness_limits(30, 255, 1, 250), (194, 255));
        // Con poca luz sube hasta el límite y se queda ahí, no hasta 255.
        let mut brightness = 140;
        while let Some(next) = auto_brightness(brightness, 30, 255, 1, limits, 20.0) {
            assert!(next > brightness && next <= 189);
            brightness = next;
        }
        assert_eq!(brightness, 189);
        // Un extremo que dejó otra aplicación vuelve al límite más cercano.
        assert_eq!(auto_brightness(255, 30, 255, 1, limits, 20.0), Some(189));
        assert_eq!(auto_brightness(30, 30, 255, 1, limits, 250.0), Some(77));
        // La zona muerta no deja un extremo heredado fuera del rango seguro.
        assert_eq!(auto_brightness(255, 30, 255, 1, limits, 118.0), Some(189));
        assert_eq!(auto_brightness(30, 30, 255, 1, limits, 118.0), Some(77));
        assert_eq!(auto_brightness(255, 30, 255, 1, limits, f64::NAN), None);
    }

    #[test]
    fn automatic_brightness_converges_without_overshooting() {
        assert_eq!(auto_brightness(140, 30, 255, 1, (30, 255), 118.0), None);
        assert_eq!(auto_brightness(140, 30, 255, 1, (30, 255), 128.0), None);
        assert_eq!(auto_brightness(140, 30, 255, 1, (30, 255), f64::NAN), None);
        // Oscuro: sube, como mucho un octavo del rango por paso.
        assert_eq!(auto_brightness(140, 30, 255, 1, (30, 255), 20.0), Some(168));
        assert_eq!(auto_brightness(140, 30, 255, 1, (30, 255), 90.0), Some(152));
        // Saturado: baja.
        assert_eq!(
            auto_brightness(140, 30, 255, 1, (30, 255), 200.0),
            Some(112)
        );
        // En el límite no hay nada que hacer; con pasos grandes avanza uno.
        assert_eq!(auto_brightness(255, 30, 255, 1, (30, 255), 20.0), None);
        assert_eq!(auto_brightness(30, 30, 255, 1, (30, 255), 250.0), None);
        assert_eq!(auto_brightness(5, 0, 10, 5, (0, 10), 100.0), Some(10));

        // Modelo de la LifeCam medido (~0,93 de luminancia por unidad): la
        // corrección se acerca al objetivo y no lo cruza.
        let scene = |brightness: i64, offset: f64| 0.93 * brightness as f64 + offset;
        for offset in [-120.0, -60.0, 0.0, 40.0] {
            let mut brightness = 140;
            for _ in 0..12 {
                let before = scene(brightness, offset);
                let Some(next) = auto_brightness(brightness, 30, 255, 1, (30, 255), before) else {
                    break;
                };
                let after = scene(next, offset);
                assert!(
                    (BRIGHTNESS_TARGET_LUMA - after).abs()
                        < (BRIGHTNESS_TARGET_LUMA - before).abs()
                );
                assert_eq!(
                    (BRIGHTNESS_TARGET_LUMA - after).signum(),
                    (BRIGHTNESS_TARGET_LUMA - before).signum()
                );
                brightness = next;
            }
            let luma = scene(brightness, offset);
            assert!(
                (luma - BRIGHTNESS_TARGET_LUMA).abs() <= BRIGHTNESS_DEADBAND
                    || brightness == 30
                    || brightness == 255
            );
        }
    }

    #[test]
    fn starts_on_the_lifecam_exposure_scale() {
        // LifeCam HD-3000: 5..=20000. A 30 FPS el límite es 300 → 156; a 15 FPS, 312.
        assert_eq!(
            exposure_at(20_000, initial_exposure_step(20_000, 5, 30)),
            156
        );
        assert_eq!(
            exposure_at(20_000, initial_exposure_step(20_000, 5, 15)),
            312
        );
        // Si el máximo ya cabe en el frame se usa tal cual.
        assert_eq!(initial_exposure_step(200, 1, 30), 0);
    }

    #[test]
    fn shortens_exposure_until_the_camera_keeps_the_frame_rate() {
        let frame_ms = 1_000.0 / 30.0;
        assert_eq!(
            exposure_decision(20_000, 5, 7, 0, 133.3, frame_ms),
            ExposureDecision::Reduce(8)
        );
        assert_eq!(
            exposure_decision(20_000, 5, 8, 1, 33.4, frame_ms),
            ExposureDecision::Settled
        );
    }

    #[test]
    fn gives_up_when_shorter_exposures_do_not_help() {
        let frame_ms = 1_000.0 / 30.0;
        assert_eq!(
            exposure_decision(20_000, 5, 10, 3, 133.3, frame_ms),
            ExposureDecision::GiveUp
        );
        // 20000 >> 12 = 4, por debajo del mínimo de la cámara.
        assert_eq!(
            exposure_decision(20_000, 5, 11, 0, 133.3, frame_ms),
            ExposureDecision::GiveUp
        );
    }

    #[test]
    fn prefers_mjpeg_for_ffmpeg_fallback_names() {
        assert_eq!(ffmpeg_input_format("MJPG"), "mjpeg");
        assert_eq!(ffmpeg_input_format("YUYV"), "yuyv422");
        assert_eq!(ffmpeg_input_format("NV12"), "nv12");
    }
}
