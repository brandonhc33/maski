use crate::{
    models::ModelDescriptor,
    types::{EngineState, EngineStatus},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use half::f16;
use image::{DynamicImage, RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use maski_core::Mask;
use ort::{
    ep,
    session::Session,
    value::{DynValue, Tensor},
};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

// 256×144 conserva una carga razonable en CPU, pero entrega 2,56 veces más
// detalle que el antiguo 160×90 en bordes, cabello y objetos cercanos.
const INFERENCE_WIDTH: usize = 256;
const INFERENCE_HEIGHT: usize = 144;

#[derive(Clone)]
pub enum BackgroundSource {
    Transparent,
    Blur,
    Color([u8; 3]),
    Image(Arc<RgbaImage>),
}

#[derive(Clone)]
pub struct NativeEffectSettings {
    pub background: BackgroundSource,
    pub blur_strength: u8,
    pub detection_sensitivity: u8,
    pub edge_softness: u8,
    pub brightness: u8,
    pub contrast: u8,
    pub mirror_camera: bool,
    pub mirror_background: bool,
}

impl Default for NativeEffectSettings {
    fn default() -> Self {
        Self {
            background: BackgroundSource::Blur,
            blur_strength: 48,
            detection_sensitivity: 65,
            edge_softness: 42,
            brightness: 100,
            contrast: 100,
            mirror_camera: false,
            mirror_background: false,
        }
    }
}

enum RecurrentState {
    F32(Vec<(Vec<i64>, Vec<f32>)>),
    F16(Vec<(Vec<i64>, Vec<f16>)>),
}

pub struct LoadedModel {
    segmenter: RvmSegmenter,
    pub descriptor: ModelDescriptor,
    pub backend: String,
}

impl LoadedModel {
    pub fn load(
        descriptor: ModelDescriptor,
        path: &Path,
        prefer_cuda: bool,
    ) -> Result<Self, String> {
        if descriptor.precision == "fp16" && !prefer_cuda {
            return Err("Este modelo FP16 requiere CUDA Toolkit, cuBLAS y cuDNN; usa la variante FP32 en CPU".into());
        }
        let (session, backend) = if prefer_cuda {
            let cuda_session = (|| -> Result<Session, String> {
                let builder = Session::builder().map_err(ort_error)?;
                let mut builder = builder
                    .with_execution_providers([ep::CUDA::default().build().error_on_failure()])
                    .map_err(|error| error.to_string())?;
                builder.commit_from_file(path).map_err(ort_error)
            })();
            match cuda_session {
                Ok(session) => (session, "ONNX Runtime · CUDA".to_string()),
                Err(cuda_error) => {
                    let session = Session::builder()
                        .and_then(|mut builder| builder.commit_from_file(path))
                        .map_err(|cpu_error| format!(
                            "CUDA no pudo cargar el modelo ({cuda_error}); CPU también falló ({cpu_error})"
                        ))?;
                    (
                        session,
                        "ONNX Runtime · CPU (CUDA no disponible)".to_string(),
                    )
                }
            }
        } else {
            let session = Session::builder()
                .and_then(|mut builder| builder.commit_from_file(path))
                .map_err(|error| format!("No se pudo cargar el modelo ONNX: {error}"))?;
            (session, "ONNX Runtime · CPU".to_string())
        };

        let precision = if descriptor.precision == "fp16" {
            RecurrentState::F16(empty_f16_recurrent())
        } else {
            RecurrentState::F32(empty_f32_recurrent())
        };
        Ok(Self {
            segmenter: RvmSegmenter {
                session,
                recurrent: precision,
            },
            descriptor,
            backend,
        })
    }
}

fn empty_f32_recurrent() -> Vec<(Vec<i64>, Vec<f32>)> {
    (0..4).map(|_| (vec![1, 1, 1, 1], vec![0.0])).collect()
}

fn empty_f16_recurrent() -> Vec<(Vec<i64>, Vec<f16>)> {
    (0..4)
        .map(|_| (vec![1, 1, 1, 1], vec![f16::ZERO]))
        .collect()
}

struct RvmSegmenter {
    session: Session,
    recurrent: RecurrentState,
}

impl RvmSegmenter {
    fn process(
        &mut self,
        rgba: &[u8],
        width: usize,
        height: usize,
        sensitivity: u8,
        softness: u8,
    ) -> Result<Mask, String> {
        let pixel_count = INFERENCE_WIDTH * INFERENCE_HEIGHT;
        let mut source_f32 = vec![0.0_f32; pixel_count * 3];
        for y in 0..INFERENCE_HEIGHT {
            let source_y = y * height / INFERENCE_HEIGHT;
            for x in 0..INFERENCE_WIDTH {
                let source_x = x * width / INFERENCE_WIDTH;
                let source_index = (source_y * width + source_x) * 4;
                let target = y * INFERENCE_WIDTH + x;
                source_f32[target] = rgba[source_index] as f32 / 255.0;
                source_f32[pixel_count + target] = rgba[source_index + 1] as f32 / 255.0;
                source_f32[pixel_count * 2 + target] = rgba[source_index + 2] as f32 / 255.0;
            }
        }

        let (alpha, next_recurrent) = match &self.recurrent {
            RecurrentState::F32(recurrent) => {
                let mut inputs: Vec<(String, DynValue)> = Vec::with_capacity(6);
                inputs.push((
                    "src".into(),
                    Tensor::from_array((vec![1, 3, INFERENCE_HEIGHT, INFERENCE_WIDTH], source_f32))
                        .map_err(ort_error)?
                        .into_dyn(),
                ));
                for (index, (shape, data)) in recurrent.iter().enumerate() {
                    inputs.push((
                        format!("r{}i", index + 1),
                        Tensor::from_array((shape.clone(), data.clone()))
                            .map_err(ort_error)?
                            .into_dyn(),
                    ));
                }
                inputs.push((
                    "downsample_ratio".into(),
                    Tensor::from_array(([1], vec![1.0_f32]))
                        .map_err(ort_error)?
                        .into_dyn(),
                ));
                let mut outputs = self.session.run(inputs).map_err(ort_error)?;
                let alpha = outputs["pha"]
                    .try_extract_tensor::<f32>()
                    .map_err(ort_error)?
                    .1
                    .to_vec();
                let mut next = Vec::with_capacity(4);
                for index in 1..=4 {
                    let value = outputs
                        .remove(format!("r{index}o"))
                        .ok_or_else(|| format!("RVM no entregó r{index}o"))?;
                    let (shape, data) = value.try_extract_tensor::<f32>().map_err(ort_error)?;
                    next.push((shape.to_vec(), data.to_vec()));
                }
                (alpha, RecurrentState::F32(next))
            }
            RecurrentState::F16(recurrent) => {
                let source_f16: Vec<f16> = source_f32.into_iter().map(f16::from_f32).collect();
                let mut inputs: Vec<(String, DynValue)> = Vec::with_capacity(6);
                inputs.push((
                    "src".into(),
                    Tensor::from_array((vec![1, 3, INFERENCE_HEIGHT, INFERENCE_WIDTH], source_f16))
                        .map_err(ort_error)?
                        .into_dyn(),
                ));
                for (index, (shape, data)) in recurrent.iter().enumerate() {
                    inputs.push((
                        format!("r{}i", index + 1),
                        Tensor::from_array((shape.clone(), data.clone()))
                            .map_err(ort_error)?
                            .into_dyn(),
                    ));
                }
                inputs.push((
                    "downsample_ratio".into(),
                    Tensor::from_array(([1], vec![1.0_f32]))
                        .map_err(ort_error)?
                        .into_dyn(),
                ));
                let mut outputs = self.session.run(inputs).map_err(ort_error)?;
                let alpha = outputs["pha"]
                    .try_extract_tensor::<f16>()
                    .map_err(ort_error)?
                    .1
                    .iter()
                    .map(|value| value.to_f32())
                    .collect();
                let mut next = Vec::with_capacity(4);
                for index in 1..=4 {
                    let value = outputs
                        .remove(format!("r{index}o"))
                        .ok_or_else(|| format!("RVM no entregó r{index}o"))?;
                    let (shape, data) = value.try_extract_tensor::<f16>().map_err(ort_error)?;
                    next.push((shape.to_vec(), data.to_vec()));
                }
                (alpha, RecurrentState::F16(next))
            }
        };
        self.recurrent = next_recurrent;
        Ok(process_alpha(alpha, sensitivity, softness))
    }
}

fn ort_error(error: ort::Error) -> String {
    error.to_string()
}

fn process_alpha(alpha: Vec<f32>, sensitivity: u8, softness: u8) -> Mask {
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
    let radius = (delta.abs() * 5.0).round() as usize;
    adjusted = morph_mask(
        &adjusted,
        INFERENCE_WIDTH,
        INFERENCE_HEIGHT,
        radius,
        delta > 0.0,
    );
    if softness > 0.0 {
        let radius = (softness * 3.0).ceil().max(1.0) as usize;
        let softened = box_blur_mask(&adjusted, INFERENCE_WIDTH, INFERENCE_HEIGHT, radius);
        for (value, softened_value) in adjusted.iter_mut().zip(softened) {
            *value += (softened_value - *value) * softness;
        }
    }

    Mask {
        width: INFERENCE_WIDTH as u32,
        height: INFERENCE_HEIGHT as u32,
        alpha: adjusted
            .into_iter()
            .map(|value| (value * 255.0).round() as u8)
            .collect(),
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

fn box_blur_mask(source: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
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

enum InferenceCommand {
    Swap(LoadedModel),
}

pub struct PipelineHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    command_tx: mpsc::Sender<InferenceCommand>,
}

impl PipelineHandle {
    pub fn swap_model(&self, model: LoadedModel) -> Result<(), String> {
        self.command_tx
            .send(InferenceCommand::Swap(model))
            .map_err(|_| "El pipeline dejó de aceptar modelos".to_string())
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
    if !ffmpeg_available() {
        return Err("FFmpeg no está instalado o no está en PATH".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let (startup_tx, startup_rx) = mpsc::sync_channel(1);
    let (command_tx, command_rx) = mpsc::channel();
    let join = thread::Builder::new()
        .name("maski-pipeline".into())
        .spawn(move || {
            let result = run_pipeline(config, thread_stop, command_rx, startup_tx.clone());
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

    #[test]
    fn loads_available_rvm_and_segments_a_frame() {
        let model_id = "rvm-mobilenetv3-fp32";
        let Ok(path) = models::model_path(model_id) else {
            return;
        };
        let descriptor = models::descriptor(model_id).unwrap();
        let mut loaded = LoadedModel::load(descriptor, &path, false).unwrap();
        let frame = vec![0_u8; INFERENCE_WIDTH * INFERENCE_HEIGHT * 4];
        let mask = loaded
            .segmenter
            .process(&frame, INFERENCE_WIDTH, INFERENCE_HEIGHT, 65, 42)
            .unwrap();
        assert_eq!(mask.alpha.len(), INFERENCE_WIDTH * INFERENCE_HEIGHT);
    }

    #[test]
    fn neutral_sensitivity_rejects_weak_false_positives() {
        let weak = process_alpha(vec![0.45; INFERENCE_WIDTH * INFERENCE_HEIGHT], 65, 0);
        let strong = process_alpha(vec![0.85; INFERENCE_WIDTH * INFERENCE_HEIGHT], 65, 0);
        assert!(weak.alpha.iter().all(|value| *value == 0));
        assert!(strong.alpha.iter().all(|value| *value == 255));
    }

    #[test]
    fn maximum_sensitivity_can_recover_weak_details() {
        let mask = process_alpha(vec![0.45; INFERENCE_WIDTH * INFERENCE_HEIGHT], 100, 0);
        assert!(mask.alpha.iter().all(|value| *value == 255));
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
    fn applies_brightness_and_contrast_without_changing_alpha() {
        let frame = vec![64, 100, 200, 255];
        let neutral = Compositor::new(1, 1).compose(&frame, None, &NativeEffectSettings::default());
        assert_eq!(neutral, frame);

        let settings = NativeEffectSettings {
            brightness: 150,
            contrast: 100,
            ..NativeEffectSettings::default()
        };
        let brighter = Compositor::new(1, 1).compose(&frame, None, &settings);
        assert_eq!(brighter, vec![96, 150, 255, 255]);

        let settings = NativeEffectSettings {
            brightness: 100,
            contrast: 150,
            ..NativeEffectSettings::default()
        };
        let contrasted = Compositor::new(1, 1).compose(&frame, None, &settings);
        assert_eq!(contrasted, vec![32, 86, 236, 255]);
    }

    #[test]
    #[ignore = "requiere una webcam y v4l2loopback"]
    fn streams_processed_frames_to_virtual_camera() {
        let physical = maski_linux::list_video_devices()
            .into_iter()
            .find(|device| !device.is_virtual)
            .unwrap();
        let virtual_camera = maski_linux::maski_virtual_camera().unwrap();
        let model_id = "rvm-mobilenetv3-fp32";
        let path = models::model_path(model_id).unwrap();
        let descriptor = models::descriptor(model_id).unwrap();
        let loaded = LoadedModel::load(descriptor.clone(), &path, false).unwrap();
        let swap_loaded = LoadedModel::load(descriptor.clone(), &path, false).unwrap();
        let engine = Arc::new(Mutex::new(EngineStatus {
            state: EngineState::Running,
            selected_camera: Some(physical.path.clone()),
            virtual_camera: Some(virtual_camera.clone()),
            fps: 0,
            backend: descriptor.name,
            message: "Prueba de pipeline".into(),
        }));
        let handle = start(PipelineConfig {
            camera_path: physical.path,
            virtual_camera_path: virtual_camera,
            width: 1280,
            height: 720,
            fps: 30,
            model: loaded,
            settings: Arc::new(RwLock::new(NativeEffectSettings::default())),
            engine: Arc::clone(&engine),
            preview_enabled: Arc::new(AtomicBool::new(false)),
            app: None,
        })
        .unwrap();
        thread::sleep(Duration::from_secs(2));
        handle.swap_model(swap_loaded).unwrap();
        thread::sleep(Duration::from_secs(3));
        let measured_fps = engine.lock().unwrap().fps;
        assert!(engine.lock().unwrap().message.contains("Modelo cambiado"));
        engine.lock().unwrap().state = EngineState::Stopping;
        handle.stop();
        eprintln!("pipeline medido: {measured_fps} FPS");
        assert!(measured_fps >= 10, "el pipeline quedó bajo 10 FPS");
    }
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn run_pipeline(
    config: PipelineConfig,
    stop: Arc<AtomicBool>,
    command_rx: Receiver<InferenceCommand>,
    startup_tx: SyncSender<Result<(), String>>,
) -> Result<(), String> {
    let mut capture = spawn_capture(&config)?;
    let mut output = spawn_output(&config)?;
    let mut capture_stdout = capture.stdout.take().ok_or("FFmpeg no expuso la captura")?;
    let mut output_stdin = output.stdin.take().ok_or("FFmpeg no aceptó la salida")?;
    let frame_bytes = config.width as usize * config.height as usize * 4;
    let (frame_tx, frame_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(2);
    let capture_stop = Arc::clone(&stop);
    let capture_thread = thread::spawn(move || {
        while !capture_stop.load(Ordering::Acquire) {
            let mut frame = vec![0_u8; frame_bytes];
            if capture_stdout.read_exact(&mut frame).is_err() {
                break;
            }
            match frame_tx.try_send(Arc::new(frame)) {
                Ok(()) | Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => break,
            }
        }
    });

    let latest_mask = Arc::new(RwLock::new(None::<Mask>));
    let (inference_tx, inference_rx) = mpsc::sync_channel::<Arc<Vec<u8>>>(1);
    let inference_stop = Arc::clone(&stop);
    let inference_settings = Arc::clone(&config.settings);
    let inference_mask = Arc::clone(&latest_mask);
    let engine_for_inference = Arc::clone(&config.engine);
    let preview_app = config.app.clone();
    let status_app = config.app.clone();
    let width = config.width as usize;
    let height = config.height as usize;
    let inference_thread = thread::spawn(move || {
        let mut model = config.model;
        while !inference_stop.load(Ordering::Acquire) {
            while let Ok(command) = command_rx.try_recv() {
                match command {
                    InferenceCommand::Swap(next) => {
                        model = next;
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
            let settings = inference_settings
                .read()
                .map(|value| value.clone())
                .unwrap_or_default();
            match model.segmenter.process(
                &frame,
                width,
                height,
                settings.detection_sensitivity,
                settings.edge_softness,
            ) {
                Ok(mask) => {
                    if let Ok(mut latest) = inference_mask.write() {
                        *latest = Some(mask);
                    }
                }
                Err(error) => {
                    if let Ok(mut engine) = engine_for_inference.lock() {
                        engine.message = format!("Error de inferencia: {error}");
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
            while !preview_stop.load(Ordering::Acquire) {
                let Ok(frame) = preview_rx.recv_timeout(Duration::from_millis(100)) else {
                    continue;
                };
                if preview_enabled.load(Ordering::Acquire)
                    && let Ok(payload) = encode_preview_frame(&frame, preview_width, preview_height)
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
    let mut compositor = Compositor::new(config.width, config.height);
    let mut frames = 0_u32;
    let mut fps_started = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let Ok(frame) = frame_rx.recv_timeout(Duration::from_millis(100)) else {
            if capture.try_wait().ok().flatten().is_some() {
                break;
            }
            continue;
        };
        let _ = inference_tx.try_send(Arc::clone(&frame));
        let mask = latest_mask.read().ok().and_then(|value| value.clone());
        let settings = config
            .settings
            .read()
            .map(|value| value.clone())
            .unwrap_or_default();
        let composed = compositor.compose(&frame, mask.as_ref(), &settings);
        if output_stdin.write_all(&composed).is_err() {
            break;
        }
        if !startup_reported {
            let _ = startup_tx.send(Ok(()));
            startup_reported = true;
        }
        if config.preview_enabled.load(Ordering::Acquire) && frames.is_multiple_of(2) {
            let _ = preview_tx.try_send(Arc::new(composed));
        }
        frames += 1;
        if fps_started.elapsed() >= Duration::from_secs(1) {
            if let Ok(mut engine) = config.engine.lock() {
                engine.fps = (frames as f64 / fps_started.elapsed().as_secs_f64()).round() as u32;
            }
            frames = 0;
            fps_started = Instant::now();
        }
    }

    stop.store(true, Ordering::Release);
    let _ = capture.kill();
    let _ = output.kill();
    drop(inference_tx);
    drop(preview_tx);
    let _ = capture_thread.join();
    let _ = inference_thread.join();
    if let Some(preview_thread) = preview_thread {
        let _ = preview_thread.join();
    }
    let mut unexpected_status = None;
    if let Ok(mut engine) = config.engine.lock()
        && engine.state == EngineState::Running
    {
        engine.state = EngineState::Error;
        engine.message = "El pipeline de cámara se detuvo inesperadamente".into();
        unexpected_status = Some(engine.clone());
    }
    if let (Some(app), Some(status)) = (status_app, unexpected_status) {
        let state = app.state::<crate::state::AppState>();
        crate::tray::sync_tray(&app, &state, &status);
        let _ = app.emit("engine-status-changed", status);
    }
    Ok(())
}

fn encode_preview_frame(
    rgba: &[u8],
    source_width: u32,
    source_height: u32,
) -> Result<PreviewFramePayload, String> {
    let source = RgbaImage::from_raw(source_width, source_height, rgba.to_vec())
        .ok_or_else(|| "El frame RGBA de vista previa tiene un tamaño inválido".to_string())?;
    let target_width = source_width.min(640);
    let target_height =
        ((source_height as u64 * target_width as u64) / source_width as u64).max(1) as u32;
    let resized = if target_width == source_width {
        source
    } else {
        image::imageops::resize(&source, target_width, target_height, FilterType::Triangle)
    };
    let rgb = DynamicImage::ImageRgba8(resized).to_rgb8();
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, 72)
        .encode(
            rgb.as_raw(),
            target_width,
            target_height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|error| format!("No se pudo codificar la vista previa: {error}"))?;
    Ok(PreviewFramePayload {
        data_url: format!("data:image/jpeg;base64,{}", BASE64.encode(encoded)),
        width: source_width,
        height: source_height,
    })
}

fn spawn_capture(config: &PipelineConfig) -> Result<Child, String> {
    let size = format!("{}x{}", config.width, config.height);
    let fps = config.fps.to_string();
    let supports_mjpeg = Command::new("v4l2-ctl")
        .args(["--device", &config.camera_path, "--list-formats-ext"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).contains("'MJPG'"))
        .unwrap_or(false);
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-f", "v4l2"]);
    if supports_mjpeg {
        command.args(["-input_format", "mjpeg"]);
    }
    command
        .args([
            "-framerate",
            &fps,
            "-video_size",
            &size,
            "-i",
            &config.camera_path,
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
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "No se pudo abrir {} con FFmpeg: {error}",
                config.camera_path
            )
        })
}

fn spawn_output(config: &PipelineConfig) -> Result<Child, String> {
    let size = format!("{}x{}", config.width, config.height);
    let fps = config.fps.to_string();
    Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &size,
            "-framerate",
            &fps,
            "-i",
            "-",
            "-an",
            "-vf",
            "format=yuyv422",
            "-pix_fmt",
            "yuyv422",
            "-f",
            "v4l2",
            &config.virtual_camera_path,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "No se pudo escribir en {}: {error}",
                config.virtual_camera_path
            )
        })
}

struct Compositor {
    width: u32,
    height: u32,
    cached_image_key: usize,
    cached_image: Option<Arc<Vec<u8>>>,
    cached_blur: Option<BackgroundFrame>,
    cached_blur_strength: u8,
    blur_frame: u8,
    mask_x: Vec<(usize, usize, u32)>,
    mask_y: Vec<(usize, usize, u32)>,
    background_x: Vec<(usize, usize, u32)>,
    background_y: Vec<(usize, usize, u32)>,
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
            cached_image_key: 0,
            cached_image: None,
            cached_blur: None,
            cached_blur_strength: 0,
            blur_frame: 0,
            mask_x: interpolation_map(width as usize, INFERENCE_WIDTH),
            mask_y: interpolation_map(height as usize, INFERENCE_HEIGHT),
            background_x: Vec::new(),
            background_y: Vec::new(),
        }
    }

    fn compose(
        &mut self,
        foreground: &[u8],
        mask: Option<&Mask>,
        settings: &NativeEffectSettings,
    ) -> Vec<u8> {
        let tone = tone_lut(settings.brightness, settings.contrast);
        let Some(mask) = mask else {
            let mut output = if settings.mirror_camera {
                mirror_rgba(foreground, self.width as usize)
            } else {
                foreground.to_vec()
            };
            apply_tone(&mut output, &tone);
            return output;
        };
        let background = self.background(foreground, settings);
        let mut output = vec![0_u8; foreground.len()];
        let width = self.width as usize;
        output
            .par_chunks_mut(width * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let (y0, y1, fy) = self.mask_y[y];
                for x in 0..width {
                    let foreground_x = if settings.mirror_camera {
                        width - 1 - x
                    } else {
                        x
                    };
                    let background_x = match &settings.background {
                        BackgroundSource::Blur if settings.mirror_camera => width - 1 - x,
                        BackgroundSource::Image(_) if settings.mirror_background => width - 1 - x,
                        _ => x,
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
                        let mixed = ((foreground[source_index + channel] as u16 * alpha
                            + background_value as u16 * (255 - alpha))
                            / 255) as u8;
                        row[index + channel] = tone[mixed as usize];
                    }
                    row[index + 3] = 255;
                }
            });
        output
    }

    fn background(&mut self, frame: &[u8], settings: &NativeEffectSettings) -> BackgroundFrame {
        match &settings.background {
            BackgroundSource::Transparent => BackgroundFrame {
                pixels: Arc::new(vec![0; frame.len()]),
                width: self.width as usize,
                height: self.height as usize,
            },
            BackgroundSource::Color(color) => BackgroundFrame {
                pixels: Arc::new(
                    color
                        .iter()
                        .copied()
                        .chain([255])
                        .cycle()
                        .take(frame.len())
                        .collect(),
                ),
                width: self.width as usize,
                height: self.height as usize,
            },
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
                let source = RgbaImage::from_raw(self.width, self.height, frame.to_vec())
                    .unwrap_or_else(|| RgbaImage::new(self.width, self.height));
                let small = image::imageops::resize(
                    &source,
                    small_width,
                    small_height,
                    FilterType::Triangle,
                );
                let blurred = BackgroundFrame {
                    pixels: Arc::new(small.into_raw()),
                    width: small_width as usize,
                    height: small_height as usize,
                };
                self.background_x = interpolation_map(self.width as usize, blurred.width);
                self.background_y = interpolation_map(self.height as usize, blurred.height);
                self.cached_blur = Some(blurred.clone());
                self.cached_blur_strength = settings.blur_strength;
                blurred
            }
            BackgroundSource::Image(image) => {
                let key = Arc::as_ptr(image) as usize;
                if self.cached_image_key != key {
                    self.cached_image = Some(Arc::new(
                        image::imageops::resize(
                            image.as_ref(),
                            self.width,
                            self.height,
                            FilterType::Lanczos3,
                        )
                        .into_raw(),
                    ));
                    self.cached_image_key = key;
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
        }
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

fn mirror_rgba(frame: &[u8], width: usize) -> Vec<u8> {
    let row_bytes = width * 4;
    let mut mirrored = vec![0_u8; frame.len()];
    mirrored
        .par_chunks_mut(row_bytes)
        .zip(frame.par_chunks(row_bytes))
        .for_each(|(target, source)| {
            for x in 0..width {
                let source_index = (width - 1 - x) * 4;
                target[x * 4..x * 4 + 4].copy_from_slice(&source[source_index..source_index + 4]);
            }
        });
    mirrored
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
