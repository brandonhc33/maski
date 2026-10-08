//! Fondo de video: un hilo lee frames RGBA de FFmpeg al ritmo del video y
//! publica sólo el último. El compositor nunca espera al decodificador.
use crate::{ffmpeg_stderr::FfmpegCapture, frame_pool::FramePool};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Extensión de la carpeta de un video en la biblioteca.
pub(crate) const VIDEO_EXTENSION: &str = "video";
const MANIFEST: &str = "video.json";

/// `video.json`: el video normalizado en una o más resoluciones.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VideoManifest {
    pub fps: f64,
    pub duration_seconds: f64,
    pub variants: Vec<ManifestVariant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ManifestVariant {
    pub width: u32,
    pub height: u32,
    pub file: String,
}

/// Video normalizado de la biblioteca. Los ajustes se reconstruyen con cada
/// cambio de opciones, así que el reproductor compara por valor y no reinicia
/// FFmpeg al mover un slider.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoSource {
    /// Ordenadas de menor a mayor altura.
    pub variants: Vec<VideoVariant>,
    pub fps: f64,
    pub preferred_height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoVariant {
    pub height: u32,
    pub path: PathBuf,
}

impl VideoSource {
    /// Lee `video.json` de la carpeta del video y comprueba que cada variante
    /// sea un archivo propio de esa carpeta.
    pub(crate) fn load(directory: &Path) -> Result<Self, String> {
        let manifest: VideoManifest = serde_json::from_slice(
            &fs::read(directory.join(MANIFEST))
                .map_err(|error| format!("No se pudo abrir el video: {error}"))?,
        )
        .map_err(|error| format!("El video tiene un manifiesto inválido: {error}"))?;
        if !(manifest.fps.is_finite() && manifest.fps > 0.0 && manifest.fps <= 120.0) {
            return Err(format!("El video declara FPS inválidos: {}", manifest.fps));
        }
        let mut variants = manifest
            .variants
            .iter()
            .map(|variant| {
                let file = Path::new(&variant.file);
                let path = directory.join(file);
                if variant.height == 0
                    || variant.width == 0
                    || file.file_name().is_none_or(|name| name != file.as_os_str())
                    || !path.is_file()
                {
                    return Err(format!("Falta la variante {} del video", variant.file));
                }
                Ok(VideoVariant {
                    height: variant.height,
                    path,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if variants.is_empty() {
            return Err("El video no tiene variantes".into());
        }
        variants.sort_by_key(|variant| variant.height);
        Ok(Self {
            variants,
            fps: manifest.fps,
            preferred_height: None,
        })
    }

    /// La variante más pequeña que cubre la salida o, si ninguna llega, la
    /// mayor: se reduce en lugar de ampliar siempre que se pueda.
    pub(crate) fn variant_for(&self, height: u32) -> &VideoVariant {
        if let Some(preferred) = self.preferred_height {
            let file = format!("{preferred}.mp4");
            if let Some(variant) = self.variants.iter().find(|variant| {
                variant
                    .path
                    .file_name()
                    .is_some_and(|name| name == file.as_str())
            }) {
                return variant;
            }
        }
        let height = self.preferred_height.unwrap_or(height);
        self.variants
            .iter()
            .find(|variant| variant.height >= height)
            .or_else(|| self.variants.last())
            .expect("VideoSource siempre tiene variantes")
    }
}

/// Slots RGBA: el último publicado, el que retiene la composición en curso y
/// el que se está leyendo.
const FRAME_SLOTS: usize = 3;

pub(crate) struct VideoPlayer {
    source: VideoSource,
    size: (u32, u32),
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Arc<Vec<u8>>>>>,
    process: Option<FfmpegCapture>,
    reader: Option<JoinHandle<()>>,
}

impl VideoPlayer {
    /// Lanza FFmpeg en bucle con recorte *cover* al tamaño de salida. Un error
    /// al iniciar queda en el diagnóstico y el compositor sigue con un fondo
    /// liso: el fondo nunca detiene la cámara virtual.
    pub(crate) fn start(source: VideoSource, width: u32, height: u32) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        let mut player = Self {
            source,
            size: (width, height),
            stop,
            latest,
            process: None,
            reader: None,
        };
        if let Err(error) = player.spawn() {
            crate::diagnostics::record_error(&format!("Fondo de video: {error}"));
        }
        player
    }

    fn spawn(&mut self) -> Result<(), String> {
        let (width, height) = self.size;
        if !(self.source.fps.is_finite() && self.source.fps > 0.0) {
            return Err(format!("FPS inválidos: {}", self.source.fps));
        }
        let filter = format!(
            "scale={width}:{height}:force_original_aspect_ratio=increase:flags=bilinear,crop={width}:{height},format=rgba"
        );
        let path = &self.source.variant_for(height).path;
        let mut child = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(["-stream_loop", "-1", "-i"])
            .arg(path)
            .args(["-an", "-vf", &filter, "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => {
                    "los fondos de video necesitan FFmpeg instalado y en PATH".to_string()
                }
                _ => format!("no se pudo iniciar FFmpeg: {error}"),
            })?;
        let stdout = child.stdout.take();
        let process = FfmpegCapture::new(child)?;
        let stdout = stdout.ok_or("FFmpeg no expuso stdout")?;
        let frame_bytes = width as usize * height as usize * 4;
        let interval = Duration::from_secs_f64(1.0 / self.source.fps);
        let stop = Arc::clone(&self.stop);
        let latest = Arc::clone(&self.latest);
        let reader = thread::Builder::new()
            .name("maski-video-background".into())
            .spawn(move || read_frames(stdout, frame_bytes, interval, &stop, &latest))
            .map_err(|error| format!("no se pudo crear el hilo del video: {error}"))?;
        self.process = Some(process);
        self.reader = Some(reader);
        Ok(())
    }

    pub(crate) fn plays(&self, source: &VideoSource, width: u32, height: u32) -> bool {
        self.source == *source && self.size == (width, height)
    }

    /// Último frame decodificado, sin bloquear. `None` hasta el primero o si
    /// FFmpeg falló.
    pub(crate) fn latest(&self) -> Option<Arc<Vec<u8>>> {
        self.latest.lock().ok().and_then(|latest| latest.clone())
    }
}

fn read_frames(
    mut stdout: ChildStdout,
    frame_bytes: usize,
    interval: Duration,
    stop: &AtomicBool,
    latest: &Mutex<Option<Arc<Vec<u8>>>>,
) {
    let mut pool = FramePool::new(FRAME_SLOTS, frame_bytes);
    let mut deadline = Instant::now();
    while !stop.load(Ordering::Acquire) {
        // Con los tres slots prestados (no debería ocurrir) se espera a que la
        // composición suelte uno en lugar de asignar otro.
        let Some(slot) = pool.acquire() else {
            thread::sleep(Duration::from_millis(2));
            continue;
        };
        let buffer = Arc::get_mut(slot).expect("el pool entrega slots sin lectores");
        if stdout.read_exact(buffer).is_err() {
            // EOF al detener (se mata FFmpeg) o fallo de decodificación; el
            // stderr del proceso lo recoge Drop.
            break;
        }
        // El pipe frena a FFmpeg: decodifica a lo sumo un frame por delante.
        let now = Instant::now();
        if deadline > now {
            thread::sleep(deadline - now);
        } else if now - deadline > interval {
            // Tras un retraso se retoma el ritmo en lugar de recuperar frames.
            deadline = now;
        }
        deadline += interval;
        if let Ok(mut latest) = latest.lock() {
            *latest = Some(Arc::clone(slot));
        }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Matar FFmpeg cierra stdout y despierta la lectura bloqueada.
        let error = self.process.take().and_then(|mut process| {
            let exited_on_its_own = process.has_exited();
            let tail = process.finish();
            tail.filter(|_| exited_on_its_own)
        });
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(error) = error {
            crate::diagnostics::record_error(&format!("Fondo de video: {error}"));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs, path::Path};

    pub(crate) fn ffmpeg_available() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Video H.264 corto: la primera mitad roja y la segunda azul, para
    /// distinguir el avance y el bucle.
    pub(crate) fn write_test_video(path: &Path, width: u32, height: u32, fps: u32, frames: u32) {
        let half = frames as f64 / fps as f64 / 2.0;
        let status = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg(format!("color=c=red:s={width}x{height}:r={fps}:d={half}"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("color=c=blue:s={width}x{height}:r={fps}:d={half}"))
            .args(["-filter_complex", "[0][1]concat=n=2:v=1", "-c:v", "libx264"])
            .args(["-pix_fmt", "yuv420p", "-g", "1"])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    struct TempDirectory(PathBuf);
    impl TempDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("maski-video-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn single(path: PathBuf, fps: f64) -> VideoSource {
        VideoSource {
            variants: vec![VideoVariant { height: 720, path }],
            fps,
            preferred_height: None,
        }
    }

    fn wait_for(player: &VideoPlayer, mut condition: impl FnMut(&[u8]) -> bool) -> Arc<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(frame) = player.latest()
                && condition(&frame)
            {
                return frame;
            }
            assert!(
                Instant::now() < deadline,
                "el video no publicó el frame esperado"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn is_red(frame: &[u8]) -> bool {
        frame
            .chunks_exact(4)
            .all(|pixel| pixel[0] > 200 && pixel[2] < 60 && pixel[3] == 255)
    }

    fn is_blue(frame: &[u8]) -> bool {
        frame
            .chunks_exact(4)
            .all(|pixel| pixel[2] > 200 && pixel[0] < 60 && pixel[3] == 255)
    }

    #[test]
    fn publishes_covered_frames_at_the_video_rate_and_loops() {
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new("loop");
        let path = directory.0.join("fondo.mp4");
        // 0,4 s a 30 FPS: 6 frames rojos y 6 azules.
        write_test_video(&path, 64, 36, 30, 12);
        let source = single(path, 30.0);
        let player = VideoPlayer::start(source.clone(), 32, 32);
        assert!(player.plays(&source, 32, 32));
        assert!(!player.plays(&source, 64, 36));
        let first = wait_for(&player, |_| true);
        // Recorte cover: el destino cuadrado se llena sin franjas.
        assert_eq!(first.len(), 32 * 32 * 4);
        let started = Instant::now();
        wait_for(&player, is_red);
        wait_for(&player, is_blue);
        // Vuelve al rojo: el bucle continúa tras el final del archivo.
        wait_for(&player, is_red);
        // Con 12 frames a 30 FPS, rojo → azul → rojo tarda al menos ~0,2 s:
        // FFmpeg no se adelanta al ritmo del video.
        assert!(
            started.elapsed() >= Duration::from_millis(150),
            "{:?}",
            started.elapsed()
        );
        // Consultar el último frame no espera al decodificador.
        let query = Instant::now();
        for _ in 0..1000 {
            assert!(player.latest().is_some());
        }
        assert!(query.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn stopping_reaps_ffmpeg_and_invalid_files_leave_no_frames() {
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new("errors");
        let path = directory.0.join("fondo.mp4");
        write_test_video(&path, 16, 16, 30, 4);
        let player = VideoPlayer::start(single(path, 30.0), 16, 16);
        wait_for(&player, |_| true);
        let reader_running = player
            .reader
            .as_ref()
            .is_some_and(|reader| !reader.is_finished());
        assert!(reader_running);
        let dropped = Instant::now();
        drop(player);
        assert!(dropped.elapsed() < Duration::from_secs(2));

        let corrupt = directory.0.join("corrupto.mp4");
        fs::write(&corrupt, b"no es un video").unwrap();
        let player = VideoPlayer::start(single(corrupt, 30.0), 16, 16);
        thread::sleep(Duration::from_millis(300));
        assert!(player.latest().is_none());
        drop(player);
        let invalid = VideoPlayer::start(single(directory.0.join("fondo.mp4"), 0.0), 16, 16);
        assert!(invalid.process.is_none() && invalid.latest().is_none());
    }

    #[test]
    fn loads_manifest_variants_and_prefers_the_smallest_that_covers_the_output() {
        let directory = TempDirectory::new("manifest");
        for file in ["720.mp4", "1080.mp4"] {
            fs::write(directory.0.join(file), b"video").unwrap();
        }
        let manifest = |variants: &str, fps: f64| {
            fs::write(
                directory.0.join(MANIFEST),
                format!(r#"{{"fps":{fps},"durationSeconds":4.0,"variants":[{variants}]}}"#),
            )
            .unwrap();
        };
        manifest(
            r#"{"width":1920,"height":1080,"file":"1080.mp4"},{"width":1280,"height":720,"file":"720.mp4"}"#,
            29.97,
        );
        let mut source = VideoSource::load(&directory.0).unwrap();
        assert_eq!(source.fps, 29.97);
        let heights: Vec<_> = source
            .variants
            .iter()
            .map(|variant| variant.height)
            .collect();
        assert_eq!(heights, [720, 1080]);
        assert!(source.variant_for(480).path.ends_with("720.mp4"));
        assert!(source.variant_for(720).path.ends_with("720.mp4"));
        assert!(source.variant_for(1080).path.ends_with("1080.mp4"));
        // Sin una variante suficiente se usa la mayor.
        assert!(source.variant_for(2160).path.ends_with("1080.mp4"));

        source.preferred_height = Some(720);
        assert!(source.variant_for(1080).path.ends_with("720.mp4"));
        source.preferred_height = Some(1080);
        assert!(source.variant_for(480).path.ends_with("1080.mp4"));
        // Una variante panorámica mide menos que la altura de su caja máxima.
        source.variants[0].height = 400;
        source.variants[1].height = 600;
        source.preferred_height = Some(720);
        assert!(source.variant_for(1080).path.ends_with("720.mp4"));

        for (variants, fps) in [
            (r#"{"width":1280,"height":720,"file":"720.mp4"}"#, 0.0),
            (r#"{"width":1280,"height":720,"file":"falta.mp4"}"#, 30.0),
            (r#"{"width":1280,"height":720,"file":"../720.mp4"}"#, 30.0),
            (r#"{"width":1280,"height":0,"file":"720.mp4"}"#, 30.0),
            ("", 30.0),
        ] {
            manifest(variants, fps);
            assert!(VideoSource::load(&directory.0).is_err(), "{variants} {fps}");
        }
        fs::write(directory.0.join(MANIFEST), b"{").unwrap();
        assert!(VideoSource::load(&directory.0).is_err());
    }
}
