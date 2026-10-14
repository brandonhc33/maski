//! Normaliza videos importados con FFmpeg: H.264 sin audio, a lo sumo 30 FPS,
//! en variantes de hasta 1280×720, 1920×1080 y resolución de origen
//! cuando supera Full HD. Usa CRF 18 para conservar el detalle y decodifica
//! el original una sola vez para todas las variantes.
use crate::{
    background_video::{ManifestVariant, VideoManifest},
    ffmpeg_stderr::FfmpegCapture,
};
use image::RgbaImage;
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
};

pub(crate) const MAX_VIDEO_BYTES: u64 = 200 * 1024 * 1024;
pub(crate) const MAX_VIDEO_SECONDS: f64 = 60.0;
const MAX_FPS: f64 = 30.0;
/// Caja máxima de cada variante y su archivo. La segunda sólo se genera si el
/// original supera la primera.
const VARIANTS: [(u32, u32, &str); 3] = [
    (1280, 720, "720.mp4"),
    (1920, 1080, "1080.mp4"),
    (16_384, 16_384, "original.mp4"),
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Probe {
    pub width: u32,
    pub height: u32,
    pub duration_seconds: f64,
    pub fps: f64,
}

fn missing_ffmpeg(program: &str, error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => format!(
            "Importar videos necesita FFmpeg ({program}) instalado y en PATH. Instala FFmpeg e inténtalo de nuevo."
        ),
        _ => format!("No se pudo iniciar {program}: {error}"),
    }
}

/// `30000/1001` → 29,97. `0/0` o valores absurdos no cuentan.
fn parse_rate(rate: &str) -> Option<f64> {
    let (numerator, denominator) = rate.split_once('/').unwrap_or((rate, "1"));
    let value = numerator.trim().parse::<f64>().ok()? / denominator.trim().parse::<f64>().ok()?;
    (value.is_finite() && value > 0.0 && value <= 1000.0).then_some(value)
}

/// Primer flujo de video y duración del contenedor (o del flujo).
pub(crate) fn probe(path: &Path) -> Result<Probe, String> {
    let mut command = Command::new("ffprobe");
    maski_linux::prevent_descriptor_inheritance(&mut command);
    let output = command
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .args([
            "stream=codec_name,width,height,avg_frame_rate,r_frame_rate,duration:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| missing_ffmpeg("ffprobe", error))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "El archivo no es un video válido: {}",
            detail.trim()
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("ffprobe devolvió datos inválidos: {error}"))?;
    let stream = value
        .get("streams")
        .and_then(|streams| streams.get(0))
        .ok_or("El archivo no contiene video")?;
    let dimension = |key| {
        stream
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .filter(|value| *value > 0 && *value <= 16_384)
            .map(|value| value as u32)
    };
    let (Some(width), Some(height)) = (dimension("width"), dimension("height")) else {
        return Err("El video no declara sus dimensiones".into());
    };
    let text = |object: &serde_json::Value, key| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let animation = matches!(
        stream.get("codec_name").and_then(serde_json::Value::as_str),
        Some("gif" | "webp" | "webp_anim")
    );
    let duration_seconds = value
        .get("format")
        .and_then(|format| text(format, "duration"))
        .or_else(|| text(stream, "duration"))
        .and_then(|duration| duration.parse::<f64>().ok())
        .filter(|duration| duration.is_finite() && *duration > 0.0);
    // WebP animado no siempre publica duración del flujo o contenedor.
    // Los paquetes declaran los retrasos reales de cada frame. Se leen en
    // streaming y se interrumpe el sondeo en cuanto supera el límite.
    let duration_seconds = match duration_seconds {
        Some(duration) => duration,
        None if animation => animation_duration(path).map_err(|error| {
            if stream.get("codec_name").and_then(serde_json::Value::as_str) == Some("webp") {
                format!("WebP animado necesita una versión de FFmpeg con soporte de animaciones WebP. Actualiza FFmpeg e inténtalo de nuevo: {error}")
            } else { error }
        })?,
        None => return Err("No se pudo determinar la duración del video".into()),
    };
    // Sin tasa fiable se asume el máximo: FFmpeg duplica o descarta frames.
    let fps = if animation {
        MAX_FPS
    } else {
        text(stream, "avg_frame_rate")
            .as_deref()
            .and_then(parse_rate)
            .or_else(|| text(stream, "r_frame_rate").as_deref().and_then(parse_rate))
            .unwrap_or(MAX_FPS)
    };
    Ok(Probe {
        width,
        height,
        duration_seconds,
        fps,
    })
}

fn animation_duration(path: &Path) -> Result<f64, String> {
    let mut command = Command::new("ffprobe");
    maski_linux::prevent_descriptor_inheritance(&mut command);
    let mut child = command
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=duration_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| missing_ffmpeg("ffprobe", error))?;
    let stdout = child.stdout.take().ok_or("ffprobe no expuso stdout")?;
    let mut process = FfmpegCapture::new(child)?;
    let mut duration = 0.0;
    for line in BufReader::new(stdout).lines() {
        let line =
            line.map_err(|error| format!("No se pudo leer la duración de la animación: {error}"))?;
        let delay = line
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|delay| delay.is_finite() && *delay > 0.0)
            .ok_or("La animación no declara la duración de sus frames")?;
        duration += delay;
        if duration > MAX_VIDEO_SECONDS + 0.5 {
            return Ok(duration);
        }
    }
    if !process.wait().is_ok_and(|status| status.success()) || duration == 0.0 {
        return Err(format!(
            "No se pudo determinar la duración de la animación: {}",
            process.finish().unwrap_or_default()
        ));
    }
    Ok(duration)
}

/// Rechaza lo que supera los límites antes de gastar tiempo en codificar.
pub(crate) fn validate(probe: &Probe) -> Result<(), String> {
    // Margen de medio segundo para contenedores que redondean la duración.
    if probe.duration_seconds > MAX_VIDEO_SECONDS + 0.5 {
        return Err(format!(
            "El video dura {:.0} s; el máximo es {MAX_VIDEO_SECONDS:.0} s",
            probe.duration_seconds
        ));
    }
    Ok(())
}

/// Variantes sin ampliar: 720p, 1080p y resolución de origen si supera Full HD.
fn planned_variants(probe: &Probe) -> &'static [(u32, u32, &'static str)] {
    if probe.width > VARIANTS[1].0 || probe.height > VARIANTS[1].1 {
        &VARIANTS
    } else if probe.width > VARIANTS[0].0 || probe.height > VARIANTS[0].1 {
        &VARIANTS[..2]
    } else {
        &VARIANTS[..1]
    }
}

/// Normaliza `source` dentro de `directory` (que debe existir y estar vacío)
/// e informa la fracción completada. Devuelve el manifiesto con las
/// dimensiones reales de cada variante.
pub(crate) fn normalize(
    source: &Path,
    directory: &Path,
    probe: &Probe,
    mut progress: impl FnMut(f64),
) -> Result<VideoManifest, String> {
    validate(probe)?;
    let fps = probe.fps.min(MAX_FPS);
    let variants = planned_variants(probe);
    let fps_text = format!("{fps:.6}");
    let gop = (fps * 2.0).round().max(1.0).to_string();
    let mut graph = format!("[0:v:0]fps={fps_text},split={}", variants.len());
    for index in 0..variants.len() {
        graph.push_str(&format!("[s{index}]"));
    }
    for (index, (width, height, _)) in variants.iter().enumerate() {
        // Ajusta dentro de la caja sin ampliar ni recortar: la proporción
        // original se conserva y el compositor hace el *cover* a la salida.
        graph.push_str(&format!(
            ";[s{index}]scale=w='min({width},iw)':h='min({height},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos,setsar=1,format=yuv420p[v{index}]"
        ));
    }
    let mut command = Command::new("ffmpeg");
    maski_linux::prevent_descriptor_inheritance(&mut command);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-progress", "pipe:1", "-nostats", "-i"])
        .arg(source)
        .args(["-filter_complex_threads", "2", "-filter_complex", &graph]);
    for (index, (_, _, file)) in variants.iter().enumerate() {
        command
            .args(["-map", &format!("[v{index}]"), "-an", "-sn", "-dn"])
            .args([
                "-c:v", "libx264", "-threads", "4", "-preset", "veryfast", "-crf", "18", "-t", "60",
            ])
            .args(["-g", &gop, "-movflags", "+faststart", "-map_metadata", "-1"])
            .arg(directory.join(file));
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| missing_ffmpeg("ffmpeg", error))?;
    let stdout = child.stdout.take();
    let mut process = FfmpegCapture::new(child)?;
    if let Some(stdout) = stdout {
        // `out_time_us` avanza con la salida; `progress=end` marca el final.
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(microseconds) = line
                .strip_prefix("out_time_us=")
                .and_then(|value| value.parse::<f64>().ok())
            {
                progress((microseconds / 1e6 / probe.duration_seconds).clamp(0.0, 1.0));
            }
        }
    }
    let status = process.wait();
    if !status.is_ok_and(|status| status.success()) {
        let detail = process.finish().unwrap_or_default();
        return Err(format!("FFmpeg no pudo normalizar el video: {detail}")
            .trim_end_matches(": ")
            .to_string());
    }
    let mut manifest = VideoManifest {
        fps,
        duration_seconds: probe.duration_seconds.min(MAX_VIDEO_SECONDS),
        variants: Vec::new(),
    };
    for (_, _, file) in variants {
        let encoded = self::probe(&directory.join(file))?;
        manifest.variants.push(ManifestVariant {
            width: encoded.width,
            height: encoded.height,
            file: (*file).into(),
        });
    }
    progress(1.0);
    Ok(manifest)
}

/// Primer frame del video en RGBA a su tamaño, para la miniatura.
pub(crate) fn first_frame(path: &Path, width: u32, height: u32) -> Result<RgbaImage, String> {
    let mut command = Command::new("ffmpeg");
    maski_linux::prevent_descriptor_inheritance(&mut command);
    let output = command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-an",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
        ])
        .args(["-s", &format!("{width}x{height}"), "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| missing_ffmpeg("ffmpeg", error))?;
    if !output.status.success() {
        return Err(format!(
            "No se pudo leer el primer frame: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    RgbaImage::from_raw(width, height, output.stdout)
        .ok_or_else(|| "El primer frame del video está incompleto".into())
}

/// Copia `reader` en `writer` sin superar `limit` bytes en total.
pub(crate) fn copy_limited(
    reader: &mut impl Read,
    writer: &mut impl io::Write,
    already: u64,
    limit: u64,
) -> Result<u64, String> {
    let mut copied = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|error| format!("No se pudo leer el video: {error}"))?;
        if count == 0 {
            return Ok(copied);
        }
        copied += count as u64;
        if already.saturating_add(copied) > limit {
            return Err(format!(
                "El video supera el máximo de {} MB",
                limit / 1024 / 1024
            ));
        }
        writer
            .write_all(&buffer[..count])
            .map_err(|error| format!("No se pudo copiar el video a Maski: {error}"))?;
    }
}

/// Los ids caben en un número entero de JavaScript y nunca forman una ruta.
fn upload_path(directory: &Path, id: u64) -> Result<std::path::PathBuf, String> {
    if id == 0 || id > 9_007_199_254_740_991 {
        return Err("Identificador de subida inválido".into());
    }
    Ok(directory.join("uploads").join(format!("{id}.part")))
}

pub(crate) fn begin_upload(directory: &Path) -> Result<u64, String> {
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let uploads = directory.join("uploads");
    fs::create_dir_all(&uploads)
        .map_err(|error| format!("No se pudo preparar la subida: {error}"))?;
    for entry in fs::read_dir(&uploads)
        .map_err(|error| error.to_string())?
        .flatten()
    {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "part")
            && entry
                .metadata()
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(24 * 60 * 60))
        {
            let _ = fs::remove_file(path);
        }
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis() as u64;
    loop {
        let previous = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
                Some(timestamp.max(previous + 1))
            })
            .unwrap();
        let id = timestamp.max(previous + 1);
        let path = upload_path(directory, id)?;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(_) => return Ok(id),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("No se pudo crear la subida: {error}")),
        }
    }
}

/// El comando serializa esta operación: offset y tamaño se validan antes de
/// escribir para que un reintento o un fragmento excesivo no altere el archivo.
pub(crate) fn append_upload(
    directory: &Path,
    id: u64,
    offset: u64,
    bytes: &[u8],
) -> Result<(), String> {
    let path = upload_path(directory, id)?;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .map_err(|error| format!("No se pudo abrir la subida: {error}"))?;
    let length = file.metadata().map_err(|error| error.to_string())?.len();
    if offset != length {
        return Err(format!("Offset de subida inválido: se esperaba {length}"));
    }
    if bytes.is_empty() || length.saturating_add(bytes.len() as u64) > MAX_VIDEO_BYTES {
        return Err("El video debe pesar entre 1 byte y 200 MB".into());
    }
    if let Err(error) = copy_limited(&mut &bytes[..], &mut file, length, MAX_VIDEO_BYTES) {
        let _ = file.set_len(length);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn cancel_upload(directory: &Path, id: u64) -> Result<(), String> {
    match std::fs::remove_file(upload_path(directory, id)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("No se pudo retirar la subida: {error}")),
    }
}

/// Retira la subida de los fragmentos aceptados mientras se normaliza.
pub(crate) fn claim_upload(directory: &Path, id: u64) -> Result<std::path::PathBuf, String> {
    let path = upload_path(directory, id)?;
    let claimed = path.with_extension("processing");
    std::fs::rename(&path, &claimed)
        .map_err(|error| format!("No se pudo terminar la subida: {error}"))?;
    Ok(claimed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background_video::tests::ffmpeg_available;
    use std::{fs, path::PathBuf};

    struct TempDirectory(PathBuf);
    impl TempDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("maski-import-{name}-{}", std::process::id()));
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

    /// Video con audio para comprobar que se descarta.
    fn source_video(path: &Path, size: &str, rate: &str, seconds: f64) {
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
            .arg(format!("testsrc2=s={size}:r={rate}:d={seconds}"))
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=d={seconds}"))
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .args(["-c:a", "aac", "-shortest"])
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn audio_streams(path: &Path) -> String {
        let output = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "a", "-show_entries"])
            .args(["stream=index", "-of", "csv=p=0"])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn upload_offsets_limit_and_claim_do_not_corrupt_accepted_bytes() {
        let directory = TempDirectory::new("chunks");
        let id = begin_upload(&directory.0).unwrap();
        assert!(id <= 9_007_199_254_740_991);
        assert_ne!(id, begin_upload(&directory.0).unwrap());
        append_upload(&directory.0, id, 0, b"primero").unwrap();
        assert!(append_upload(&directory.0, id, 0, b"reintento").is_err());
        assert!(append_upload(&directory.0, id, 8, b"hueco").is_err());
        assert!(append_upload(&directory.0, id, 7, b"").is_err());
        append_upload(&directory.0, id, 7, b"segundo").unwrap();
        let path = upload_path(&directory.0, id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"primerosegundo");
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(MAX_VIDEO_BYTES - 1).unwrap();
        assert!(append_upload(&directory.0, id, MAX_VIDEO_BYTES - 1, &[1, 2]).is_err());
        assert_eq!(file.metadata().unwrap().len(), MAX_VIDEO_BYTES - 1);
        append_upload(&directory.0, id, MAX_VIDEO_BYTES - 1, &[1]).unwrap();
        assert!(append_upload(&directory.0, id, MAX_VIDEO_BYTES, &[2]).is_err());
        let claimed = claim_upload(&directory.0, id).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::metadata(claimed).unwrap().len(), MAX_VIDEO_BYTES);
        assert!(append_upload(&directory.0, id, MAX_VIDEO_BYTES, &[3]).is_err());
        assert!(claim_upload(&directory.0, id).is_err());
        assert!(upload_path(&directory.0, 0).is_err());
        assert!(upload_path(&directory.0, u64::MAX).is_err());
        let abandoned = begin_upload(&directory.0).unwrap();
        append_upload(&directory.0, abandoned, 0, b"fragmento").unwrap();
        cancel_upload(&directory.0, abandoned).unwrap();
        cancel_upload(&directory.0, abandoned).unwrap();
        assert!(!upload_path(&directory.0, abandoned).unwrap().exists());
    }

    #[test]
    fn removes_only_stale_partial_uploads() {
        let directory = TempDirectory::new("stale");
        let id = begin_upload(&directory.0).unwrap();
        let old = upload_path(&directory.0, id).unwrap();
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60),
            )
            .unwrap();
        let current = begin_upload(&directory.0).unwrap();
        assert!(!old.exists());
        assert!(upload_path(&directory.0, current).unwrap().is_file());
    }

    #[test]
    fn parses_frame_rates() {
        assert!((parse_rate("30000/1001").unwrap() - 29.97).abs() < 0.01);
        assert_eq!(parse_rate("25"), Some(25.0));
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("x"), None);
    }

    #[test]
    fn preserves_source_resolution_alongside_smaller_variants_without_audio() {
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new("large");
        let source = directory.0.join("original.mp4");
        // 2560×1440 a 60 FPS: se conserva la resolución de origen a 30 FPS.
        source_video(&source, "2560x1440", "60", 1.0);
        let probe = probe(&source).unwrap();
        assert_eq!((probe.width, probe.height, probe.fps), (2560, 1440, 60.0));
        let output = directory.0.join("normalizado");
        fs::create_dir(&output).unwrap();
        let mut reported = Vec::new();
        let manifest =
            normalize(&source, &output, &probe, |fraction| reported.push(fraction)).unwrap();
        assert_eq!(manifest.fps, 30.0);
        let sizes: Vec<_> = manifest
            .variants
            .iter()
            .map(|variant| (variant.width, variant.height, variant.file.as_str()))
            .collect();
        assert_eq!(
            sizes,
            [
                (1280, 720, "720.mp4"),
                (1920, 1080, "1080.mp4"),
                (2560, 1440, "original.mp4")
            ]
        );
        assert_eq!(reported.last(), Some(&1.0));
        assert!(reported.windows(2).all(|pair| pair[0] <= pair[1]));
        for variant in &manifest.variants {
            let path = output.join(&variant.file);
            assert_eq!(audio_streams(&path), "");
            let encoded = self::probe(&path).unwrap();
            assert!((encoded.fps - 30.0).abs() < 0.01, "{encoded:?}");
        }
        let frame = first_frame(&output.join("720.mp4"), 1280, 720).unwrap();
        assert_eq!(frame.dimensions(), (1280, 720));
    }

    #[test]
    fn keeps_small_and_portrait_videos_without_upscaling_or_cropping() {
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new("small");
        for (size, expected) in [("640x360", (640, 360)), ("1080x1920", (406, 720))] {
            let source = directory.0.join(format!("{size}.mp4"));
            source_video(&source, size, "24", 0.5);
            let probe = probe(&source).unwrap();
            let output = directory.0.join(format!("{size}-salida"));
            fs::create_dir(&output).unwrap();
            let manifest = normalize(&source, &output, &probe, |_| {}).unwrap();
            assert_eq!(
                manifest.variants.len(),
                if size == "640x360" { 1 } else { 3 }
            );
            let first = &manifest.variants[0];
            assert_eq!((first.width, first.height), expected, "{size}");
            assert_eq!(manifest.fps, 24.0);
        }
    }

    #[test]
    fn normalizes_gif_and_animated_webp_with_variable_frame_delays() {
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new("animations");
        for extension in ["gif", "webp"] {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../tests/fixtures/variable-delays.{extension}"));
            let metadata = match probe(&source) {
                Ok(metadata) => metadata,
                Err(error) if extension == "webp" && error.contains("Actualiza FFmpeg") => {
                    // Distribuciones con FFmpeg antiguo: el GIF se verifica;
                    // WebP debe pedir actualizar en vez de importar sólo su primer frame.
                    continue;
                }
                Err(error) => panic!("{extension}: {error}"),
            };
            assert_eq!((metadata.width, metadata.height), (64, 36));
            assert!(
                (metadata.duration_seconds - 0.6).abs() < 0.001,
                "{metadata:?}"
            );
            let output = directory.0.join(extension);
            fs::create_dir(&output).unwrap();
            let manifest = normalize(&source, &output, &metadata, |_| {}).unwrap();
            assert_eq!(manifest.fps, 30.0);
            assert_eq!(manifest.variants.len(), 1);
            let encoded = output.join("720.mp4");
            let actual = probe(&encoded).unwrap();
            assert!((actual.duration_seconds - 0.6).abs() < 0.04, "{actual:?}");
            assert_eq!(audio_streams(&encoded), "");
            // Colores a 0, 0,2 y 0,5 s: respeta retrasos 100/300/200 ms.
            for (time, channel) in [("0", 0), ("0.2", 2), ("0.5", 1)] {
                let frame = Command::new("ffmpeg")
                    .args(["-v", "error", "-ss", time, "-i"])
                    .arg(&encoded)
                    .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
                    .output()
                    .unwrap();
                assert!(frame.status.success());
                assert!(
                    frame.stdout[channel] > 90,
                    "{extension} t={time}: {:?}",
                    &frame.stdout[..4]
                );
                assert!(frame.stdout[(channel + 1) % 3] < 60);
                assert!(frame.stdout[(channel + 2) % 3] < 60);
            }
        }
    }

    #[test]
    fn rejects_long_or_invalid_videos_before_encoding() {
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new("invalid");
        let long = directory.0.join("largo.mp4");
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
            .args([
                "color=s=16x16:r=1:d=62",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
            ])
            .arg(&long)
            .status()
            .unwrap();
        assert!(status.success());
        let probe = probe(&long).unwrap();
        let output = directory.0.join("salida");
        fs::create_dir(&output).unwrap();
        let error = normalize(&long, &output, &probe, |_| {}).unwrap_err();
        assert!(error.contains("máximo es 60 s"), "{error}");
        assert_eq!(fs::read_dir(&output).unwrap().count(), 0);

        let corrupt = directory.0.join("corrupto.mp4");
        fs::write(&corrupt, b"no es un video").unwrap();
        assert!(
            self::probe(&corrupt)
                .unwrap_err()
                .contains("no es un video válido")
        );
        let image = directory.0.join("imagen.png");
        RgbaImage::new(4, 4).save(&image).unwrap();
        // Una imagen fija no tiene duración: no es un fondo de video.
        assert!(self::probe(&image).is_err());
    }

    #[test]
    fn copies_uploads_without_exceeding_the_limit() {
        let mut output = Vec::new();
        assert_eq!(
            copy_limited(&mut &[1u8; 10][..], &mut output, 0, 20).unwrap(),
            10
        );
        assert_eq!(
            copy_limited(&mut &[2u8; 10][..], &mut output, 10, 20).unwrap(),
            10
        );
        assert_eq!(output.len(), 20);
        assert!(
            copy_limited(&mut &[3u8; 1][..], &mut output, 20, 20)
                .unwrap_err()
                .contains("máximo")
        );
    }
}
