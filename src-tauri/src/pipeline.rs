use crate::{
    background_video::{VideoPlayer, VideoSource},
    capture::{
        AutomaticExposure, CameraBrightness, CaptureSession, CaptureTarget, ExposureUpdate,
        FrameRateExposure,
    },
    frame_pool::FramePool,
    models::{self, ModelDescriptor},
    output::VirtualCameraOutput,
    resize::RgbaResizer,
    types::{EngineState, EngineStatus, LatencySummary, StageLatencies},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use fast_image_resize::FilterType;
use half::f16;
use image::{RgbaImage, codecs::jpeg::JpegEncoder};
use maski_core::{AlphaMap, InputSize, Mask, MaskiError, SegmentationEngine, SegmentationQuality};
use ort::{
    ep,
    memory::{AllocationDevice, AllocatorType, MemoryInfo, MemoryType},
    session::{
        IoBinding, Session, SessionOutputs,
        builder::{GraphOptimizationLevel, SessionBuilder},
    },
    value::{PrimitiveTensorElementType, Tensor, TensorValueType},
};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

/// Tamaño de `src` y `downsample_ratio` que recibe RVM. La red base trabaja a
/// `src × ratio` y el refinador devuelve `pha` al tamaño de `src`; los estados
/// recurrentes dependen sólo de la resolución interna.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RvmInput {
    pub width: usize,
    pub height: usize,
    pub downsample_ratio: f32,
}

impl RvmInput {
    // 256×144 conserva una carga razonable en CPU, pero entrega 2,56 veces más
    // detalle que el antiguo 160×90 en bordes, cabello y objetos cercanos.
    pub const BASE: Self = Self {
        width: 256,
        height: 144,
        downsample_ratio: 1.0,
    };
    /// Refinador (fase 1.8): misma resolución interna (256×144) y alfa a
    /// 640×360. El usuario confirmó bordes mejores en su webcam.
    pub const REFINED: Self = Self {
        width: 640,
        height: 360,
        downsample_ratio: 0.4,
    };
}

/// Elección de la entrada RVM según la calidad del perfil. Se resuelve en
/// cada frame: el usuario puede cambiarla en vivo y un modelo nuevo puede
/// usar otro backend.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RvmInputPolicy {
    Automatic,
    Fixed(RvmInput),
}

impl From<SegmentationQuality> for RvmInputPolicy {
    fn from(quality: SegmentationQuality) -> Self {
        match quality {
            SegmentationQuality::Auto => Self::Automatic,
            SegmentationQuality::Performance => Self::Fixed(RvmInput::BASE),
            SegmentationQuality::Detail => Self::Fixed(RvmInput::REFINED),
        }
    }
}

impl From<RvmInput> for InputSize {
    fn from(input: RvmInput) -> Self {
        Self {
            width: input.width,
            height: input.height,
        }
    }
}

impl RvmInputPolicy {
    fn resolve(self, cuda: bool, width: u32, height: u32) -> RvmInput {
        let fits_refined = width as usize >= RvmInput::REFINED.width
            && height as usize >= RvmInput::REFINED.height;
        match self {
            Self::Fixed(input) => input,
            // En CPU el p95 del hilo de inferencia quedó en 32,7 de 33,3 ms con
            // el refinador, y ampliar una captura menor no añade detalle.
            Self::Automatic if cuda && fits_refined => RvmInput::REFINED,
            Self::Automatic => RvmInput::BASE,
        }
    }
}

/// Ancho con el que se calibraron los radios de sensibilidad y bordes.
const MASK_REFERENCE_WIDTH: usize = 256;
const LATENCY_WINDOW_SAMPLES: usize = 300;
const CAPTURE_RETRY_INTERVAL: Duration = Duration::from_secs(1);
const CAPTURE_STALL_TIMEOUT: Duration = Duration::from_secs(3);
const CONSUMER_POLL_INTERVAL: Duration = Duration::from_millis(500);
const CONSUMER_STABLE_OBSERVATIONS: u8 = 2;

struct LatencyWindow {
    samples_us: VecDeque<u64>,
    capacity: usize,
}

impl LatencyWindow {
    fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "la ventana de latencia no puede estar vacía");
        Self {
            samples_us: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    fn record(&mut self, elapsed: Duration) {
        if self.samples_us.len() == self.capacity {
            self.samples_us.pop_front();
        }
        self.samples_us
            .push_back(elapsed.as_micros().min(u64::MAX as u128) as u64);
    }

    fn clear(&mut self) {
        self.samples_us.clear();
    }

    fn len(&self) -> usize {
        self.samples_us.len()
    }

    fn summary(&self) -> Option<LatencySummary> {
        self.percentiles_ms()
            .map(|(p50_ms, p95_ms)| LatencySummary { p50_ms, p95_ms })
    }

    fn percentiles_ms(&self) -> Option<(f64, f64)> {
        if self.samples_us.is_empty() {
            return None;
        }
        let mut sorted: Vec<_> = self.samples_us.iter().copied().collect();
        sorted.sort_unstable();
        let p50 = nearest_rank(&sorted, 50) as f64 / 1_000.0;
        let p95 = nearest_rank(&sorted, 95) as f64 / 1_000.0;
        Some((round_tenth(p50), round_tenth(p95)))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Capture,
    Decode,
    Preprocess,
    Inference,
    Postprocess,
    Compose,
    Convert,
    Write,
}

const MODEL_STAGES: [Stage; 3] = [Stage::Preprocess, Stage::Inference, Stage::Postprocess];

/// Ventanas móviles compartidas por los hilos de captura, inferencia y salida.
/// Cada hilo registra su propia etapa; el bucle principal las publica.
pub(crate) struct StageMetrics {
    windows: [LatencyWindow; 8],
}

impl StageMetrics {
    pub(crate) fn new() -> Self {
        Self {
            windows: std::array::from_fn(|_| LatencyWindow::new(LATENCY_WINDOW_SAMPLES)),
        }
    }

    fn record(&mut self, stage: Stage, elapsed: Duration) {
        self.windows[stage as usize].record(elapsed);
    }

    fn clear(&mut self, stages: &[Stage]) {
        for stage in stages {
            self.windows[*stage as usize].clear();
        }
    }

    fn clear_all(&mut self) {
        self.windows.iter_mut().for_each(LatencyWindow::clear);
    }

    /// Cadencia reciente de la cámara: p50 del intervalo de captura y muestras.
    fn capture_cadence(&self) -> (Option<f64>, usize) {
        let window = &self.windows[Stage::Capture as usize];
        (window.percentiles_ms().map(|(p50, _)| p50), window.len())
    }

    fn summary(&self) -> StageLatencies {
        let stage = |stage: Stage| self.windows[stage as usize].summary();
        StageLatencies {
            capture: stage(Stage::Capture),
            decode: stage(Stage::Decode),
            preprocess: stage(Stage::Preprocess),
            inference: stage(Stage::Inference),
            postprocess: stage(Stage::Postprocess),
            compose: stage(Stage::Compose),
            convert: stage(Stage::Convert),
            write: stage(Stage::Write),
        }
    }
}

pub(crate) type SharedStageMetrics = Arc<Mutex<StageMetrics>>;

pub(crate) fn record_stage(metrics: &SharedStageMetrics, stage: Stage, elapsed: Duration) {
    if let Ok(mut metrics) = metrics.lock() {
        metrics.record(stage, elapsed);
    }
}

fn nearest_rank(sorted: &[u64], percentile: usize) -> u64 {
    let rank = (percentile * sorted.len()).div_ceil(100);
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn round_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[derive(Default)]
struct ConsumerTracker {
    connected: bool,
    candidate: bool,
    observations: u8,
}

impl ConsumerTracker {
    fn observe(&mut self, candidate: bool) -> Option<bool> {
        if candidate == self.connected {
            self.candidate = candidate;
            self.observations = 0;
            return None;
        }
        if candidate != self.candidate {
            self.candidate = candidate;
            self.observations = 1;
        } else {
            self.observations = self.observations.saturating_add(1);
        }
        if self.observations < CONSUMER_STABLE_OBSERVATIONS {
            return None;
        }
        self.connected = candidate;
        self.observations = 0;
        Some(candidate)
    }
}

#[derive(Clone)]
pub enum BackgroundSource {
    Transparent,
    Blur,
    Color([u8; 3]),
    Image(Arc<RgbaImage>),
    /// Los ajustes se clonan en cada frame: el Arc evita copiar la ruta.
    Video(Arc<VideoSource>),
}

#[derive(Clone)]
pub struct NativeEffectSettings {
    pub background: BackgroundSource,
    pub standby_background: BackgroundSource,
    pub blur_strength: u8,
    pub detection_sensitivity: u8,
    pub edge_softness: u8,
    pub temporal_smoothing: u8,
    pub brightness: u8,
    pub contrast: u8,
    pub mirror_composition: bool,
    pub mirror_camera: bool,
    pub mirror_background: bool,
    pub mirror_standby_background: bool,
    /// Fija la exposición para que la cámara no baje los FPS con poca luz.
    pub prioritize_frame_rate: bool,
    pub quality: SegmentationQuality,
    pub camera_brightness: CameraBrightnessSetting,
}

/// Uso del control `brightness` de la webcam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraBrightnessSetting {
    /// Maski no lo toca: la cámara conserva su valor.
    Unchanged,
    /// Porcentaje del rango que anuncia la cámara.
    Manual(u8),
    /// Ajusta el brillo para acercar la luminancia de la persona al objetivo.
    Automatic,
}

/// Luminancia de la persona acumulada por el hilo de inferencia; el bucle
/// principal la promedia y la vacía una vez por segundo.
#[derive(Default)]
struct LumaMeter {
    sum: f64,
    count: u32,
}

impl LumaMeter {
    fn take_average(&mut self) -> Option<f64> {
        let average = (self.count > 0).then(|| self.sum / self.count as f64);
        *self = Self::default();
        average
    }
}

/// Luminancia BT.601 media de la persona en el frame que vio el modelo,
/// ponderada por su alfa. Con menos del 2 % de persona se mide el frame entero.
fn person_luma(rgba: &[u8], mask: &Mask) -> Option<f64> {
    let pixels = rgba.len() / 4;
    if pixels == 0 || mask.alpha.len() != pixels {
        return None;
    }
    let (mut weighted, mut weights, mut total) = (0_u64, 0_u64, 0_u64);
    for (pixel, alpha) in rgba.chunks_exact(4).zip(&mask.alpha) {
        // 0,299 R + 0,587 G + 0,114 B en milésimas, sin coma flotante.
        let luma = 299 * pixel[0] as u64 + 587 * pixel[1] as u64 + 114 * pixel[2] as u64;
        weighted += luma * *alpha as u64;
        weights += *alpha as u64;
        total += luma;
    }
    let luma = if weights * 50 < pixels as u64 * 255 {
        total as f64 / pixels as f64
    } else {
        weighted as f64 / weights as f64
    };
    Some(luma / 1000.0)
}

impl Default for NativeEffectSettings {
    fn default() -> Self {
        Self {
            background: BackgroundSource::Blur,
            standby_background: BackgroundSource::Color([23, 25, 35]),
            blur_strength: 48,
            detection_sensitivity: 65,
            edge_softness: 42,
            temporal_smoothing: 65,
            brightness: 100,
            contrast: 100,
            mirror_composition: false,
            mirror_camera: false,
            mirror_background: false,
            mirror_standby_background: false,
            prioritize_frame_rate: false,
            quality: SegmentationQuality::Auto,
            camera_brightness: CameraBrightnessSetting::Unchanged,
        }
    }
}

impl NativeEffectSettings {
    fn for_standby(mut self) -> Self {
        self.background = self.standby_background.clone();
        self.brightness = 100;
        self.contrast = 100;
        self.mirror_camera = false;
        self.mirror_background = self.mirror_standby_background;
        self
    }
}

// Los tensores de salida conservan su OrtValue y la sesión que los creó.
// Se prestan al run siguiente: no se copian sus datos ni sus dimensiones.
struct RecurrentTensors<T: PrimitiveTensorElementType + std::fmt::Debug + 'static> {
    initial: [Tensor<T>; 4],
    current: Option<[Tensor<T>; 4]>,
    cuda: Option<CudaBinding>,
}

impl<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Default + Copy>
    RecurrentTensors<T>
{
    fn new() -> Result<Self, String> {
        let zero = || Tensor::from_array(([1, 1, 1, 1], vec![T::default()])).map_err(ort_error);
        Ok(Self {
            initial: [zero()?, zero()?, zero()?, zero()?],
            current: None,
            cuda: None,
        })
    }

    fn new_cuda(session: &Session) -> Result<Self, String> {
        let mut state = Self::new()?;
        // to() es síncrono en rc.12. Nunca se escribe una slice sobre GPU.
        for tensor in &mut state.initial {
            *tensor = tensor.to(AllocationDevice::CUDA, 0).map_err(ort_error)?;
        }
        state.cuda = Some(CudaBinding::new(session)?);
        Ok(state)
    }

    fn inputs(&self) -> &[Tensor<T>; 4] {
        self.current.as_ref().unwrap_or(&self.initial)
    }

    fn reset(&mut self) {
        self.current = None;
    }
}

struct CudaBinding {
    binding: IoBinding,
}

impl CudaBinding {
    fn new(session: &Session) -> Result<Self, String> {
        Ok(Self {
            binding: session.create_binding().map_err(ort_error)?,
        })
    }

    fn infer<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Copy>(
        &mut self,
        session: &mut Session,
        src: &Tensor<T>,
        ratio: &Tensor<f32>,
        recurrent: &[Tensor<T>; 4],
        to_f32: fn(T) -> f32,
    ) -> Result<(AlphaMap, [Tensor<T>; 4]), String> {
        let mut result = (|| {
            // MemoryInfo no implementa Send en rc.12. Se crea localmente:
            // LoadedModel y el IoBinding sí pueden viajar al hilo de inferencia.
            let gpu = MemoryInfo::new(
                AllocationDevice::CUDA,
                0,
                AllocatorType::Device,
                MemoryType::Default,
            )
            .map_err(ort_error)?;
            let cpu = MemoryInfo::new(
                AllocationDevice::CPU,
                0,
                AllocatorType::Device,
                MemoryType::Default,
            )
            .map_err(ort_error)?;
            self.binding.bind_input("src", src).map_err(ort_error)?;
            self.binding
                .bind_input("downsample_ratio", ratio)
                .map_err(ort_error)?;
            for (name, tensor) in ["r1i", "r2i", "r3i", "r4i"].into_iter().zip(recurrent) {
                self.binding.bind_input(name, tensor).map_err(ort_error)?;
            }
            self.binding
                .bind_output_to_device("pha", &cpu)
                .map_err(ort_error)?;
            for name in ["r1o", "r2o", "r3o", "r4o"] {
                self.binding
                    .bind_output_to_device(name, &gpu)
                    .map_err(ort_error)?;
            }
            self.binding.synchronize_inputs().map_err(ort_error)?;
            let outputs = session.run_binding(&self.binding).map_err(ort_error)?;
            // Completa tanto el cálculo como la transferencia del alfa a CPU
            // antes de leerlo o publicar los estados para el siguiente frame.
            self.binding.synchronize_outputs().map_err(ort_error)?;
            take_rvm_outputs(outputs, to_f32, AllocationDevice::CUDA)
        })();
        if let Err(error) = &mut result {
            // También termina cualquier transferencia/cálculo ya encolado
            // si el fallo ocurrió a mitad del binding o durante RunWithBinding.
            if let Err(sync_error) = self.binding.synchronize() {
                *error = format!("{error}; no se pudo sincronizar CUDA: {sync_error}");
            }
        }
        // BindOutputToDevice reutiliza su salida mientras siga enlazada. Se
        // limpia incluso ante errores para que el próximo run no sobrescriba
        // recurrent ni retenga fuente/salidas descartadas. Los OrtValue
        // extraídos conservan su propiedad y la sesión mediante Arc.
        self.binding.clear();
        result
    }
}

enum RecurrentState {
    F32(RecurrentTensors<f32>),
    F16(RecurrentTensors<f16>),
}

fn rvm_session_builder() -> Result<SessionBuilder, String> {
    // Limita la competencia con rayon a cuatro hilos y, en máquinas pequeñas,
    // a la mitad de los procesadores. Incluye las sesiones que se solapan
    // mientras se carga un modelo para sustituirlo en vivo.
    let threads = thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(4));
    Session::builder()
        .map_err(ort_error)?
        .with_intra_threads(threads)
        .map_err(|error| error.to_string())?
        // rc.12 distingue Level3 (layout) de All (default del runtime).
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|error| error.to_string())
}

pub struct LoadedModel {
    segmenter: Box<dyn SegmentationEngine>,
    pub descriptor: ModelDescriptor,
    pub backend: String,
}

impl LoadedModel {
    pub fn load(
        descriptor: ModelDescriptor,
        path: &Path,
        prefer_cuda: bool,
    ) -> Result<Self, String> {
        let (segmenter, backend) = RvmSegmenter::load(&descriptor, path, prefer_cuda)?;
        Ok(Self {
            segmenter: Box::new(segmenter),
            descriptor,
            backend,
        })
    }
}

struct RvmSegmenter {
    session: Session,
    recurrent: RecurrentState,
    /// Entrada resuelta en el último `configure`.
    input: Option<RvmInput>,
}

impl RvmSegmenter {
    fn load(
        descriptor: &ModelDescriptor,
        path: &Path,
        prefer_cuda: bool,
    ) -> Result<(Self, String), String> {
        let family = models::family(&descriptor.family)?;
        family.check_supported()?;
        let (segmenter, backend) = Self::load_session(descriptor, path, prefer_cuda)?;
        family.check_session(
            segmenter.session.inputs().iter().map(|input| input.name()),
            segmenter
                .session
                .outputs()
                .iter()
                .map(|output| output.name()),
        )?;
        Ok((segmenter, backend))
    }

    fn load_session(
        descriptor: &ModelDescriptor,
        path: &Path,
        prefer_cuda: bool,
    ) -> Result<(Self, String), String> {
        if descriptor.precision == "fp16" && !prefer_cuda {
            return Err("Este modelo FP16 requiere CUDA Toolkit, cuBLAS y cuDNN; usa la variante FP32 en CPU".into());
        }
        let fp16 = descriptor.precision == "fp16";
        if prefer_cuda {
            let cuda_session = (|| -> Result<RvmSegmenter, String> {
                let builder = rvm_session_builder()?;
                let mut builder = builder
                    .with_execution_providers([ep::CUDA::default().build().error_on_failure()])
                    .map_err(|error| error.to_string())?;
                let session = builder.commit_from_file(path).map_err(ort_error)?;
                RvmSegmenter::new(session, fp16, true)
            })();
            match cuda_session {
                Ok(segmenter) => Ok((segmenter, "ONNX Runtime · CUDA".to_string())),
                Err(cuda_error) => {
                    let session = rvm_session_builder()
                        .and_then(|mut builder| builder.commit_from_file(path).map_err(ort_error))
                        .and_then(|session| RvmSegmenter::new(session, fp16, false))
                        .map_err(|cpu_error| format!(
                            "CUDA no pudo cargar el modelo ({cuda_error}); CPU también falló ({cpu_error})"
                        ))?;
                    Ok((
                        session,
                        "ONNX Runtime · CPU (CUDA no disponible)".to_string(),
                    ))
                }
            }
        } else {
            let session = rvm_session_builder()
                .and_then(|mut builder| builder.commit_from_file(path).map_err(ort_error))
                .map_err(|error| format!("No se pudo cargar el modelo ONNX: {error}"))?;
            Ok((
                RvmSegmenter::new(session, fp16, false)?,
                "ONNX Runtime · CPU".to_string(),
            ))
        }
    }

    fn new(session: Session, fp16: bool, cuda: bool) -> Result<Self, String> {
        fn state<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Default + Copy>(
            session: &Session,
            cuda: bool,
        ) -> Result<RecurrentTensors<T>, String> {
            if cuda {
                RecurrentTensors::new_cuda(session)
            } else {
                RecurrentTensors::new()
            }
        }
        let recurrent = if fp16 {
            RecurrentState::F16(state(&session, cuda)?)
        } else {
            RecurrentState::F32(state(&session, cuda)?)
        };
        Ok(Self {
            session,
            recurrent,
            input: None,
        })
    }

    /// Backend real: sólo la sesión CUDA conserva un binding; el respaldo CPU no.
    fn uses_cuda(&self) -> bool {
        match &self.recurrent {
            RecurrentState::F32(state) => state.cuda.is_some(),
            RecurrentState::F16(state) => state.cuda.is_some(),
        }
    }

    /// Ejecuta RVM sobre RGB planar y devuelve el alfa crudo del modelo con
    /// las dimensiones que entregó `pha`.
    fn infer(&mut self, source_f32: Vec<f32>, input: RvmInput) -> Result<AlphaMap, String> {
        match &mut self.recurrent {
            RecurrentState::F32(state) => {
                infer_rvm(&mut self.session, state, source_f32, input, |value| value)
            }
            RecurrentState::F16(state) => {
                let source = source_f32.into_iter().map(f16::from_f32).collect();
                infer_rvm(&mut self.session, state, source, input, |value| {
                    value.to_f32()
                })
            }
        }
    }
}

impl SegmentationEngine for RvmSegmenter {
    fn name(&self) -> &str {
        "RVM"
    }

    /// La política automática depende del backend real, no del solicitado.
    fn configure(
        &mut self,
        quality: SegmentationQuality,
        frame_width: u32,
        frame_height: u32,
    ) -> (InputSize, bool) {
        let input =
            RvmInputPolicy::from(quality).resolve(self.uses_cuda(), frame_width, frame_height);
        let changed = self.input != Some(input);
        // Los estados recurrentes dependen de la resolución interna.
        if changed && self.input.is_some() {
            self.reset();
        }
        self.input = Some(input);
        (input.into(), changed)
    }

    fn segment(&mut self, rgb_planar: Vec<f32>) -> Result<AlphaMap, MaskiError> {
        let input = self
            .input
            .ok_or_else(|| MaskiError::Processing("RVM sin configurar".into()))?;
        self.infer(rgb_planar, input)
            .map_err(MaskiError::Processing)
    }

    fn reset(&mut self) {
        match &mut self.recurrent {
            RecurrentState::F32(state) => state.reset(),
            RecurrentState::F16(state) => state.reset(),
        }
    }
}

fn infer_rvm<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Default + Copy>(
    session: &mut Session,
    state: &mut RecurrentTensors<T>,
    source: Vec<T>,
    input: RvmInput,
    to_f32: fn(T) -> f32,
) -> Result<AlphaMap, String> {
    let src = Tensor::from_array(([1, 3, input.height, input.width], source)).map_err(ort_error)?;
    let ratio = Tensor::from_array(([1], vec![input.downsample_ratio])).map_err(ort_error)?;
    let (alpha, next) = if let Some(cuda) = &mut state.cuda {
        cuda.infer(
            session,
            &src,
            &ratio,
            state.current.as_ref().unwrap_or(&state.initial),
            to_f32,
        )?
    } else {
        let recurrent = state.inputs();
        let outputs = session
            .run(ort::inputs! {
                "src" => src,
                "r1i" => &recurrent[0],
                "r2i" => &recurrent[1],
                "r3i" => &recurrent[2],
                "r4i" => &recurrent[3],
                "downsample_ratio" => ratio,
            })
            .map_err(ort_error)?;
        take_rvm_outputs(outputs, to_f32, AllocationDevice::CPU)?
    };
    // No se modifica el conjunto anterior hasta completar y validar todo.
    state.current = Some(next);
    Ok(alpha)
}

fn take_rvm_outputs<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Copy>(
    mut outputs: SessionOutputs<'_>,
    to_f32: fn(T) -> f32,
    recurrent_device: AllocationDevice,
) -> Result<(AlphaMap, [Tensor<T>; 4]), String> {
    let (shape, values) = outputs
        .get("pha")
        .ok_or_else(|| "RVM no entregó pha".to_string())?
        .try_extract_tensor::<T>()
        .map_err(ort_error)?;
    // El refinador devuelve pha al tamaño de src: no se supone el tamaño
    // anterior de la máscara, se toma de la salida.
    let (width, height) = match shape.as_ref() {
        [1, 1, height, width] if *height > 0 && *width > 0 => (*width as usize, *height as usize),
        other => return Err(format!("RVM entregó pha con forma inesperada {other:?}")),
    };
    let alpha = AlphaMap {
        values: values.iter().copied().map(to_f32).collect(),
        width,
        height,
    };
    let mut take = |name| {
        let tensor = outputs
            .remove(name)
            .ok_or_else(|| format!("RVM no entregó {name}"))?
            .downcast::<TensorValueType<T>>()
            .map_err(ort_error)?;
        if tensor.memory_info().allocation_device() != recurrent_device {
            return Err(format!("RVM entregó {name} en un dispositivo inesperado"));
        }
        Ok(tensor)
    };
    let next = [take("r1o")?, take("r2o")?, take("r3o")?, take("r4o")?];
    Ok((alpha, next))
}

struct InferencePreprocessor {
    input: InputSize,
    resizer: RgbaResizer,
    reduced_rgba: Vec<u8>,
}

impl InferencePreprocessor {
    fn new(input: InputSize) -> Self {
        Self {
            input,
            resizer: RgbaResizer::default(),
            reduced_rgba: vec![0; input.width * input.height * 4],
        }
    }

    /// Filtra al reducir al tamaño de `src` para evitar tomar píxeles
    /// aislados. El escalador y el destino RGBA pertenecen al hilo de inferencia.
    fn preprocess(&mut self, rgba: &[u8], width: u32, height: u32) -> Result<Vec<f32>, String> {
        self.resizer.resize_into(
            rgba,
            (width, height),
            &mut self.reduced_rgba,
            (self.input.width as u32, self.input.height as u32),
            FilterType::Bilinear,
        )?;
        let pixel_count = self.input.width * self.input.height;
        // ONNX todavía consume este Vec por frame; su reutilización pertenece
        // a los puntos posteriores de inferencia, no al escalado.
        let mut source_f32 = vec![0.0_f32; pixel_count * 3];
        for (target, pixel) in self.reduced_rgba.chunks_exact(4).enumerate() {
            source_f32[target] = pixel[0] as f32 / 255.0;
            source_f32[pixel_count + target] = pixel[1] as f32 / 255.0;
            source_f32[pixel_count * 2 + target] = pixel[2] as f32 / 255.0;
        }
        Ok(source_f32)
    }
}

fn ort_error(error: ort::Error) -> String {
    error.to_string()
}

fn process_alpha(alpha: AlphaMap, sensitivity: u8, softness: u8) -> Mask {
    let AlphaMap {
        values: alpha,
        width,
        height,
    } = alpha;
    // Los radios se calibraron en máscaras de 256 px de ancho; al recibir un
    // alfa refinado se escalan para cubrir la misma fracción del frame.
    let radius_scale = width as f32 / MASK_REFERENCE_WIDTH as f32;
    let sensitivity = sensitivity as f32 / 100.0;
    let softness = softness as f32 / 100.0;
    // 65 % es el punto neutral de la UI. Antes producía un umbral de 0,40 y
    // además expandía la silueta, por lo que respaldos de silla y halos suaves
    // acababan convertidos en primer plano completamente opaco.
    let threshold = 0.78 - sensitivity * 0.43;
    let transition_width = 0.04 + softness * 0.10;
    let feather_start = threshold - transition_width * 0.5;
    let mut adjusted: Vec<f32> = alpha
        .into_iter()
        .map(|value| {
            let transition = ((value - feather_start) / transition_width).clamp(0.0, 1.0);
            transition * transition * (3.0 - 2.0 * transition)
        })
        .collect();

    let delta = sensitivity - 0.65;
    let radius = (delta.abs() * 5.0 * radius_scale).round() as usize;
    adjusted = morph_mask(&adjusted, width, height, radius, delta > 0.0);
    if softness > 0.0 {
        let radius = (softness * 3.0 * radius_scale).ceil().max(1.0) as usize;
        let softened = box_blur_mask(&adjusted, width, height, radius);
        for (value, softened_value) in adjusted.iter_mut().zip(softened) {
            *value += (softened_value - *value) * softness;
        }
    }

    Mask {
        width: width as u32,
        height: height as u32,
        alpha: adjusted
            .into_iter()
            .map(|value| (value * 255.0).round() as u8)
            .collect(),
    }
}

#[derive(Default)]
struct TemporalMaskSmoother {
    previous_alpha: Vec<u8>,
    previous_size: Option<(u32, u32)>,
}

impl TemporalMaskSmoother {
    fn smooth(&mut self, mut mask: Mask, strength: u8) -> Mask {
        let size = (mask.width, mask.height);
        if self.previous_size != Some(size) || self.previous_alpha.len() != mask.alpha.len() {
            self.previous_alpha = mask.alpha.clone();
            self.previous_size = Some(size);
            return mask;
        }

        // Hasta 90 % de persistencia: incluso al máximo el filtro sigue
        // respondiendo a cambios reales y no congela la primera máscara.
        let history_weight = strength.min(100) as u16 * 230 / 100;
        let current_weight = 256 - history_weight;
        for (current, previous) in mask.alpha.iter_mut().zip(&mut self.previous_alpha) {
            let smoothed =
                (*previous as u16 * history_weight + *current as u16 * current_weight + 128) / 256;
            *current = smoothed as u8;
            *previous = smoothed as u8;
        }
        mask
    }

    fn clear(&mut self) {
        self.previous_alpha.clear();
        self.previous_size = None;
    }
}

/// Recorre `lanes` líneas de `length` muestras: la muestra `position` de la
/// línea `lane` está en `position * step + lane * lane_stride`. Las pasadas
/// avanzan por posición y recorren todas las líneas, así la vertical lee
/// filas contiguas en lugar de saltar por columnas.
#[derive(Clone, Copy)]
struct MaskLines {
    length: usize,
    lanes: usize,
    step: usize,
    lane_stride: usize,
}

impl MaskLines {
    fn horizontal(width: usize, height: usize) -> Self {
        Self {
            length: width,
            lanes: height,
            step: 1,
            lane_stride: width,
        }
    }

    fn vertical(width: usize, height: usize) -> Self {
        Self {
            length: height,
            lanes: width,
            step: width,
            lane_stride: 1,
        }
    }

    fn index(&self, position: usize, lane: usize) -> usize {
        position * self.step + lane * self.lane_stride
    }
}

fn morph_mask(
    source: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    expand: bool,
) -> Vec<f32> {
    if radius == 0 {
        return source.to_vec();
    }
    // Cada variante se monomorfiza: sin ramas ni llamadas indirectas por muestra.
    if expand {
        morph_passes(source, width, height, radius, f32::max)
    } else {
        morph_passes(source, width, height, radius, f32::min)
    }
}

fn morph_passes(
    source: &[f32],
    width: usize,
    height: usize,
    radius: usize,
    pick: impl Fn(f32, f32) -> f32 + Copy,
) -> Vec<f32> {
    let mut horizontal = vec![0.0; source.len()];
    let mut result = vec![0.0; source.len()];
    morph_lines(
        source,
        MaskLines::horizontal(width, height),
        radius,
        pick,
        &mut horizontal,
    );
    morph_lines(
        &horizontal,
        MaskLines::vertical(width, height),
        radius,
        pick,
        &mut result,
    );
    result
}

/// Máximo o mínimo de una ventana de `2 · radius + 1` con bordes replicados.
/// Van Herk/Gil-Werman lo resuelve en O(n) sin depender del radio: el
/// refinador entrega 6,25 veces más píxeles y radios 2,5 veces mayores.
fn morph_lines(
    source: &[f32],
    lines: MaskLines,
    radius: usize,
    pick: impl Fn(f32, f32) -> f32,
    output: &mut [f32],
) {
    let window = radius * 2 + 1;
    let padded = lines.length + radius * 2;
    let last = lines.length - 1;
    let lanes = lines.lanes;
    let sample = |position: usize, lane: usize| {
        source[lines.index(position.saturating_sub(radius).min(last), lane)]
    };
    // Extremos acumulados dentro de bloques de `window` muestras, desde el
    // inicio (prefix) y desde el final (suffix) de cada bloque. Cada fila de
    // estos buffers contiene la misma posición de todas las líneas.
    let mut prefix = vec![0.0; padded * lanes];
    let mut suffix = vec![0.0; padded * lanes];
    for position in 0..padded {
        let (done, rest) = prefix.split_at_mut(position * lanes);
        let current = &mut rest[..lanes];
        if position % window == 0 {
            for (lane, target) in current.iter_mut().enumerate() {
                *target = sample(position, lane);
            }
        } else {
            let previous = &done[(position - 1) * lanes..];
            for (lane, (target, previous)) in current.iter_mut().zip(previous).enumerate() {
                *target = pick(*previous, sample(position, lane));
            }
        }
    }
    for position in (0..padded).rev() {
        let (head, tail) = suffix.split_at_mut((position + 1) * lanes);
        let current = &mut head[position * lanes..];
        if position % window == window - 1 || position == padded - 1 {
            for (lane, target) in current.iter_mut().enumerate() {
                *target = sample(position, lane);
            }
        } else {
            for (lane, (target, next)) in current.iter_mut().zip(&tail[..lanes]).enumerate() {
                *target = pick(*next, sample(position, lane));
            }
        }
    }
    // La ventana [p, p + window - 1] abarca como mucho dos bloques.
    for position in 0..lines.length {
        let starts = &suffix[position * lanes..][..lanes];
        let ends = &prefix[(position + window - 1) * lanes..][..lanes];
        for (lane, (start, end)) in starts.iter().zip(ends).enumerate() {
            output[lines.index(position, lane)] = pick(*start, *end);
        }
    }
}

fn box_blur_mask(source: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let mut horizontal = vec![0.0; source.len()];
    let mut result = vec![0.0; source.len()];
    box_blur_lines(
        source,
        MaskLines::horizontal(width, height),
        radius,
        &mut horizontal,
    );
    box_blur_lines(
        &horizontal,
        MaskLines::vertical(width, height),
        radius,
        &mut result,
    );
    result
}

/// Media de una ventana de `2 · radius + 1` con bordes replicados, mediante
/// una suma deslizante por línea: O(n) sin depender del radio.
fn box_blur_lines(source: &[f32], lines: MaskLines, radius: usize, output: &mut [f32]) {
    let divisor = (radius * 2 + 1) as f32;
    let last = lines.length - 1;
    let mut sums = vec![0.0_f32; lines.lanes];
    for offset in 0..=radius * 2 {
        let position = offset.saturating_sub(radius).min(last);
        for (lane, sum) in sums.iter_mut().enumerate() {
            *sum += source[lines.index(position, lane)];
        }
    }
    for position in 0..lines.length {
        let entering = (position + radius + 1).min(last);
        let leaving = position.saturating_sub(radius);
        for (lane, sum) in sums.iter_mut().enumerate() {
            output[lines.index(position, lane)] = *sum / divisor;
            *sum += source[lines.index(entering, lane)] - source[lines.index(leaving, lane)];
        }
    }
}

enum InferenceCommand {
    Swap(LoadedModel),
}

pub struct PipelineHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    command_tx: mpsc::Sender<InferenceCommand>,
    #[cfg_attr(not(test), allow(dead_code))]
    report: Arc<PipelineReport>,
}

/// Estado interno del pipeline para las pruebas de hardware. Los FPS
/// publicados no esperan a la inferencia: el contador mide cuántas máscaras
/// nuevas llegan realmente al compositor.
#[cfg_attr(not(test), allow(dead_code))]
struct PipelineReport {
    published_masks: AtomicU64,
    rvm_width: AtomicUsize,
    /// Valor actual del control `brightness`; `i64::MIN` si Maski no lo controla.
    camera_brightness: AtomicI64,
    /// Última luminancia media de la persona (bits de `f64`; NaN sin medida).
    person_luma: AtomicU64,
}

impl Default for PipelineReport {
    fn default() -> Self {
        Self {
            published_masks: AtomicU64::new(0),
            rvm_width: AtomicUsize::new(0),
            camera_brightness: AtomicI64::new(i64::MIN),
            person_luma: AtomicU64::new(f64::NAN.to_bits()),
        }
    }
}

impl PipelineHandle {
    pub fn swap_model(&self, model: LoadedModel) -> Result<(), String> {
        self.command_tx
            .send(InferenceCommand::Swap(model))
            .map_err(|_| "El pipeline dejó de aceptar modelos".to_string())
    }

    #[cfg(test)]
    fn published_masks(&self) -> u64 {
        self.report.published_masks.load(Ordering::Acquire)
    }

    #[cfg(test)]
    fn rvm_width(&self) -> usize {
        self.report.rvm_width.load(Ordering::Acquire)
    }

    #[cfg(test)]
    fn camera_brightness(&self) -> Option<i64> {
        Some(self.report.camera_brightness.load(Ordering::Acquire))
            .filter(|value| *value != i64::MIN)
    }

    #[cfg(test)]
    fn person_luma(&self) -> Option<f64> {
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

impl Drop for PipelineHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub struct PipelineConfig {
    pub camera_path: String,
    pub virtual_camera_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub model: LoadedModel,
    pub settings: Arc<RwLock<NativeEffectSettings>>,
    pub engine: Arc<Mutex<EngineStatus>>,
    pub preview_enabled: Arc<AtomicBool>,
    pub standby: Arc<AtomicBool>,
    pub app: Option<AppHandle>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewFramePayload {
    data_url: String,
    width: u32,
    height: u32,
}

pub fn start(config: PipelineConfig) -> Result<PipelineHandle, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let (startup_tx, startup_rx) = mpsc::sync_channel(1);
    let (command_tx, command_rx) = mpsc::channel();
    let report = Arc::new(PipelineReport::default());
    let thread_report = Arc::clone(&report);
    let join = thread::Builder::new()
        .name("maski-pipeline".into())
        .spawn(move || {
            let result = run_pipeline(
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
        Ok(Ok(())) => Ok(PipelineHandle {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models;

    const INFERENCE_WIDTH: usize = RvmInput::BASE.width;
    const INFERENCE_HEIGHT: usize = RvmInput::BASE.height;
    const RVM_INPUTS: [RvmInput; 2] = [RvmInput::BASE, RvmInput::REFINED];

    fn raw_alpha(value: f32, width: usize, height: usize) -> AlphaMap {
        AlphaMap {
            values: vec![value; width * height],
            width,
            height,
        }
    }

    #[test]
    fn inference_preprocess_filters_high_frequency_detail_before_reducing() {
        for input in RVM_INPUTS {
            let (width, height) = (input.width, input.height);
            let mut preprocessor = InferencePreprocessor::new(input.into());
            let pixel_count = width * height;
            let mut results = Vec::new();
            for phase in 0..2 {
                let source = RgbaImage::from_fn(1280, 720, |x, y| {
                    let bright = (x + y + phase) % 2 == 0;
                    image::Rgba(if bright {
                        [255, 0, 180, 0]
                    } else {
                        [0, 255, 60, 255]
                    })
                });
                let tensor = preprocessor.preprocess(source.as_raw(), 1280, 720).unwrap();
                assert_eq!(tensor.len(), pixel_count * 3);
                for y in 2..height - 2 {
                    for x in 2..width - 2 {
                        let pixel = y * width + x;
                        for (channel, mean) in [127.5, 127.5, 120.0].into_iter().enumerate() {
                            assert!(
                                (tensor[channel * pixel_count + pixel] * 255.0 - mean).abs() <= 2.0
                            );
                        }
                    }
                }
                results.push(tensor);
            }
            // Un desplazamiento de un píxel invierte este patrón: con vecino más
            // cercano alternaría extremos; el filtrado conserva el valor medio.
            for y in 2..height - 2 {
                for x in 2..width - 2 {
                    let pixel = y * width + x;
                    for channel in 0..3 {
                        let index = channel * pixel_count + pixel;
                        assert!((results[0][index] - results[1][index]).abs() <= 2.0 / 255.0);
                    }
                }
            }
        }
    }

    #[test]
    fn inference_preprocess_keeps_planar_rgb_and_reuses_scratch_after_errors() {
        for input in RVM_INPUTS {
            let mut preprocessor = InferencePreprocessor::new(input.into());
            let pixel_count = input.width * input.height;
            let pointer = preprocessor.reduced_rgba.as_ptr();
            for (width, height, color) in [
                (640, 480, [10, 130, 240, 0]),
                (256, 144, [220, 70, 40, 255]),
                (1280, 720, [90, 5, 160, 0]),
            ] {
                assert!(preprocessor.preprocess(&[0; 3], 1, 1).is_err());
                assert!(preprocessor.preprocess(&[], 0, 0).is_err());
                let source = Arc::new(color.repeat(width as usize * height as usize));
                let retained = Arc::clone(&source);
                let tensor = preprocessor.preprocess(&source, width, height).unwrap();
                assert_eq!(tensor.len(), pixel_count * 3);
                for (plane, expected) in tensor.chunks_exact(pixel_count).zip(&color[..3]) {
                    assert!(
                        plane
                            .iter()
                            .all(|value| (*value - *expected as f32 / 255.0).abs() < 1e-6)
                    );
                }
                assert_eq!(preprocessor.reduced_rgba.as_ptr(), pointer);
                assert_eq!(
                    retained.as_slice(),
                    color.repeat(width as usize * height as usize)
                );
            }
        }
    }

    #[test]
    fn preview_preserves_dimensions_and_updates_reused_buffers() {
        let mut encoder = PreviewEncoder::default();
        for (width, height) in [(1280, 720), (320, 241), (801, 603)] {
            for color in [[200, 30, 70, 255], [20, 180, 40, 0]] {
                let source = color.repeat(width as usize * height as usize);
                let payload = encoder.encode(&source, width, height).unwrap();
                assert_eq!((payload.width, payload.height), (width, height));
                let jpeg = BASE64
                    .decode(
                        payload
                            .data_url
                            .strip_prefix("data:image/jpeg;base64,")
                            .unwrap(),
                    )
                    .unwrap();
                let decoded = image::load_from_memory(&jpeg).unwrap().to_rgb8();
                let target_width = width.min(640);
                assert_eq!(
                    decoded.dimensions(),
                    (
                        target_width,
                        (height as u64 * target_width as u64 / width as u64).max(1) as u32
                    )
                );
                for pixel in decoded.pixels() {
                    for (actual, expected) in pixel.0.iter().zip(&color[..3]) {
                        assert!(actual.abs_diff(*expected) <= 3);
                    }
                }
            }
        }
        assert!(encoder.encode(&[0; 3], 1, 1).is_err());
        assert!(encoder.encode(&[], 0, 1).is_err());
    }

    #[test]
    fn blur_reuses_pixels_and_refreshes_at_existing_cadence() {
        let mut compositor = Compositor::new(128, 72);
        let mut settings = NativeEffectSettings::default();
        let red = [200, 0, 0, 255].repeat(128 * 72);
        let blue = [0, 0, 200, 255].repeat(128 * 72);
        let background = compositor.background(&red, &settings);
        let pointer = background.pixels.as_ptr();
        assert_eq!(&background.pixels[..4], &[200, 0, 0, 255]);
        drop(background);
        let background = compositor.background(&blue, &settings);
        assert_eq!(&background.pixels[..4], &[200, 0, 0, 255]);
        drop(background);
        let background = compositor.background(&blue, &settings);
        assert_eq!(background.pixels.as_ptr(), pointer);
        assert_eq!(&background.pixels[..4], &[0, 0, 200, 255]);
        drop(background);
        settings.blur_strength = 10;
        let background = compositor.background(&red, &settings);
        assert_eq!((background.width, background.height), (51, 29));
        assert_eq!(&background.pixels[..4], &[200, 0, 0, 255]);
    }

    #[test]
    fn background_image_cache_tracks_source_and_crops_proportionally() {
        let mut compositor = Compositor::new(4, 2);
        let first = Arc::new(RgbaImage::from_fn(4, 4, |_, y| {
            image::Rgba([0, if y == 1 || y == 2 { 200 } else { 0 }, 0, 0])
        }));
        let mut settings = NativeEffectSettings {
            background: BackgroundSource::Image(Arc::clone(&first)),
            ..NativeEffectSettings::default()
        };
        let background = compositor.background(&[0; 32], &settings);
        assert_eq!(background.pixels.as_slice(), [0, 200, 0, 0].repeat(8));
        let again = compositor.background(&[0; 32], &settings);
        assert!(Arc::ptr_eq(&background.pixels, &again.pixels));
        settings.background = BackgroundSource::Image(Arc::new(RgbaImage::from_pixel(
            1,
            2,
            image::Rgba([90, 20, 10, 255]),
        )));
        let changed = compositor.background(&[0; 32], &settings);
        assert_eq!(changed.pixels.as_slice(), [90, 20, 10, 255].repeat(8));
        assert_eq!(background.pixels.as_slice(), again.pixels.as_slice());
    }

    // Oráculo con las copias anteriores, independiente de infer_rvm.
    fn copied_recurrent_infer<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Copy>(
        session: &mut Session,
        recurrent: &mut Vec<(Vec<i64>, Vec<T>)>,
        source: Vec<T>,
        input: RvmInput,
        to_f32: fn(T) -> f32,
    ) -> Vec<f32> {
        let mut inputs = vec![(
            "src".to_string(),
            Tensor::from_array(([1, 3, input.height, input.width], source))
                .unwrap()
                .into_dyn(),
        )];
        for (index, (shape, data)) in recurrent.iter().enumerate() {
            inputs.push((
                format!("r{}i", index + 1),
                Tensor::from_array((shape.clone(), data.clone()))
                    .unwrap()
                    .into_dyn(),
            ));
        }
        inputs.push((
            "downsample_ratio".into(),
            Tensor::from_array(([1], vec![input.downsample_ratio]))
                .unwrap()
                .into_dyn(),
        ));
        let outputs = session.run(inputs).unwrap();
        let alpha = outputs["pha"]
            .try_extract_tensor::<T>()
            .unwrap()
            .1
            .iter()
            .copied()
            .map(to_f32)
            .collect();
        *recurrent = (1..=4)
            .map(|index| {
                let (shape, data) = outputs[format!("r{index}o")]
                    .try_extract_tensor::<T>()
                    .unwrap();
                (shape.to_vec(), data.to_vec())
            })
            .collect();
        alpha
    }

    // try_upgrade comparte el OrtValue propietario, sin copiarlo. Las
    // lecturas de prueba transfieren explícitamente a CPU mediante to().
    fn recurrent_views<T: PrimitiveTensorElementType + std::fmt::Debug + 'static>(
        segmenter: &RvmSegmenter,
    ) -> Vec<Tensor<T>> {
        let tensors: Vec<_> = match &segmenter.recurrent {
            RecurrentState::F32(state) => state
                .inputs()
                .iter()
                .map(|tensor| tensor.view().try_upgrade().unwrap().into_dyn())
                .collect(),
            RecurrentState::F16(state) => state
                .inputs()
                .iter()
                .map(|tensor| tensor.view().try_upgrade().unwrap().into_dyn())
                .collect(),
        };
        tensors
            .into_iter()
            .map(|tensor| tensor.downcast::<TensorValueType<T>>().unwrap())
            .collect()
    }

    fn tensor_snapshot<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Copy>(
        tensor: &Tensor<T>,
    ) -> (Vec<i64>, Vec<T>, *const std::ffi::c_void) {
        let cpu = tensor.to(AllocationDevice::CPU, 0).unwrap();
        let (shape, data) = cpu.try_extract_tensor::<T>().unwrap();
        (shape.to_vec(), data.to_vec(), tensor.data_ptr())
    }

    fn assert_bound_run_error(segmenter: &mut RvmSegmenter) {
        fn check<T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Default + Copy>(
            session: &mut Session,
            state: &mut RecurrentTensors<T>,
        ) {
            let src = Tensor::from_array((
                [1, 3, INFERENCE_HEIGHT, INFERENCE_WIDTH],
                vec![T::default(); 3 * INFERENCE_HEIGHT * INFERENCE_WIDTH],
            ))
            .unwrap();
            // Tipo correcto, rank incorrecto: falla RunWithBinding después
            // de enlazar entradas/salidas y sincronizar los inputs.
            let ratio = Tensor::from_array(([1, 1], vec![1.0_f32])).unwrap();
            let cuda = state.cuda.as_mut().unwrap();
            assert!(
                cuda.infer(
                    session,
                    &src,
                    &ratio,
                    state.current.as_ref().unwrap(),
                    |_| 0.0,
                )
                .is_err()
            );
            // La limpieza se observa desde ORT, no sólo desde el contenedor
            // Rust: sin inputs ni outputs el binding no puede ejecutar RVM.
            assert!(session.run_binding(&cuda.binding).is_err());
        }
        match &mut segmenter.recurrent {
            RecurrentState::F32(state) => check(&mut segmenter.session, state),
            RecurrentState::F16(state) => check(&mut segmenter.session, state),
        }
    }

    fn checks_recurrent_lifecycle<
        T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Default + Copy + PartialEq,
    >(
        model_id: &str,
        cuda: bool,
        input: RvmInput,
        from_f32: fn(f32) -> T,
        to_f32: fn(T) -> f32,
    ) {
        let path = models::model_path(model_id).unwrap();
        let descriptor = models::descriptor(model_id).unwrap();
        let (mut loaded, backend) = RvmSegmenter::load(&descriptor, &path, cuda).unwrap();
        let (mut reference, reference_backend) =
            RvmSegmenter::load(&descriptor, &path, cuda).unwrap();
        if cuda {
            assert!(backend.ends_with("CUDA"));
            assert!(reference_backend.ends_with("CUDA"));
        }
        // La política automática depende del backend real, no del solicitado.
        assert_eq!(loaded.uses_cuda(), cuda);
        let initial = recurrent_views::<T>(&loaded);
        let device = if cuda {
            AllocationDevice::CUDA
        } else {
            AllocationDevice::CPU
        };
        for tensor in &initial {
            assert_eq!(tensor.memory_info().allocation_device(), device);
            let (shape, data, _) = tensor_snapshot(tensor);
            assert_eq!(shape, [1, 1, 1, 1]);
            assert_eq!(data, [T::default()]);
            if cuda {
                assert!(!tensor.memory_info().is_cpu_accessible());
                assert!(tensor.try_extract_tensor::<T>().is_err());
            }
        }
        let mut copied = (0..4)
            .map(|_| (vec![1, 1, 1, 1], vec![T::default()]))
            .collect();
        let first_source: Vec<f32> = (0..input.width * input.height * 3)
            .map(|index| (index % 251) as f32 / 250.0)
            .collect();
        let mut first_alpha = Vec::new();
        let mut retained_first = Vec::new();
        let mut first_snapshots = Vec::new();
        for frame in 0..3 {
            let source: Vec<_> = first_source
                .iter()
                .map(|value| (value + frame as f32 * 0.07).min(1.0))
                .collect();
            let expected = copied_recurrent_infer(
                &mut reference.session,
                &mut copied,
                source.iter().copied().map(from_f32).collect(),
                input,
                to_f32,
            );
            let alpha = loaded.infer(source, input).unwrap();
            // Con ratio < 1 el refinador devuelve pha al tamaño de src.
            assert_eq!((alpha.width, alpha.height), (input.width, input.height));
            let alpha = alpha.values;
            assert_eq!(alpha.len(), input.width * input.height);
            assert!(alpha.iter().all(|value| value.is_finite()));
            assert!(
                alpha
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() <= 1e-5)
            );
            if frame == 0 {
                first_alpha = alpha;
                retained_first = recurrent_views::<T>(&loaded);
                first_snapshots = retained_first
                    .iter()
                    .map(tensor_snapshot)
                    .collect::<Vec<_>>();
            }
            for tensor in recurrent_views::<T>(&loaded) {
                assert_eq!(tensor.memory_info().allocation_device(), device);
            }
            // Ningún run posterior debe escribir sobre un output retenido:
            // detecta el alias accidental de BindOutputToDevice entre frames.
            for (tensor, snapshot) in retained_first.iter().zip(&first_snapshots) {
                assert_eq!(&tensor_snapshot(tensor), snapshot);
            }
        }
        // Un error de entrada no avanza ni pierde los estados anteriores.
        let before_error = recurrent_views::<T>(&loaded);
        let before_snapshots: Vec<_> = before_error.iter().map(tensor_snapshot).collect();
        assert!(loaded.infer(vec![0.0; 1], input).is_err());
        if cuda {
            assert_bound_run_error(&mut loaded);
        }
        for (tensor, snapshot) in recurrent_views::<T>(&loaded).iter().zip(&before_snapshots) {
            assert_eq!(&tensor_snapshot(tensor), snapshot);
        }
        let expected = copied_recurrent_infer(
            &mut reference.session,
            &mut copied,
            first_source.iter().copied().map(from_f32).collect(),
            input,
            to_f32,
        );
        let actual = loaded.infer(first_source.clone(), input).unwrap();
        assert!(
            actual
                .values
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() <= 1e-5)
        );
        loaded.reset();
        for (tensor, zero) in recurrent_views::<T>(&loaded).iter().zip(&initial) {
            assert_eq!(tensor.data_ptr(), zero.data_ptr());
            assert_eq!(tensor_snapshot(tensor).1, [T::default()]);
        }
        let reset_alpha = loaded.infer(first_source, input).unwrap();
        assert!(
            reset_alpha
                .values
                .iter()
                .zip(first_alpha)
                .all(|(a, b)| (a - b).abs() <= 1e-5)
        );

        // Los outputs propietarios mantienen viva su sesión aun al soltar el motor.
        let retained = recurrent_views::<T>(&loaded);
        let snapshots: Vec<_> = retained.iter().map(tensor_snapshot).collect();
        drop(loaded);
        for (tensor, snapshot) in retained.iter().zip(snapshots) {
            assert_eq!(tensor.memory_info().allocation_device(), device);
            assert_eq!(tensor_snapshot(tensor), snapshot);
        }
    }

    #[test]
    #[ignore = "requiere los pesos FP32 y CUDA, cuBLAS y cuDNN"]
    fn fp32_cuda_preserves_recurrent_outputs_and_reset() {
        for input in RVM_INPUTS {
            checks_recurrent_lifecycle(
                "rvm-mobilenetv3-fp32",
                true,
                input,
                |value| value,
                |value| value,
            );
        }
    }

    #[test]
    fn loads_available_rvm_and_segments_a_frame() {
        if models::model_path("rvm-mobilenetv3-fp32").is_err() {
            return;
        }
        for input in RVM_INPUTS {
            checks_recurrent_lifecycle(
                "rvm-mobilenetv3-fp32",
                false,
                input,
                |value| value,
                |value| value,
            );
        }
    }

    #[test]
    #[ignore = "requiere los pesos FP16 y CUDA, cuBLAS y cuDNN"]
    fn fp16_cuda_preserves_recurrent_outputs_and_reset() {
        for input in RVM_INPUTS {
            checks_recurrent_lifecycle(
                "rvm-mobilenetv3-fp16",
                true,
                input,
                f16::from_f32,
                |value| value.to_f32(),
            );
        }
    }

    #[test]
    fn recurrent_zero_tensors_keep_their_storage_when_reset() {
        fn check<
            T: PrimitiveTensorElementType + std::fmt::Debug + 'static + Default + Copy + PartialEq,
        >() {
            let mut state = RecurrentTensors::<T>::new().unwrap();
            let pointers = state
                .initial
                .each_ref()
                .map(|tensor| tensor.try_extract_tensor::<T>().unwrap().1.as_ptr());
            let make = || Tensor::from_array(([1, 2, 1, 1], vec![T::default(); 2])).unwrap();
            state.current = Some([make(), make(), make(), make()]);
            state.reset();
            for (tensor, pointer) in state.inputs().iter().zip(pointers) {
                let (shape, data) = tensor.try_extract_tensor::<T>().unwrap();
                assert_eq!(shape.as_ref(), &[1, 1, 1, 1]);
                assert_eq!(data, &[T::default()]);
                assert_eq!(data.as_ptr(), pointer);
            }
        }
        check::<f32>();
        check::<f16>();
    }

    #[test]
    fn calculates_latency_percentiles_with_nearest_rank() {
        let mut window = LatencyWindow::new(4);
        for milliseconds in [10, 20, 30, 40] {
            window.record(Duration::from_millis(milliseconds));
        }
        assert_eq!(window.percentiles_ms(), Some((20.0, 40.0)));

        window.record(Duration::from_millis(50));
        assert_eq!(window.percentiles_ms(), Some((30.0, 50.0)));
    }

    #[test]
    fn stage_metrics_report_only_recorded_stages() {
        let mut metrics = StageMetrics::new();
        metrics.record(Stage::Compose, Duration::from_millis(8));
        metrics.record(Stage::Inference, Duration::from_millis(12));

        let summary = metrics.summary();
        assert_eq!(
            summary.compose,
            Some(LatencySummary {
                p50_ms: 8.0,
                p95_ms: 8.0
            })
        );
        assert!(summary.inference.is_some());
        assert_eq!(summary.capture, None);

        metrics.clear(&MODEL_STAGES);
        let summary = metrics.summary();
        assert_eq!(summary.inference, None);
        assert!(summary.compose.is_some());

        metrics.clear_all();
        assert_eq!(metrics.summary(), StageLatencies::default());
    }

    #[test]
    fn consumer_detection_is_debounced_in_both_directions() {
        let mut tracker = ConsumerTracker::default();
        assert_eq!(tracker.observe(true), None);
        assert_eq!(tracker.observe(false), None);
        assert_eq!(tracker.observe(true), None);
        assert_eq!(tracker.observe(true), Some(true));
        assert_eq!(tracker.observe(false), None);
        assert_eq!(tracker.observe(false), Some(false));
    }

    #[test]
    fn neutral_sensitivity_rejects_weak_false_positives() {
        let weak = process_alpha(raw_alpha(0.45, INFERENCE_WIDTH, INFERENCE_HEIGHT), 65, 0);
        let strong = process_alpha(raw_alpha(0.85, INFERENCE_WIDTH, INFERENCE_HEIGHT), 65, 0);
        assert!(weak.alpha.iter().all(|value| *value == 0));
        assert!(strong.alpha.iter().all(|value| *value == 255));
    }

    #[test]
    fn maximum_sensitivity_can_recover_weak_details() {
        let mask = process_alpha(raw_alpha(0.45, INFERENCE_WIDTH, INFERENCE_HEIGHT), 100, 0);
        assert!(mask.alpha.iter().all(|value| *value == 255));
    }

    // Implementación anterior, O(n·r): oráculo de las pasadas deslizantes.
    fn naive_morph_mask(
        source: &[f32],
        width: usize,
        height: usize,
        radius: usize,
        expand: bool,
    ) -> Vec<f32> {
        if radius == 0 {
            return source.to_vec();
        }
        let mut horizontal = vec![0.0; source.len()];
        let mut result = vec![0.0; source.len()];
        for y in 0..height {
            for x in 0..width {
                let mut selected: f32 = if expand { 0.0 } else { 1.0 };
                for offset in 0..=radius * 2 {
                    let sample_x = (x + offset).saturating_sub(radius).min(width - 1);
                    selected = if expand {
                        selected.max(source[y * width + sample_x])
                    } else {
                        selected.min(source[y * width + sample_x])
                    };
                }
                horizontal[y * width + x] = selected;
            }
        }
        for y in 0..height {
            for x in 0..width {
                let mut selected: f32 = if expand { 0.0 } else { 1.0 };
                for offset in 0..=radius * 2 {
                    let sample_y = (y + offset).saturating_sub(radius).min(height - 1);
                    selected = if expand {
                        selected.max(horizontal[sample_y * width + x])
                    } else {
                        selected.min(horizontal[sample_y * width + x])
                    };
                }
                result[y * width + x] = selected;
            }
        }
        result
    }

    fn naive_box_blur_mask(source: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
        let mut horizontal = vec![0.0; source.len()];
        let mut result = vec![0.0; source.len()];
        let divisor = (radius * 2 + 1) as f32;
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for offset in 0..=radius * 2 {
                    let sample_x = (x + offset).saturating_sub(radius).min(width - 1);
                    sum += source[y * width + sample_x];
                }
                horizontal[y * width + x] = sum / divisor;
            }
        }
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0.0;
                for offset in 0..=radius * 2 {
                    let sample_y = (y + offset).saturating_sub(radius).min(height - 1);
                    sum += horizontal[sample_y * width + x];
                }
                result[y * width + x] = sum / divisor;
            }
        }
        result
    }

    #[test]
    fn sliding_mask_filters_match_the_previous_implementation() {
        let mut seed = 0x2545_f491_u32;
        for (width, height) in [
            (1, 1),
            (1, 7),
            (9, 1),
            (5, 3),
            (37, 21),
            (256, 144),
            (640, 360),
        ] {
            let source: Vec<f32> = (0..width * height)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed % 1001) as f32 / 1000.0
                })
                .collect();
            for radius in [0, 1, 2, 4, 5, 8, 40] {
                for expand in [false, true] {
                    // Máximo y mínimo son exactos: el resultado no cambia.
                    assert_eq!(
                        morph_mask(&source, width, height, radius, expand),
                        naive_morph_mask(&source, width, height, radius, expand)
                    );
                }
                if radius > 0 {
                    let fast = box_blur_mask(&source, width, height, radius);
                    let naive = naive_box_blur_mask(&source, width, height, radius);
                    assert!(
                        fast.iter()
                            .zip(&naive)
                            .all(|(fast, naive)| (fast - naive).abs() <= 1e-5)
                    );
                }
            }
        }
    }

    #[test]
    fn automatic_policy_refines_only_on_cuda_with_enough_capture() {
        assert_eq!(
            RvmInputPolicy::from(SegmentationQuality::Auto),
            RvmInputPolicy::Automatic
        );
        assert_eq!(
            RvmInputPolicy::from(SegmentationQuality::Performance),
            RvmInputPolicy::Fixed(RvmInput::BASE)
        );
        assert_eq!(
            RvmInputPolicy::from(SegmentationQuality::Detail),
            RvmInputPolicy::Fixed(RvmInput::REFINED)
        );
        let policy = RvmInputPolicy::Automatic;
        assert_eq!(policy.resolve(true, 1280, 720), RvmInput::REFINED);
        assert_eq!(policy.resolve(true, 640, 360), RvmInput::REFINED);
        assert_eq!(policy.resolve(true, 640, 480), RvmInput::REFINED);
        // Ampliar una captura menor no añade detalle.
        for (width, height) in [(320, 240), (639, 360), (640, 359), (424, 240)] {
            assert_eq!(policy.resolve(true, width, height), RvmInput::BASE);
        }
        // En CPU el margen del hilo de inferencia es insuficiente.
        assert_eq!(policy.resolve(false, 1920, 1080), RvmInput::BASE);
        for cuda in [false, true] {
            assert_eq!(
                RvmInputPolicy::Fixed(RvmInput::REFINED).resolve(cuda, 320, 240),
                RvmInput::REFINED
            );
            assert_eq!(
                RvmInputPolicy::Fixed(RvmInput::BASE).resolve(cuda, 1280, 720),
                RvmInput::BASE
            );
        }
    }

    #[test]
    fn refined_alpha_keeps_its_size_and_scales_edge_radii() {
        // Borde vertical en la mitad: la máxima sensibilidad expande la persona
        // con un radio proporcional al ancho, no en píxeles fijos de 256×144.
        let edge_fraction = |input: RvmInput| {
            let (width, height) = (input.width, input.height);
            let mut alpha = raw_alpha(0.1, width, height);
            for row in alpha.values.chunks_exact_mut(width) {
                row[..width / 2].fill(0.9);
            }
            let mask = process_alpha(alpha, 100, 0);
            assert_eq!((mask.width as usize, mask.height as usize), (width, height));
            assert_eq!(mask.alpha.len(), width * height);
            let row = &mask.alpha[height / 2 * width..][..width];
            let opaque = row.iter().take_while(|value| **value == 255).count();
            assert!(row[opaque..].iter().all(|value| *value == 0));
            opaque as f32 / width as f32
        };
        let base = edge_fraction(RvmInput::BASE);
        let refined = edge_fraction(RvmInput::REFINED);
        assert!(base > 0.5 && refined > 0.5);
        assert!((base - refined).abs() <= 1.0 / RvmInput::BASE.width as f32);

        // El feather también cubre una fracción similar del frame.
        let transition_fraction = |input: RvmInput| {
            let (width, height) = (input.width, input.height);
            let mut alpha = raw_alpha(0.0, width, height);
            for row in alpha.values.chunks_exact_mut(width) {
                row[..width / 2].fill(1.0);
            }
            let mask = process_alpha(alpha, 65, 100);
            let row = &mask.alpha[height / 2 * width..][..width];
            row.iter()
                .filter(|value| **value != 0 && **value != 255)
                .count() as f32
                / width as f32
        };
        let base = transition_fraction(RvmInput::BASE);
        let refined = transition_fraction(RvmInput::REFINED);
        assert!(base > 0.0 && refined > 0.0);
        assert!((base - refined).abs() <= 2.0 / RvmInput::BASE.width as f32);
    }

    #[test]
    fn person_luma_weights_the_mask_and_falls_back_to_the_frame() {
        // Persona clara a la izquierda, fondo oscuro a la derecha.
        let (width, height) = (10, 4);
        let mut rgba = Vec::new();
        for _ in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(if x < 5 {
                    &[200, 200, 200, 255]
                } else {
                    &[20, 20, 20, 255]
                });
            }
        }
        let mask = |person_columns: usize| Mask {
            width: width as u32,
            height: height as u32,
            alpha: (0..width * height)
                .map(|index| {
                    if index % width < person_columns {
                        255
                    } else {
                        0
                    }
                })
                .collect(),
        };
        let luma = person_luma(&rgba, &mask(5)).unwrap();
        assert!((luma - 200.0).abs() < 1e-9);
        // El alfa intermedio pondera: 200 con peso 255 y 20 con peso 85.
        let mut partial = mask(5);
        partial
            .alpha
            .iter_mut()
            .filter(|alpha| **alpha == 0)
            .for_each(|alpha| *alpha = 85);
        let luma = person_luma(&rgba, &partial).unwrap();
        assert!((luma - (200.0 * 255.0 + 20.0 * 85.0) / (255.0 + 85.0)).abs() < 1e-9);
        // Sin persona se mide el frame completo.
        let luma = person_luma(&rgba, &mask(0)).unwrap();
        assert!((luma - 110.0).abs() < 1e-9);
        // BT.601: el verde pesa más que el azul.
        let green = person_luma(&[0, 255, 0, 255], &Mask::opaque(1, 1)).unwrap();
        let blue = person_luma(&[0, 0, 255, 255], &Mask::opaque(1, 1)).unwrap();
        assert!((green - 149.685).abs() < 1e-9 && (blue - 29.07).abs() < 1e-9);
        // Tamaños distintos o frame vacío no se miden.
        assert_eq!(person_luma(&rgba[..36], &mask(5)), None);
        assert_eq!(person_luma(&[], &Mask::opaque(0, 0)), None);
        let mut meter = LumaMeter::default();
        assert_eq!(meter.take_average(), None);
        meter.sum = 300.0;
        meter.count = 3;
        assert_eq!(meter.take_average(), Some(100.0));
        assert_eq!(meter.take_average(), None);
    }

    #[test]
    fn compositor_samples_masks_of_any_size_over_the_whole_frame() {
        let (width, height) = (64, 36);
        let frame = [250, 250, 250, 255].repeat(width * height);
        let settings = NativeEffectSettings {
            background: BackgroundSource::Color([0, 0, 0]),
            ..NativeEffectSettings::default()
        };
        let left_half = |input: RvmInput| {
            let mut alpha = vec![0; input.width * input.height];
            for row in alpha.chunks_exact_mut(input.width) {
                row[..input.width / 2].fill(255);
            }
            Mask {
                width: input.width as u32,
                height: input.height as u32,
                alpha,
            }
        };
        let base = left_half(RvmInput::BASE);
        let refined = left_half(RvmInput::REFINED);
        let mut compositor = Compositor::new(width as u32, height as u32);
        // Mapas fijos de 256 px muestrearían sólo la esquina izquierda de una
        // máscara de 640 px y dejarían la persona en todo el frame.
        for mask in [
            Some(&base),
            Some(&refined),
            None,
            Some(&refined),
            Some(&base),
        ] {
            let output = compositor.compose(&frame, mask, &settings);
            for y in 0..height {
                for x in [0, width / 4, width * 3 / 4, width - 1] {
                    let person = mask.is_some() && x < width / 2;
                    let expected = if person {
                        [250, 250, 250, 255]
                    } else {
                        [0, 0, 0, 255]
                    };
                    assert_eq!(output[(y * width + x) * 4..][..4], expected);
                }
            }
        }
    }

    #[test]
    fn temporal_smoothing_restarts_when_mask_size_changes() {
        let mut smoother = TemporalMaskSmoother::default();
        smoother.smooth(Mask::opaque(2, 1), 100);
        let resized = smoother.smooth(
            Mask {
                width: 1,
                height: 2,
                alpha: vec![0, 0],
            },
            100,
        );
        assert_eq!(resized.alpha, vec![0, 0]);
        let next = smoother.smooth(Mask::opaque(1, 2), 100);
        assert_eq!(next.alpha, vec![26, 26]);
    }

    #[test]
    fn temporal_smoothing_reduces_abrupt_alpha_changes() {
        let mut smoother = TemporalMaskSmoother::default();
        let first = smoother.smooth(Mask::opaque(2, 1), 100);
        assert_eq!(first.alpha, vec![255, 255]);

        let next = smoother.smooth(
            Mask {
                width: 2,
                height: 1,
                alpha: vec![0, 0],
            },
            100,
        );
        assert_eq!(next.alpha, vec![229, 229]);
    }

    #[test]
    fn zero_temporal_smoothing_preserves_the_current_mask() {
        let mut smoother = TemporalMaskSmoother::default();
        smoother.smooth(Mask::opaque(1, 1), 65);
        let current = smoother.smooth(
            Mask {
                width: 1,
                height: 1,
                alpha: vec![17],
            },
            0,
        );
        assert_eq!(current.alpha, vec![17]);
    }

    #[test]
    fn mirrors_camera_and_mask_together() {
        let frame = vec![255, 0, 0, 255, 0, 0, 255, 255];
        let mask = Mask {
            width: INFERENCE_WIDTH as u32,
            height: INFERENCE_HEIGHT as u32,
            alpha: vec![255; INFERENCE_WIDTH * INFERENCE_HEIGHT],
        };
        let settings = NativeEffectSettings {
            mirror_camera: true,
            ..NativeEffectSettings::default()
        };
        let output = Compositor::new(2, 1).compose(&frame, Some(&mask), &settings);
        assert_eq!(output, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn mirrors_only_the_imported_background() {
        let frame = vec![0; 8];
        let mask = Mask {
            width: INFERENCE_WIDTH as u32,
            height: INFERENCE_HEIGHT as u32,
            alpha: vec![0; INFERENCE_WIDTH * INFERENCE_HEIGHT],
        };
        let image = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let settings = NativeEffectSettings {
            background: BackgroundSource::Image(Arc::new(image)),
            mirror_background: true,
            ..NativeEffectSettings::default()
        };
        let output = Compositor::new(2, 1).compose(&frame, Some(&mask), &settings);
        assert_eq!(output, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn composition_camera_and_background_mirrors_are_independent() {
        let red = [240, 10, 20, 255];
        let green = [20, 240, 10, 255];
        let a = [10, 20, 100, 255];
        let b = [30, 40, 110, 255];
        let c = [50, 60, 120, 255];
        let d = [70, 80, 130, 255];
        let frame = [red, green, red, green].concat();
        let mask = Mask {
            width: 4,
            height: 1,
            alpha: vec![255, 255, 0, 0],
        };
        let image = Arc::new(RgbaImage::from_raw(4, 1, [a, b, c, d].concat()).unwrap());
        for (mirror_camera, mirror_background, pixels) in [
            (false, false, [red, green, c, d]),
            (true, false, [a, b, green, red]),
            (false, true, [red, green, b, a]),
            (true, true, [d, c, green, red]),
        ] {
            for mirror_composition in [false, true] {
                let settings = NativeEffectSettings {
                    background: BackgroundSource::Image(image.clone()),
                    mirror_composition,
                    mirror_camera,
                    mirror_background,
                    ..NativeEffectSettings::default()
                };
                let mut expected = pixels;
                if mirror_composition {
                    expected.reverse();
                }
                let output = Compositor::new(4, 1).compose(&frame, Some(&mask), &settings);
                assert_eq!(output, expected.concat());
            }
        }
    }

    #[test]
    fn composition_mirror_combines_with_the_standby_background_mirror() {
        let left = [10, 80, 190, 255];
        let right = [20, 190, 80, 255];
        let image = Arc::new(RgbaImage::from_raw(2, 1, [left, right].concat()).unwrap());
        let foreground = [220, 10, 10, 255, 220, 10, 10, 255];
        let mut compositor = Compositor::new(2, 1);
        let mut output = vec![0; 8];
        for mirror_composition in [false, true] {
            for mirror_standby_background in [false, true] {
                let settings = NativeEffectSettings {
                    standby_background: BackgroundSource::Image(image.clone()),
                    mirror_composition,
                    mirror_standby_background,
                    mirror_camera: true,
                    mirror_background: true,
                    ..NativeEffectSettings::default()
                };
                let expected = if mirror_composition ^ mirror_standby_background {
                    [right, left]
                } else {
                    [left, right]
                };
                for mask in [Some(Mask::opaque(2, 1)), None] {
                    compositor.compose_output_into(
                        &foreground,
                        mask.as_ref(),
                        &settings,
                        true,
                        &mut output,
                    );
                    assert_eq!(output, expected.concat());
                }
            }
        }
    }

    #[test]
    fn composes_the_latest_video_frame_mirrored_and_stops_it_on_mode_change() {
        if !crate::background_video::tests::ffmpeg_available() {
            return;
        }
        let directory =
            std::env::temp_dir().join(format!("maski-compose-video-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("fondo.mp4");
        // Mitad izquierda roja y derecha azul.
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-filter_complex",
            ])
            .arg("color=c=red:s=16x16:r=30:d=1[a];color=c=blue:s=16x16:r=30:d=1[b];[a][b]hstack")
            .args(["-c:v", "libx264", "-pix_fmt", "yuv444p"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let frame = vec![0; 32 * 16 * 4];
        let hidden = Mask {
            width: 1,
            height: 1,
            alpha: vec![0],
        };
        let mut settings = NativeEffectSettings {
            background: BackgroundSource::Video(Arc::new(crate::background_video::tests::single(
                path, 30.0,
            ))),
            ..NativeEffectSettings::default()
        };
        let mut compositor = Compositor::new(32, 16);
        // Hasta el primer frame se publica negro, sin esperar a FFmpeg.
        let started = Instant::now();
        let first = compositor.compose(&frame, Some(&hidden), &settings);
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(first.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 255]));
        let left_and_right = |output: &[u8]| {
            let left = &output[..4];
            let right = &output[(32 - 1) * 4..32 * 4];
            (
                left[0] > 200 && left[2] < 60,
                right[2] > 200 && right[0] < 60,
            )
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while left_and_right(&compositor.compose(&frame, Some(&hidden), &settings)) != (true, true)
        {
            assert!(Instant::now() < deadline, "no llegó el frame del video");
            thread::sleep(Duration::from_millis(10));
        }
        settings.mirror_background = true;
        let mirrored = compositor.compose(&frame, Some(&hidden), &settings);
        let (left, right) = (&mirrored[..4], &mirrored[(32 - 1) * 4..32 * 4]);
        assert!(left[2] > 200 && right[0] > 200, "{left:?} {right:?}");
        // Otro modo detiene FFmpeg en lugar de dejarlo decodificando.
        settings.standby_background = settings.background.clone();
        settings.background = BackgroundSource::Color([0, 255, 0]);
        compositor.compose(&frame, Some(&hidden), &settings);
        assert!(compositor.video.is_none());
        let person = Mask::opaque(32, 16);
        let mut output = vec![0; frame.len()];
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            compositor.compose_output_into(&frame, Some(&person), &settings, true, &mut output);
            if left_and_right(&output) == (true, true) {
                break;
            }
            assert!(Instant::now() < deadline, "no llegó el video de espera");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(compositor.video.is_some());
        settings.mirror_standby_background = true;
        compositor.compose_output_into(&frame, Some(&person), &settings, true, &mut output);
        let (left, right) = (&output[..4], &output[(32 - 1) * 4..32 * 4]);
        assert!(left[2] > 200 && right[0] > 200, "{left:?} {right:?}");
        settings.mirror_background = false;
        compositor.compose_output_into(&frame, Some(&person), &settings, true, &mut output);
        let (left, right) = (&output[..4], &output[(32 - 1) * 4..32 * 4]);
        assert!(left[2] > 200 && right[0] > 200, "{left:?} {right:?}");
        settings.mirror_standby_background = false;
        compositor.compose_output_into(&frame, Some(&person), &settings, true, &mut output);
        assert_eq!(left_and_right(&output), (true, true));
        compositor.compose_output_into(&frame, Some(&hidden), &settings, false, &mut output);
        assert!(compositor.video.is_none());
        assert!(
            output
                .chunks_exact(4)
                .all(|pixel| pixel == [0, 255, 0, 255])
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn standby_hides_even_an_opaque_person_and_restores_effects_on_resume() {
        let foreground = [220, 10, 10, 255, 220, 10, 10, 255];
        let person = Mask::opaque(2, 1);
        let mut image = RgbaImage::new(2, 1);
        image.put_pixel(0, 0, image::Rgba([0, 80, 190, 255]));
        image.put_pixel(1, 0, image::Rgba([0, 190, 80, 255]));
        let mut settings = NativeEffectSettings {
            background: BackgroundSource::Color([10, 20, 30]),
            standby_background: BackgroundSource::Image(Arc::new(image)),
            brightness: 150,
            contrast: 120,
            mirror_camera: true,
            mirror_background: true,
            ..NativeEffectSettings::default()
        };
        let mut compositor = Compositor::new(2, 1);
        let mut output = vec![0; 8];
        compositor.compose_output_into(&foreground, Some(&person), &settings, true, &mut output);
        assert_eq!(output, [0, 80, 190, 255, 0, 190, 80, 255]);
        // Sigue publicando el fondo aunque no haya frames ni máscara de cámara.
        compositor.compose_output_into(&[0; 8], None, &settings, true, &mut output);
        assert_eq!(output, [0, 80, 190, 255, 0, 190, 80, 255]);
        settings.mirror_standby_background = true;
        compositor.compose_output_into(&foreground, Some(&person), &settings, true, &mut output);
        assert_eq!(output, [0, 190, 80, 255, 0, 80, 190, 255]);
        compositor.compose_output_into(&foreground, Some(&person), &settings, false, &mut output);
        assert!(output[0] > 200 && output[1] < 20);
        compositor.compose_output_into(&foreground, None, &settings, false, &mut output);
        assert_eq!(output, [10, 20, 30, 255, 10, 20, 30, 255]);
    }

    #[test]
    fn standby_fades_from_the_last_frame_and_waits_for_a_mask_on_resume() {
        let settings = NativeEffectSettings {
            background: BackgroundSource::Color([10, 20, 30]),
            standby_background: BackgroundSource::Color([20, 80, 200]),
            ..NativeEffectSettings::default()
        };
        let frame = [220, 40, 20, 255];
        let mask = Mask::opaque(1, 1);
        let mut compositor = OutputCompositor::new(1, 1);
        let mut output = [0; 4];
        let now = Instant::now();
        compositor.compose_output_into(&frame, Some(&mask), &settings, false, now, &mut output);
        assert_eq!(output, frame);
        compositor.compose_output_into(&frame, None, &settings, true, now, &mut output);
        assert_eq!(output, frame);
        compositor.compose_output_into(
            &frame,
            None,
            &settings,
            true,
            now + STANDBY_FADE_DURATION / 2,
            &mut output,
        );
        assert_eq!(output, [120, 60, 110, 255]);
        compositor.compose_output_into(
            &frame,
            None,
            &settings,
            true,
            now + STANDBY_FADE_DURATION,
            &mut output,
        );
        assert_eq!(output, [20, 80, 200, 255]);
        // Ni el fondo sin persona ni el tiempo de espera adelantan el fundido.
        let resume = now + Duration::from_secs(2);
        compositor.compose_output_into(&frame, None, &settings, false, resume, &mut output);
        assert_eq!(output, [20, 80, 200, 255]);
        compositor.compose_output_into(
            &frame,
            Some(&mask),
            &settings,
            false,
            resume + Duration::from_secs(1),
            &mut output,
        );
        assert_eq!(output, [20, 80, 200, 255]);
        compositor.compose_output_into(
            &frame,
            Some(&mask),
            &settings,
            false,
            resume + Duration::from_secs(1) + STANDBY_FADE_DURATION,
            &mut output,
        );
        assert_eq!(output, frame);
    }

    #[test]
    fn reversing_a_standby_fade_keeps_the_current_visual_frame() {
        let settings = NativeEffectSettings {
            standby_background: BackgroundSource::Color([20, 80, 200]),
            ..NativeEffectSettings::default()
        };
        let frame = [220, 40, 20, 255];
        let mask = Mask::opaque(1, 1);
        let mut compositor = OutputCompositor::new(1, 1);
        let mut output = [0; 4];
        let now = Instant::now();
        compositor.compose_output_into(&frame, Some(&mask), &settings, false, now, &mut output);
        compositor.compose_output_into(&frame, None, &settings, true, now, &mut output);
        let reversed = now + STANDBY_FADE_DURATION / 2;
        compositor.compose_output_into(&frame, None, &settings, true, reversed, &mut output);
        let intermediate = output;
        compositor.compose_output_into(
            &frame,
            Some(&mask),
            &settings,
            false,
            reversed,
            &mut output,
        );
        assert_eq!(output, intermediate);
        compositor.compose_output_into(
            &frame,
            Some(&mask),
            &settings,
            false,
            reversed + STANDBY_FADE_DURATION,
            &mut output,
        );
        assert_eq!(output, frame);
    }

    #[test]
    fn standby_preloads_both_videos_and_reuses_their_decoded_frames() {
        if !crate::background_video::tests::ffmpeg_available() {
            return;
        }
        let directory =
            std::env::temp_dir().join(format!("maski-preloaded-video-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("fondo.mp4");
        crate::background_video::tests::write_test_video(&path, 32, 16, 30, 30);
        let source =
            BackgroundSource::Video(Arc::new(crate::background_video::tests::single(path, 30.0)));
        let settings = NativeEffectSettings {
            background: source.clone(),
            standby_background: source,
            ..NativeEffectSettings::default()
        };
        let frame = vec![0; 32 * 16 * 4];
        let hidden = Mask {
            width: 1,
            height: 1,
            alpha: vec![0],
        };
        let mut compositor = OutputCompositor::new(32, 16);
        compositor.set_video_active(false);
        let mut output = vec![0; frame.len()];
        let now = Instant::now();
        let deadline = now + Duration::from_secs(10);
        loop {
            compositor.compose_output_into(
                &frame,
                Some(&hidden),
                &settings,
                false,
                now,
                &mut output,
            );
            assert!(output.chunks_exact(4).all(|pixel| pixel != [0, 0, 0, 255]));
            if compositor
                .live
                .video
                .as_ref()
                .and_then(VideoPlayer::latest)
                .is_some()
                && compositor
                    .standby
                    .video
                    .as_ref()
                    .and_then(VideoPlayer::latest)
                    .is_some()
            {
                break;
            }
            assert!(Instant::now() < deadline, "no se precargaron ambos videos");
            thread::sleep(Duration::from_millis(10));
        }
        let live = compositor.live.video.as_ref().unwrap().latest().unwrap();
        let standby = compositor.standby.video.as_ref().unwrap().latest().unwrap();
        for (paused, time) in [
            (true, now),
            (true, now + STANDBY_FADE_DURATION),
            (false, now + Duration::from_secs(1)),
            (false, now + Duration::from_secs(1) + STANDBY_FADE_DURATION),
        ] {
            compositor.compose_output_into(
                &frame,
                Some(&hidden),
                &settings,
                paused,
                time,
                &mut output,
            );
            assert!(
                output
                    .chunks_exact(4)
                    .all(|pixel| pixel[0] > 200 && pixel[2] < 60)
            );
            assert!(Arc::ptr_eq(
                &live,
                &compositor.live.video.as_ref().unwrap().latest().unwrap()
            ));
            assert!(Arc::ptr_eq(
                &standby,
                &compositor.standby.video.as_ref().unwrap().latest().unwrap()
            ));
        }
        drop(compositor);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_unavailable_standby_video_keeps_the_previous_frame() {
        let settings = NativeEffectSettings {
            standby_background: BackgroundSource::Video(Arc::new(VideoSource {
                variants: Vec::new(),
                fps: 0.0,
                preferred_height: None,
            })),
            ..NativeEffectSettings::default()
        };
        let frame = [220, 40, 20, 255];
        let mask = Mask::opaque(1, 1);
        let mut compositor = OutputCompositor::new(1, 1);
        let mut output = [0; 4];
        let now = Instant::now();
        compositor.compose_output_into(&frame, Some(&mask), &settings, false, now, &mut output);
        compositor.compose_output_into(&frame, None, &settings, true, now, &mut output);
        compositor.compose_output_into(
            &frame,
            None,
            &settings,
            true,
            now + Duration::from_secs(10),
            &mut output,
        );
        assert_eq!(output, frame);
        assert!(compositor.fade_started.is_none());
    }

    #[test]
    fn default_standby_cannot_reveal_the_blurred_room() {
        let mut output = vec![0; 4];
        Compositor::new(1, 1).compose_output_into(
            &[220, 10, 10, 255],
            Some(&Mask::opaque(1, 1)),
            &NativeEffectSettings::default(),
            true,
            &mut output,
        );
        assert_eq!(output, [23, 25, 35, 255]);
    }

    #[test]
    fn without_a_mask_publishes_only_the_background() {
        let frame = vec![200, 10, 10, 255, 200, 10, 10, 255];
        let settings = NativeEffectSettings {
            background: BackgroundSource::Color([0, 0, 255]),
            ..NativeEffectSettings::default()
        };
        let output = Compositor::new(2, 1).compose(&frame, None, &settings);
        assert_eq!(output, vec![0, 0, 255, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn applies_brightness_and_contrast_without_changing_alpha() {
        let frame = vec![64, 100, 200, 255];
        let person = Mask::opaque(INFERENCE_WIDTH as u32, INFERENCE_HEIGHT as u32);
        let mask = Some(&person);
        let neutral = Compositor::new(1, 1).compose(&frame, mask, &NativeEffectSettings::default());
        assert_eq!(neutral, frame);

        let settings = NativeEffectSettings {
            brightness: 150,
            contrast: 100,
            ..NativeEffectSettings::default()
        };
        let brighter = Compositor::new(1, 1).compose(&frame, mask, &settings);
        assert_eq!(brighter, vec![96, 150, 255, 255]);

        let settings = NativeEffectSettings {
            brightness: 100,
            contrast: 150,
            ..NativeEffectSettings::default()
        };
        let contrasted = Compositor::new(1, 1).compose(&frame, mask, &settings);
        assert_eq!(contrasted, vec![32, 86, 236, 255]);
    }

    #[test]
    fn applies_tone_to_camera_before_composing_the_background() {
        let frame = vec![64, 100, 200, 255];
        let background = [30, 60, 90];
        let mask = Mask {
            width: INFERENCE_WIDTH as u32,
            height: INFERENCE_HEIGHT as u32,
            alpha: vec![0; INFERENCE_WIDTH * INFERENCE_HEIGHT],
        };
        let settings = NativeEffectSettings {
            background: BackgroundSource::Color(background),
            brightness: 150,
            contrast: 150,
            ..NativeEffectSettings::default()
        };

        let output = Compositor::new(1, 1).compose(&frame, Some(&mask), &settings);

        assert_eq!(output, vec![30, 60, 90, 255]);
    }

    #[test]
    fn reused_output_clears_the_person_without_a_mask_and_updates_tone() {
        let mut compositor = Compositor::new(1, 1);
        let frame = [64, 100, 200, 255];
        let mask = Mask::opaque(INFERENCE_WIDTH as u32, INFERENCE_HEIGHT as u32);
        let mut output = [0; 4];
        let scratch_pointer = compositor.adjusted_foreground.as_ptr();
        let mut settings = NativeEffectSettings {
            background: BackgroundSource::Color([30, 60, 90]),
            brightness: 150,
            ..NativeEffectSettings::default()
        };
        compositor.compose_into(&frame, Some(&mask), &settings, &mut output);
        assert_eq!(output, [96, 150, 255, 255]);

        // Un frame previo con persona no puede quedar en el buffer reutilizado
        // al perder la máscara ni al cambiar el fondo.
        compositor.compose_into(&frame, None, &settings, &mut output);
        assert_eq!(output, [30, 60, 90, 255]);
        settings.background = BackgroundSource::Transparent;
        compositor.compose_into(&frame, None, &settings, &mut output);
        assert_eq!(output, [0, 0, 0, 255]);

        settings.brightness = 100;
        settings.contrast = 150;
        compositor.compose_into(&frame, Some(&mask), &settings, &mut output);
        assert_eq!(output, [32, 86, 236, 255]);
        settings.contrast = 100;
        compositor.compose_into(&frame, Some(&mask), &settings, &mut output);
        assert_eq!(output, frame);
        assert_eq!(compositor.adjusted_foreground.as_ptr(), scratch_pointer);
    }

    #[test]
    fn uniform_background_cache_tracks_color_transparency_and_size() {
        let mut compositor = Compositor::new(2, 1);
        let color = [30, 60, 90, 255];
        let first = compositor.flat_background(color);
        let repeated = compositor.flat_background(color);
        assert!(Arc::ptr_eq(&first.pixels, &repeated.pixels));
        assert_eq!(first.pixels.as_slice(), color.repeat(2));

        let transparent = compositor.flat_background([0; 4]);
        assert_eq!(transparent.pixels.as_slice(), [0; 8]);
        assert!(Arc::ptr_eq(
            &transparent.pixels,
            &compositor.flat_background([0; 4]).pixels
        ));
        let changed = compositor.flat_background([1, 2, 3, 255]);
        assert_eq!(changed.pixels.as_slice(), [1, 2, 3, 255].repeat(2));
        assert_eq!(first.pixels.as_slice(), color.repeat(2));

        let resized = Compositor::new(1, 3).flat_background(color);
        assert_eq!((resized.width, resized.height), (1, 3));
        assert_eq!(resized.pixels.as_slice(), color.repeat(3));
    }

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
        let handle = start(PipelineConfig {
            camera_path: physical.path.clone(),
            virtual_camera_path: virtual_camera,
            width: 1280,
            height: 720,
            fps: 30,
            model: loaded,
            settings: Arc::clone(&settings),
            engine: Arc::clone(&engine),
            preview_enabled: Arc::new(AtomicBool::new(
                std::env::var_os("MASKI_SOAK_PREVIEW").is_some(),
            )),
            standby: Arc::new(AtomicBool::new(false)),
            app: None,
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
    #[test]
    #[ignore = "requiere una webcam; guarda imágenes de la cámara en MASKI_REFINER_COMPARISON_DIR"]
    fn exports_refiner_comparison() {
        let directory = std::path::PathBuf::from(
            std::env::var_os("MASKI_REFINER_COMPARISON_DIR")
                .expect("indica el directorio con MASKI_REFINER_COMPARISON_DIR"),
        );
        std::fs::create_dir_all(&directory).unwrap();
        let physical = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| !device.is_virtual)
            .unwrap();
        let model_id =
            std::env::var("MASKI_SOAK_MODEL").unwrap_or_else(|_| "rvm-mobilenetv3-fp32".into());
        let path = models::model_path(&model_id).unwrap();
        let descriptor = models::descriptor(&model_id).unwrap();
        let prefer_cuda =
            std::env::var_os("MASKI_SOAK_CPU").is_none() && maski_linux::cuda_available();
        let frames = std::env::var("MASKI_REFINER_COMPARISON_FRAMES")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(90);
        let (width, height) = (1280, 720);
        let settings = NativeEffectSettings {
            background: BackgroundSource::Color([0, 177, 64]),
            ..NativeEffectSettings::default()
        };
        // Cada entrada tiene su propio modelo, preprocesador e historial
        // temporal, y recibe exactamente los mismos frames de la cámara.
        let mut variants: Vec<_> = RVM_INPUTS
            .into_iter()
            .map(|input| {
                let (model, backend) = RvmSegmenter::load(&descriptor, &path, prefer_cuda).unwrap();
                eprintln!("{input:?}: {backend}");
                (
                    input,
                    model,
                    InferencePreprocessor::new(input.into()),
                    TemporalMaskSmoother::default(),
                    None::<Mask>,
                )
            })
            .collect();
        let stop = Arc::new(AtomicBool::new(false));
        let capture = CaptureSession::spawn(
            width,
            height,
            30,
            &physical.path,
            Arc::clone(&stop),
            Arc::new(Mutex::new(StageMetrics::new())),
        )
        .unwrap();
        let mut last_frame = None;
        for _ in 0..frames {
            let frame = capture
                .frame_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            for (input, model, preprocessor, smoother, mask) in &mut variants {
                let source = preprocessor.preprocess(&frame, width, height).unwrap();
                let alpha = model.infer(source, *input).unwrap();
                let processed = process_alpha(
                    alpha,
                    settings.detection_sensitivity,
                    settings.edge_softness,
                );
                *mask = Some(smoother.smooth(processed, settings.temporal_smoothing));
            }
            last_frame = Some(frame);
        }
        stop.store(true, Ordering::Release);
        capture.stop();
        let frame = last_frame.unwrap();
        RgbaImage::from_raw(width, height, frame.to_vec())
            .unwrap()
            .save(directory.join("camara.png"))
            .unwrap();
        for (input, _, _, _, mask) in &variants {
            let mask = mask.as_ref().unwrap();
            let label = format!("{}x{}", input.width, input.height);
            image::GrayImage::from_raw(mask.width, mask.height, mask.alpha.clone())
                .unwrap()
                .save(directory.join(format!("mascara-{label}.png")))
                .unwrap();
            let composed = Compositor::new(width, height).compose(&frame, Some(mask), &settings);
            RgbaImage::from_raw(width, height, composed)
                .unwrap()
                .save(directory.join(format!("composicion-{label}.png")))
                .unwrap();
        }
        eprintln!("comparación guardada en {}", directory.display());
    }
}

fn run_pipeline(
    config: PipelineConfig,
    stop: Arc<AtomicBool>,
    command_rx: Receiver<InferenceCommand>,
    startup_tx: SyncSender<Result<(), String>>,
    report: Arc<PipelineReport>,
) -> Result<(), String> {
    let capture_target = CaptureTarget::new(&config.camera_path);
    let metrics: SharedStageMetrics = Arc::new(Mutex::new(StageMetrics::new()));
    // Exposición fija mientras el perfil prioriza la fluidez; al soltarla se
    // restaura la configuración original de la cámara. Se aplica antes de abrir
    // la captura porque algunas cámaras sólo la adoptan al iniciar el stream.
    let mut exposure = None::<FrameRateExposure>;
    let mut exposure_unavailable = false;
    // Brillo de la webcam; se abre al elegir Manual o Automático.
    let mut brightness = None::<CameraBrightness>;
    let mut brightness_unavailable = false;
    let mut brightness_settling = false;
    // Sin Fluidez la cámara elige la exposición: mejor imagen con poca luz a
    // costa de FPS. También se restaura al soltarla.
    let mut auto_exposure = None::<AutomaticExposure>;
    let mut auto_exposure_unavailable = false;
    if config
        .settings
        .read()
        .is_ok_and(|settings| settings.prioritize_frame_rate)
    {
        match FrameRateExposure::apply(&config.camera_path, config.fps) {
            Ok(applied) => exposure = Some(applied),
            Err(error) => {
                exposure_unavailable = true;
                publish_exposure_message(&config.engine, config.app.as_ref(), &error);
            }
        }
    } else {
        match AutomaticExposure::apply(&config.camera_path) {
            Ok(applied) => auto_exposure = Some(applied),
            Err(error) => {
                auto_exposure_unavailable = true;
                publish_auto_exposure_message(&config.engine, config.app.as_ref(), &error);
            }
        }
    }
    let mut capture = Some(CaptureSession::spawn(
        config.width,
        config.height,
        config.fps,
        &config.camera_path,
        Arc::clone(&stop),
        Arc::clone(&metrics),
    )?);
    let mut output = VirtualCameraOutput::open(
        &config.virtual_camera_path,
        config.width,
        config.height,
        config.fps,
    )?;
    let consumer_connected = Arc::new(AtomicBool::new(false));
    let consumer_state = Arc::clone(&consumer_connected);
    let consumer_stop = Arc::clone(&stop);
    let consumer_engine = Arc::clone(&config.engine);
    let consumer_app = config.app.clone();
    let consumer_path = config.virtual_camera_path.clone();
    let producer = (std::process::id(), Some(output.descriptor()));
    let consumer_thread = thread::spawn(move || {
        let mut tracker = ConsumerTracker::default();
        while !consumer_stop.load(Ordering::Acquire) {
            let detected =
                maski_linux::video_device_has_readers(&consumer_path, &[producer]).unwrap_or(false);
            if let Some(connected) = tracker.observe(detected) {
                consumer_state.store(connected, Ordering::Release);
                update_runtime_connections(
                    &consumer_engine,
                    consumer_app.as_ref(),
                    &consumer_path,
                    None,
                    Some(connected),
                    None,
                );
            }
            let sleep_started = Instant::now();
            while sleep_started.elapsed() < CONSUMER_POLL_INTERVAL
                && !consumer_stop.load(Ordering::Acquire)
            {
                thread::sleep(Duration::from_millis(50));
            }
        }
    });

    let latest_mask = Arc::new(RwLock::new(None::<Mask>));
    let reset_stream = Arc::new(AtomicBool::new(false));
    let stream_generation = Arc::new(AtomicU64::new(0));
    let (inference_tx, inference_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(1);
    let inference_stop = Arc::clone(&stop);
    let inference_reset = Arc::clone(&reset_stream);
    let inference_generation = Arc::clone(&stream_generation);
    let inference_settings = Arc::clone(&config.settings);
    let inference_standby = Arc::clone(&config.standby);
    let inference_mask = Arc::clone(&latest_mask);
    let inference_metrics = Arc::clone(&metrics);
    let engine_for_inference = Arc::clone(&config.engine);
    let preview_app = config.app.clone();
    let status_app = config.app.clone();
    let width = config.width as usize;
    let height = config.height as usize;
    let luma_meter = Arc::new(Mutex::new(LumaMeter::default()));
    let inference_meter = Arc::clone(&luma_meter);
    let inference_report = Arc::clone(&report);
    let inference_thread = thread::spawn(move || {
        let report = inference_report;
        let mut model = config.model;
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
            // La calidad puede cambiar en vivo y otro modelo puede usar otro
            // backend. Al cambiar la entrada, el motor descarta su estado y se
            // reinicia el historial; el compositor se adapta a la nueva máscara.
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
                    // El brillo automático mide el frame reducido que vio el
                    // modelo, sin el tono de Maski; tiene el tamaño de la máscara.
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
    });

    // PipeWire no siempre publica dispositivos v4l2loopback al WebView. La
    // vista previa viaja por un evento Tauri independiente, reducido a 640 px
    // y con un canal de capacidad 1 para nunca frenar la salida /dev/video10.
    let preview_stop = Arc::clone(&stop);
    let preview_enabled = Arc::clone(&config.preview_enabled);
    let (preview_tx, preview_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(1);
    let preview_width = config.width;
    let preview_height = config.height;
    let preview_thread = preview_app.map(|app| {
        thread::spawn(move || {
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
    });

    // Con exclusive_caps=1, v4l2loopback no se anuncia como dispositivo de
    // captura hasta que el productor abre la salida. No confirmamos el inicio
    // antes de publicar el primer frame: WebKit podría enumerar la cámara en
    // esa ventana y no encontrarla.
    let mut startup_reported = false;
    let mut compositor = OutputCompositor::new(config.width, config.height);
    // Vista previa puede conservar dos frames (cola + codificación). El tercero
    // queda para composición; ningún slot se sobrescribe mientras tenga lectores.
    let mut composed_frames = FramePool::new(3, width * height * 4);
    let mut frames = 0_u32;
    let mut fps_started = Instant::now();
    let mut camera_connected = false;
    let mut current_camera_path = config.camera_path.clone();
    let mut next_capture_attempt = Instant::now();
    let mut last_capture_frame = Instant::now();
    let mut output_error = None::<String>;
    let empty_foreground = Arc::new(vec![0; width * height * 4]);
    let frame_interval = Duration::from_secs_f64(1.0 / config.fps.max(1) as f64);
    let mut next_standby_frame = Instant::now();
    let mut was_standby = false;
    while !stop.load(Ordering::Acquire) {
        compositor.set_video_active(
            consumer_connected.load(Ordering::Acquire)
                || config.preview_enabled.load(Ordering::Acquire),
        );
        let standby = config.standby.load(Ordering::Acquire);
        if standby != was_standby {
            stream_generation.fetch_add(1, Ordering::AcqRel);
            reset_stream.store(true, Ordering::Release);
            if let Ok(mut mask) = latest_mask.write() {
                *mask = None;
            }
            if let Some(session) = capture.as_ref() {
                while session.frame_rx.try_recv().is_ok() {}
            }
            next_standby_frame = Instant::now();
            last_capture_frame = Instant::now();
            was_standby = standby;
        }
        let (frame, mask, settings) = if standby {
            // La salida sigue a sus FPS aunque la webcam se desconecte o deje
            // de entregar frames. Nunca se reutiliza una imagen de la persona.
            if let Some(session) = capture.as_ref() {
                while session.frame_rx.try_recv().is_ok() {}
            }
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
            if capture.is_none() {
                if next_capture_attempt <= Instant::now() {
                    if let Some(path) = capture_target.resolve() {
                        match CaptureSession::spawn(
                            config.width,
                            config.height,
                            config.fps,
                            &path,
                            Arc::clone(&stop),
                            Arc::clone(&metrics),
                        ) {
                            Ok(session) => {
                                current_camera_path = path;
                                capture = Some(session);
                                last_capture_frame = Instant::now();
                            }
                            Err(error) => {
                                update_recovery_message(
                                    &config.engine,
                                    config.app.as_ref(),
                                    &error,
                                );
                            }
                        }
                    }
                    next_capture_attempt = Instant::now() + CAPTURE_RETRY_INTERVAL;
                }
                thread::sleep(Duration::from_millis(50));
                continue;
            }

            let received = capture
                .as_ref()
                .expect("la sesión fue comprobada")
                .frame_rx
                .recv_timeout(Duration::from_millis(100));
            let frame = match received {
                Ok(frame) => frame,
                Err(error) => {
                    if error == RecvTimeoutError::Timeout {
                        let exited = capture.as_mut().is_some_and(CaptureSession::has_exited);
                        if !exited && last_capture_frame.elapsed() < CAPTURE_STALL_TIMEOUT {
                            continue;
                        }
                    }
                    let capture_error = disconnect_capture(
                        &mut capture,
                        &config.engine,
                        config.app.as_ref(),
                        &config.virtual_camera_path,
                        &reset_stream,
                        &latest_mask,
                        &mut camera_connected,
                    );
                    if !startup_reported && let Some(error) = capture_error {
                        let error = format!("FFmpeg no pudo iniciar la captura: {error}");
                        let _ = startup_tx.try_send(Err(error.clone()));
                        output_error = Some(error);
                        break;
                    }
                    exposure = None;
                    exposure_unavailable = false;
                    auto_exposure = None;
                    auto_exposure_unavailable = false;
                    brightness = None;
                    brightness_unavailable = false;
                    next_capture_attempt = Instant::now() + CAPTURE_RETRY_INTERVAL;
                    continue;
                }
            };
            last_capture_frame = Instant::now();
            if !camera_connected {
                camera_connected = true;
                update_runtime_connections(
                    &config.engine,
                    config.app.as_ref(),
                    &config.virtual_camera_path,
                    Some(true),
                    None,
                    Some(&current_camera_path),
                );
            }
            let _ = inference_tx.try_send(Arc::clone(&frame));
            let mask = latest_mask.read().ok().and_then(|value| value.clone());
            let settings = config
                .settings
                .read()
                .map(|value| value.clone())
                .unwrap_or_default();
            // Se suelta un control antes de aplicar el otro: cada uno restaura el
            // modo que encontró y ambos parten del estado original de la cámara.
            let mut restart_capture = false;
            if !settings.prioritize_frame_rate {
                // Soltar Fluidez también cambia el modo. Aunque apply encuentre
                // ya el automático restaurado, la LifeCam necesita otro stream.
                restart_capture = exposure.take().is_some();
                exposure_unavailable = false;
                if auto_exposure.is_none() && !auto_exposure_unavailable {
                    match AutomaticExposure::apply(&current_camera_path) {
                        Ok(applied) => {
                            restart_capture |= applied.changed();
                            auto_exposure = Some(applied);
                        }
                        Err(error) => {
                            auto_exposure_unavailable = true;
                            publish_auto_exposure_message(
                                &config.engine,
                                config.app.as_ref(),
                                &error,
                            );
                        }
                    }
                }
            } else if exposure.is_none() && !exposure_unavailable {
                restart_capture = auto_exposure
                    .take()
                    .is_some_and(|control| control.changed());
                auto_exposure_unavailable = false;
                match FrameRateExposure::apply(&current_camera_path, config.fps) {
                    Ok(applied) => {
                        exposure = Some(applied);
                        restart_capture = true;
                    }
                    Err(error) => {
                        exposure_unavailable = true;
                        publish_exposure_message(&config.engine, config.app.as_ref(), &error);
                    }
                }
            }
            if restart_capture {
                respawn_capture(
                    &mut capture,
                    (config.width, config.height, config.fps),
                    &current_camera_path,
                    &stop,
                    &metrics,
                );
                last_capture_frame = Instant::now();
            }
            // Al volver a «Sin cambios», desconectar o detener, soltar el control
            // restaura el brillo que tenía la cámara.
            if settings.camera_brightness == CameraBrightnessSetting::Unchanged {
                brightness = None;
                brightness_unavailable = false;
            } else if brightness.is_none() && !brightness_unavailable {
                match CameraBrightness::open(&current_camera_path) {
                    Ok(control) => {
                        brightness = Some(control);
                        brightness_settling = false;
                        if let Ok(mut meter) = luma_meter.lock() {
                            meter.take_average();
                        }
                    }
                    Err(error) => {
                        brightness_unavailable = true;
                        publish_brightness_message(&config.engine, config.app.as_ref(), &error);
                    }
                }
            }
            if let (Some(control), CameraBrightnessSetting::Manual(percent)) =
                (brightness.as_mut(), settings.camera_brightness)
                && let Err(error) = control.set_percent(percent)
            {
                brightness = None;
                brightness_unavailable = true;
                publish_brightness_message(
                    &config.engine,
                    config.app.as_ref(),
                    &format!("no se pudo ajustar ({error})"),
                );
            }
            report.camera_brightness.store(
                brightness
                    .as_ref()
                    .map_or(i64::MIN, CameraBrightness::value),
                Ordering::Release,
            );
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
            if !standby && let Some(control) = exposure.as_mut() {
                let (cadence, samples) = metrics
                    .lock()
                    .map(|metrics| metrics.capture_cadence())
                    .unwrap_or((None, 0));
                match control.observe(cadence, samples) {
                    ExposureUpdate::Unchanged => {}
                    ExposureUpdate::Adjusted => {
                        respawn_capture(
                            &mut capture,
                            (config.width, config.height, config.fps),
                            &current_camera_path,
                            &stop,
                            &metrics,
                        );
                        last_capture_frame = Instant::now();
                    }
                    ExposureUpdate::Failed(error) => {
                        exposure = None;
                        exposure_unavailable = true;
                        publish_exposure_message(&config.engine, config.app.as_ref(), &error);
                    }
                }
            }
            // Una corrección por segundo con la luminancia media de la persona.
            // Tras cada cambio se descarta un segundo: la cámara tarda algunos
            // frames en aplicarlo y la máscara llega con un frame de retraso.
            let measured = luma_meter
                .lock()
                .ok()
                .and_then(|mut meter| meter.take_average());
            if let Some(luma) = measured {
                report.person_luma.store(luma.to_bits(), Ordering::Release);
            }
            if !standby
                && settings.camera_brightness == CameraBrightnessSetting::Automatic
                && let Some(control) = brightness.as_mut()
            {
                if brightness_settling {
                    brightness_settling = false;
                } else if let Some(luma) = measured {
                    match control.observe(luma) {
                        Ok(changed) => brightness_settling = changed,
                        Err(error) => {
                            brightness = None;
                            brightness_unavailable = true;
                            publish_brightness_message(
                                &config.engine,
                                config.app.as_ref(),
                                &format!("no se pudo ajustar ({error})"),
                            );
                        }
                    }
                }
            }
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
    drop(exposure);
    drop(auto_exposure);
    drop(brightness);
    if let Some(capture) = capture.take() {
        capture.stop();
    }
    drop(inference_tx);
    drop(preview_tx);
    // El hilo de consumidores ignora el número de descriptor de la salida: se
    // cierra después para que nunca ignore un descriptor reutilizado.
    let _ = consumer_thread.join();
    drop(output);
    let _ = inference_thread.join();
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
    if let (Some(app), Some(status)) = (status_app, unexpected_status) {
        let state = app.state::<crate::state::AppState>();
        crate::tray::sync_tray(&app, &state, &status);
        let _ = app.emit("engine-status-changed", status);
    }
    Ok(())
}

fn disconnect_capture(
    capture: &mut Option<CaptureSession>,
    engine: &Arc<Mutex<EngineStatus>>,
    app: Option<&AppHandle>,
    virtual_camera_path: &str,
    reset_stream: &AtomicBool,
    latest_mask: &RwLock<Option<Mask>>,
    camera_connected: &mut bool,
) -> Option<String> {
    let error = capture.take().and_then(CaptureSession::stop_with_error);
    reset_stream.store(true, Ordering::Release);
    if let Ok(mut mask) = latest_mask.write() {
        *mask = None;
    }
    *camera_connected = false;
    update_runtime_connections(engine, app, virtual_camera_path, Some(false), None, None);
    if let Some(error) = &error {
        update_recovery_message(engine, app, &format!("FFmpeg: {error}"));
    }
    error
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

/// Reinicia sólo la captura, conservando máscara, salida e inferencia. Si la
/// cámara no vuelve, el bucle principal la reintenta como en una desconexión.
fn respawn_capture(
    capture: &mut Option<CaptureSession>,
    (width, height, fps): (u32, u32, u32),
    camera_path: &str,
    stop: &Arc<AtomicBool>,
    metrics: &SharedStageMetrics,
) {
    let frames = capture.take().and_then(CaptureSession::stop_and_recycle);
    *capture = CaptureSession::spawn_with_frames(
        width,
        height,
        fps,
        camera_path,
        Arc::clone(stop),
        Arc::clone(metrics),
        frames,
    )
    .ok();
    if let Ok(mut metrics) = metrics.lock() {
        metrics.clear(&[Stage::Capture]);
    }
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

fn update_runtime_connections(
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

fn emit_engine_status(app: Option<&AppHandle>, status: Option<EngineStatus>) {
    if let (Some(app), Some(status)) = (app, status) {
        let _ = app.emit("engine-status-changed", status);
    }
}

#[derive(Default)]
struct PreviewEncoder {
    resizer: RgbaResizer,
    rgba: Vec<u8>,
    rgb: Vec<u8>,
    encoded: Vec<u8>,
}

impl PreviewEncoder {
    fn encode(
        &mut self,
        rgba: &[u8],
        source_width: u32,
        source_height: u32,
    ) -> Result<PreviewFramePayload, String> {
        if source_width == 0 || source_height == 0 {
            return Err("La vista previa requiere dimensiones distintas de cero".into());
        }
        let target_width = source_width.min(640);
        let target_height =
            ((source_height as u64 * target_width as u64) / source_width as u64).max(1) as u32;
        let pixel_count = target_width as usize * target_height as usize;
        self.rgba.resize(pixel_count * 4, 0);
        self.resizer.resize_into(
            rgba,
            (source_width, source_height),
            &mut self.rgba,
            (target_width, target_height),
            FilterType::Bilinear,
        )?;
        self.rgb.resize(pixel_count * 3, 0);
        for (source, target) in self.rgba.chunks_exact(4).zip(self.rgb.chunks_exact_mut(3)) {
            target.copy_from_slice(&source[..3]);
        }
        self.encoded.clear();
        JpegEncoder::new_with_quality(&mut self.encoded, 72)
            .encode(
                &self.rgb,
                target_width,
                target_height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|error| format!("No se pudo codificar la vista previa: {error}"))?;
        Ok(PreviewFramePayload {
            data_url: format!("data:image/jpeg;base64,{}", BASE64.encode(&self.encoded)),
            width: source_width,
            height: source_height,
        })
    }
}

const STANDBY_FADE_DURATION: Duration = Duration::from_millis(300);

/// Cada vista conserva su fondo preparado, incluido el primer frame del video.
/// La salida anterior permanece visible hasta tener fondo y recorte del destino.
struct OutputCompositor {
    live: Compositor,
    standby: Compositor,
    video_active: bool,
    requested_standby: bool,
    transition_pending: bool,
    fade_started: Option<Instant>,
    fade_from: Vec<u8>,
    last_output: Vec<u8>,
}

impl OutputCompositor {
    fn new(width: u32, height: u32) -> Self {
        let mut last_output = vec![0; width as usize * height as usize * 4];
        for pixel in last_output.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[23, 25, 35, 255]);
        }
        Self {
            live: Compositor::new(width, height),
            standby: Compositor::new(width, height),
            video_active: true,
            requested_standby: false,
            transition_pending: false,
            fade_started: None,
            fade_from: last_output.clone(),
            last_output,
        }
    }

    fn set_video_active(&mut self, active: bool) {
        self.video_active = active;
        self.live
            .set_video_active(active && !self.requested_standby);
        self.standby
            .set_video_active(active && self.requested_standby);
    }

    fn compose_output_into(
        &mut self,
        foreground: &[u8],
        mask: Option<&Mask>,
        settings: &NativeEffectSettings,
        standby: bool,
        now: Instant,
        output: &mut [u8],
    ) {
        if standby != self.requested_standby {
            self.requested_standby = standby;
            self.transition_pending = true;
            self.fade_started = None;
            // También permite invertir un fundido desde su imagen actual.
            self.fade_from.copy_from_slice(&self.last_output);
        }
        self.set_video_active(self.video_active);
        let standby_settings = settings.clone().for_standby();
        let live_ready = self.live.prepare_background(foreground, settings);
        let standby_ready = self
            .standby
            .prepare_background(foreground, &standby_settings);
        let ready = if standby {
            standby_ready
        } else {
            live_ready && (!self.transition_pending || mask.is_some())
        };
        if !ready {
            output.copy_from_slice(&self.last_output);
            // El tiempo de carga no cuenta como parte del fundido.
            self.fade_started = None;
            return;
        }
        if standby {
            self.standby
                .compose_into(foreground, None, &standby_settings, output);
        } else {
            self.live.compose_into(foreground, mask, settings, output);
        }
        if self.transition_pending {
            let started = *self.fade_started.get_or_insert(now);
            let progress = (now.saturating_duration_since(started).as_secs_f32()
                / STANDBY_FADE_DURATION.as_secs_f32())
            .clamp(0.0, 1.0);
            if progress < 1.0 {
                let mix = (progress * progress * (3.0 - 2.0 * progress) * 256.0).round() as u16;
                output
                    .par_chunks_mut(4)
                    .zip(self.fade_from.par_chunks(4))
                    .for_each(|(target, source)| {
                        for channel in 0..3 {
                            target[channel] = ((source[channel] as u16 * (256 - mix)
                                + target[channel] as u16 * mix)
                                >> 8) as u8;
                        }
                        target[3] = 255;
                    });
            } else {
                self.transition_pending = false;
                self.fade_started = None;
            }
        }
        self.last_output.copy_from_slice(output);
    }
}

struct Compositor {
    width: u32,
    height: u32,
    resizer: RgbaResizer,
    cached_image_source: Weak<RgbaImage>,
    cached_image: Option<Arc<Vec<u8>>>,
    cached_blur: Option<BackgroundFrame>,
    cached_flat: Option<([u8; 4], BackgroundFrame)>,
    adjusted_foreground: Vec<u8>,
    tone_key: (u8, u8),
    tone: [u8; 256],
    cached_blur_strength: u8,
    blur_frame: u8,
    mask_size: (u32, u32),
    mask_x: Vec<(usize, usize, u32)>,
    mask_y: Vec<(usize, usize, u32)>,
    background_x: Vec<(usize, usize, u32)>,
    background_y: Vec<(usize, usize, u32)>,
    hidden_mask: Mask,
    /// Reproductor del fondo de video activo; se detiene al cambiar de modo.
    video: Option<VideoPlayer>,
    video_active: bool,
}

#[derive(Clone)]
struct BackgroundFrame {
    pixels: Arc<Vec<u8>>,
    width: usize,
    height: usize,
}

impl Compositor {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            resizer: RgbaResizer::default(),
            cached_image_source: Weak::new(),
            cached_image: None,
            cached_blur: None,
            cached_flat: None,
            adjusted_foreground: vec![0; width as usize * height as usize * 4],
            tone_key: (100, 100),
            tone: tone_lut(100, 100),
            cached_blur_strength: 0,
            blur_frame: 0,
            mask_size: (0, 0),
            mask_x: Vec::new(),
            mask_y: Vec::new(),
            background_x: Vec::new(),
            background_y: Vec::new(),
            // Totalmente transparente: un píxel basta para cualquier salida.
            hidden_mask: Mask {
                width: 1,
                height: 1,
                alpha: vec![0],
            },
            video: None,
            video_active: true,
        }
    }

    fn set_video_active(&mut self, active: bool) {
        self.video_active = active;
        if let Some(player) = &self.video {
            player.set_active(active);
        }
    }

    fn prepare_background(&mut self, foreground: &[u8], settings: &NativeEffectSettings) -> bool {
        match settings.background {
            BackgroundSource::Image(_) | BackgroundSource::Video(_) => {
                self.background(foreground, settings);
                !matches!(settings.background, BackgroundSource::Video(_))
                    || self.video.as_ref().and_then(VideoPlayer::latest).is_some()
            }
            _ => {
                self.video = None;
                true
            }
        }
    }

    /// Comprobar la pausa justo antes de componer evita publicar la webcam si
    /// el usuario la pausó mientras esperábamos la captura o los controles.
    #[cfg(test)]
    fn compose_output_into(
        &mut self,
        foreground: &[u8],
        mask: Option<&Mask>,
        settings: &NativeEffectSettings,
        standby: bool,
        output: &mut [u8],
    ) {
        if standby {
            let settings = settings.clone().for_standby();
            self.compose_into(foreground, None, &settings, output);
        } else {
            self.compose_into(foreground, mask, settings, output);
        }
    }

    fn compose_into(
        &mut self,
        foreground: &[u8],
        mask: Option<&Mask>,
        settings: &NativeEffectSettings,
        output: &mut [u8],
    ) {
        assert_eq!(output.len(), self.width as usize * self.height as usize * 4);
        assert_eq!(foreground.len(), output.len());
        let tone_key = (settings.brightness, settings.contrast);
        if self.tone_key != tone_key {
            self.tone = tone_lut(tone_key.0, tone_key.1);
            self.tone_key = tone_key;
        }
        // Se aparta el scratch para poder consultar la caché de fondos mientras
        // se usa como fuente. take() no asigna; al terminar vuelve al compositor.
        let mut adjusted = std::mem::take(&mut self.adjusted_foreground);
        let foreground = if tone_key != (100, 100) {
            adjusted.copy_from_slice(foreground);
            apply_tone(&mut adjusted, &self.tone);
            &adjusted
        } else {
            foreground
        };
        let background = self.background(foreground, settings);
        // El tamaño de la máscara depende de la entrada RVM (refinador o no):
        // los mapas se derivan de la máscara recibida, no de una constante.
        let mask_size = mask.map_or((1, 1), |mask| (mask.width, mask.height));
        if self.mask_size != mask_size {
            self.mask_x = interpolation_map(self.width as usize, mask_size.0 as usize);
            self.mask_y = interpolation_map(self.height as usize, mask_size.1 as usize);
            self.mask_size = mask_size;
        }
        // Sin máscara (al iniciar o tras reconectar la webcam) se publica sólo
        // el fondo elegido: nunca la habitación real sin efecto.
        let mask = mask.unwrap_or(&self.hidden_mask);
        assert_eq!(mask.alpha.len(), mask.width as usize * mask.height as usize);
        let width = self.width as usize;
        output
            .par_chunks_mut(width * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let (y0, y1, fy) = self.mask_y[y];
                for x in 0..width {
                    // El espejo global se combina con cada fuente sin copiar
                    // el frame ni alterar la máscara que recibe el modelo.
                    let composition_x = if settings.mirror_composition {
                        width - 1 - x
                    } else {
                        x
                    };
                    let foreground_x = if settings.mirror_camera {
                        width - 1 - composition_x
                    } else {
                        composition_x
                    };
                    let background_x = match &settings.background {
                        BackgroundSource::Blur if settings.mirror_camera => foreground_x,
                        BackgroundSource::Image(_) | BackgroundSource::Video(_)
                            if settings.mirror_background =>
                        {
                            width - 1 - composition_x
                        }
                        _ => composition_x,
                    };
                    let (x0, x1, fx) = self.mask_x[foreground_x];
                    let mask_width = mask.width as usize;
                    let top = mask.alpha[y0 * mask_width + x0] as u32 * (256 - fx)
                        + mask.alpha[y0 * mask_width + x1] as u32 * fx;
                    let bottom = mask.alpha[y1 * mask_width + x0] as u32 * (256 - fx)
                        + mask.alpha[y1 * mask_width + x1] as u32 * fx;
                    let alpha = ((top * (256 - fy) + bottom * fy) >> 16) as u16;
                    let index = x * 4;
                    let source_index = (y * width + foreground_x) * 4;
                    let full_background_index = (y * width + background_x) * 4;
                    for channel in 0..3 {
                        let background_value = if background.width == width
                            && background.height == self.height as usize
                        {
                            background.pixels[full_background_index + channel]
                        } else {
                            let (background_x0, background_x1, background_fx) =
                                self.background_x[background_x];
                            let (background_y0, background_y1, background_fy) =
                                self.background_y[y];
                            let top = background.pixels
                                [(background_y0 * background.width + background_x0) * 4 + channel]
                                as u32
                                * (256 - background_fx)
                                + background.pixels[(background_y0 * background.width
                                    + background_x1)
                                    * 4
                                    + channel] as u32
                                    * background_fx;
                            let bottom = background.pixels
                                [(background_y1 * background.width + background_x0) * 4 + channel]
                                as u32
                                * (256 - background_fx)
                                + background.pixels[(background_y1 * background.width
                                    + background_x1)
                                    * 4
                                    + channel] as u32
                                    * background_fx;
                            ((top * (256 - background_fy) + bottom * background_fy) >> 16) as u8
                        };
                        row[index + channel] = ((foreground[source_index + channel] as u16 * alpha
                            + background_value as u16 * (255 - alpha))
                            / 255) as u8;
                    }
                    row[index + 3] = 255;
                }
            });
        self.adjusted_foreground = adjusted;
    }

    #[cfg(test)]
    fn compose(
        &mut self,
        foreground: &[u8],
        mask: Option<&Mask>,
        settings: &NativeEffectSettings,
    ) -> Vec<u8> {
        let mut output = vec![0; foreground.len()];
        self.compose_into(foreground, mask, settings, &mut output);
        output
    }

    fn background(&mut self, frame: &[u8], settings: &NativeEffectSettings) -> BackgroundFrame {
        if !matches!(settings.background, BackgroundSource::Video(_)) {
            self.video = None;
        }
        match &settings.background {
            BackgroundSource::Transparent => self.flat_background([0; 4]),
            BackgroundSource::Color([r, g, b]) => self.flat_background([*r, *g, *b, 255]),
            BackgroundSource::Blur => {
                if settings.blur_strength == 0 {
                    return BackgroundFrame {
                        pixels: Arc::new(frame.to_vec()),
                        width: self.width as usize,
                        height: self.height as usize,
                    };
                }
                self.blur_frame = self.blur_frame.wrapping_add(1) % 3;
                if self.cached_blur_strength == settings.blur_strength
                    && self.blur_frame != 0
                    && let Some(cached) = &self.cached_blur
                {
                    return cached.clone();
                }
                let reduction = 1.0 + settings.blur_strength as f32 / 100.0 * 15.0;
                let small_width = ((self.width as f32 / reduction).round() as u32).max(48);
                let small_height = ((self.height as f32 / reduction).round() as u32).max(27);
                let blurred = self.cached_blur.get_or_insert_with(|| BackgroundFrame {
                    pixels: Arc::new(Vec::new()),
                    width: 0,
                    height: 0,
                });
                // Este fondo sólo vive en el compositor. La copia prestada por
                // la composición anterior ya terminó antes de actualizarlo.
                let pixels = Arc::get_mut(&mut blurred.pixels)
                    .expect("el fondo desenfocado no tiene lectores entre composiciones");
                pixels.resize(small_width as usize * small_height as usize * 4, 0);
                self.resizer
                    .resize_into(
                        frame,
                        (self.width, self.height),
                        pixels,
                        (small_width, small_height),
                        FilterType::Bilinear,
                    )
                    .expect("las dimensiones del compositor y su frame son válidas");
                if (blurred.width, blurred.height) != (small_width as usize, small_height as usize)
                {
                    blurred.width = small_width as usize;
                    blurred.height = small_height as usize;
                    self.background_x = interpolation_map(self.width as usize, blurred.width);
                    self.background_y = interpolation_map(self.height as usize, blurred.height);
                }
                let blurred = blurred.clone();
                self.cached_blur_strength = settings.blur_strength;
                blurred
            }
            BackgroundSource::Image(image) => {
                if !self
                    .cached_image_source
                    .upgrade()
                    .is_some_and(|source| Arc::ptr_eq(&source, image))
                {
                    let mut pixels = vec![0; self.width as usize * self.height as usize * 4];
                    // El scratch F32 sólo se necesita al cambiar de imagen;
                    // liberarlo evita retener una copia flotante de un fondo grande.
                    RgbaResizer::default()
                        .cover_into(
                            image.as_raw(),
                            (image.width(), image.height()),
                            &mut pixels,
                            (self.width, self.height),
                        )
                        .expect("el fondo importado y el compositor tienen dimensiones válidas");
                    self.cached_image = Some(Arc::new(pixels));
                    // Weak impide confundir direcciones reutilizadas sin
                    // mantener los píxeles originales al cambiar de modo.
                    self.cached_image_source = Arc::downgrade(image);
                }
                BackgroundFrame {
                    pixels: self
                        .cached_image
                        .as_ref()
                        .map(Arc::clone)
                        .unwrap_or_else(|| Arc::new(vec![0; frame.len()])),
                    width: self.width as usize,
                    height: self.height as usize,
                }
            }
            BackgroundSource::Video(source) => {
                let (width, height) = (self.width, self.height);
                if !self
                    .video
                    .as_ref()
                    .is_some_and(|player| player.plays(source, width, height))
                {
                    self.video = Some(VideoPlayer::start(
                        source.as_ref().clone(),
                        width,
                        height,
                        self.video_active,
                    ));
                }
                // Hasta el primer frame (o si FFmpeg falla) se publica negro,
                // nunca la habitación real.
                match self.video.as_ref().and_then(VideoPlayer::latest) {
                    Some(pixels) => BackgroundFrame {
                        pixels,
                        width: width as usize,
                        height: height as usize,
                    },
                    None => self.flat_background([0, 0, 0, 255]),
                }
            }
        }
    }

    fn flat_background(&mut self, color: [u8; 4]) -> BackgroundFrame {
        if let Some((cached_color, background)) = &self.cached_flat
            && *cached_color == color
        {
            return background.clone();
        }
        // El tamaño forma parte de la instancia del compositor y no cambia.
        // Sólo se conserva un color para que los ajustes no hagan crecer la caché.
        let mut pixels = vec![0; self.width as usize * self.height as usize * 4];
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
        let background = BackgroundFrame {
            pixels: Arc::new(pixels),
            width: self.width as usize,
            height: self.height as usize,
        };
        self.cached_flat = Some((color, background.clone()));
        background
    }
}

fn tone_lut(brightness: u8, contrast: u8) -> [u8; 256] {
    std::array::from_fn(|value| {
        let contrasted = (value as f32 - 128.0) * contrast.clamp(50, 150) as f32 / 100.0 + 128.0;
        (contrasted * brightness.clamp(50, 150) as f32 / 100.0)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

fn apply_tone(frame: &mut [u8], tone: &[u8; 256]) {
    frame.par_chunks_mut(4).for_each(|pixel| {
        for channel in &mut pixel[..3] {
            *channel = tone[*channel as usize];
        }
    });
}

fn interpolation_map(output_size: usize, mask_size: usize) -> Vec<(usize, usize, u32)> {
    let denominator = output_size.saturating_sub(1).max(1);
    (0..output_size)
        .map(|coordinate| {
            let fixed = coordinate * mask_size.saturating_sub(1) * 256 / denominator;
            let lower = (fixed / 256).min(mask_size - 1);
            let upper = (lower + 1).min(mask_size - 1);
            (lower, upper, (fixed % 256) as u32)
        })
        .collect()
}
