//! Detección Linux sin privilegios y sin dependencias nativas adicionales.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::Command,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoDevice {
    pub id: String,
    pub path: String,
    pub name: String,
    pub is_virtual: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoFormat {
    pub pixel_format: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub frame_rates: Vec<u32>,
}

fn udev_capabilities(path: &str) -> Option<String> {
    let output = Command::new("udevadm")
        .args(["info", "--query=property", "--name", path])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("ID_V4L_CAPABILITIES=").map(str::to_owned))
}

fn has_capture_capability(capabilities: &str) -> bool {
    capabilities
        .split(':')
        .any(|capability| capability == "capture")
}

/// Indica si el nodo V4L2 entrega frames de video. Esto excluye los nodos de
/// metadatos que muchas webcams UVC publican junto a la cámara real.
pub fn is_capture_device(path: &str) -> bool {
    if let Some(capabilities) = udev_capabilities(path) {
        return has_capture_capability(&capabilities);
    }

    // Fallback para sistemas sin udevadm. Un dispositivo de captura válido
    // debe poder enumerar al menos un formato de pixeles con v4l2-ctl.
    Command::new("v4l2-ctl")
        .args(["--device", path, "--list-formats-ext"])
        .output()
        .map(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line.trim_start().starts_with('['))
        })
        .unwrap_or(false)
}

pub fn list_video_devices() -> Vec<VideoDevice> {
    let root = Path::new("/sys/class/video4linux");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };

    let mut devices: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let id = entry.file_name().to_string_lossy().to_string();
            let name_path = entry.path().join("name");
            let name = fs::read_to_string(name_path).ok()?.trim().to_string();
            let lower = name.to_lowercase();
            let is_virtual = lower.contains("maski") || lower.contains("loopback");
            let path = format!("/dev/{id}");

            if !is_virtual && !is_capture_device(&path) {
                return None;
            }

            Some(VideoDevice {
                path,
                id,
                name,
                is_virtual,
            })
        })
        .collect();

    devices.sort_by(|a, b| a.path.cmp(&b.path));
    devices
}

/// Enumera los modos discretos anunciados por un dispositivo V4L2. Las tasas
/// fraccionarias equivalentes a una tasa entera (29.97, 59.94) se normalizan al
/// valor que acepta la configuración actual del pipeline. Otras tasas
/// fraccionarias se omiten hasta que el pipeline admita racionales.
pub fn list_video_formats(path: &str) -> Result<Vec<VideoFormat>, String> {
    if !Path::new(path).exists() {
        return Err(format!("El dispositivo {path} no existe"));
    }
    if !is_capture_device(path) {
        return Err(format!("El dispositivo {path} no entrega video de captura"));
    }

    let output = Command::new("v4l2-ctl")
        .args(["--device", path, "--list-formats-ext"])
        .output()
        .map_err(|error| format!("No se pudo ejecutar v4l2-ctl: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("v4l2-ctl no pudo consultar {path}")
        } else {
            format!("v4l2-ctl no pudo consultar {path}: {detail}")
        });
    }

    Ok(parse_video_formats(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn parse_video_formats(output: &str) -> Vec<VideoFormat> {
    let mut formats: Vec<VideoFormat> = Vec::new();
    let mut current_format: Option<(String, String)> = None;
    let mut current_mode: Option<usize> = None;

    for line in output.lines().map(str::trim) {
        if line.starts_with('[') {
            let Some(first_quote) = line.find('\'') else {
                continue;
            };
            let remainder = &line[first_quote + 1..];
            let Some(second_quote) = remainder.find('\'') else {
                continue;
            };
            let pixel_format = remainder[..second_quote].to_string();
            let description = line
                .find('(')
                .zip(line.rfind(')'))
                .filter(|(start, end)| end > start)
                .map(|(start, end)| line[start + 1..end].to_string())
                .unwrap_or_default();
            current_format = Some((pixel_format, description));
            current_mode = None;
            continue;
        }

        let Some(size) = line.strip_prefix("Size: Discrete ") else {
            if let Some(interval) = line.strip_prefix("Interval: Discrete ")
                && let Some(index) = current_mode
                && let Some(fps) = parse_fps(interval)
                && !formats[index].frame_rates.contains(&fps)
            {
                formats[index].frame_rates.push(fps);
            }
            continue;
        };
        let Some((width, height)) = parse_dimensions(size) else {
            current_mode = None;
            continue;
        };
        let Some((pixel_format, description)) = current_format.as_ref() else {
            continue;
        };
        formats.push(VideoFormat {
            pixel_format: pixel_format.clone(),
            description: description.clone(),
            width,
            height,
            frame_rates: Vec::new(),
        });
        current_mode = Some(formats.len() - 1);
    }

    for format in &mut formats {
        format.frame_rates.sort_unstable();
    }
    formats
}

fn parse_dimensions(value: &str) -> Option<(u32, u32)> {
    let dimensions = value.split_whitespace().next()?;
    let (width, height) = dimensions.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn parse_fps(value: &str) -> Option<u32> {
    let start = value.rfind('(')? + 1;
    let fps = value[start..].strip_suffix(" fps)")?.trim();
    let parsed = fps.parse::<f64>().ok()?;
    let rounded = parsed.round();
    (parsed.is_finite()
        && parsed > 0.0
        && rounded <= u32::MAX as f64
        && (parsed - rounded).abs() <= 0.1)
        .then_some(rounded as u32)
}

pub fn v4l2loopback_loaded() -> bool {
    Path::new("/sys/module/v4l2loopback").exists()
}

pub fn maski_virtual_camera() -> Option<String> {
    list_video_devices()
        .into_iter()
        .find(|device| device.is_virtual)
        .map(|device| device.path)
}

/// Devuelve una identidad estable para el hardware detrás de un nodo V4L2.
/// A diferencia de `/dev/videoN`, la ruta canónica de sysfs suele conservarse
/// cuando una cámara USB vuelve a conectarse al mismo puerto.
pub fn video_device_identity(path: &str) -> Option<String> {
    let id = Path::new(path).file_name()?.to_str()?;
    if !id.starts_with("video") || id[5..].parse::<u32>().is_err() {
        return None;
    }
    fs::canonicalize(Path::new("/sys/class/video4linux").join(id).join("device"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

/// Detecta procesos que tienen el dispositivo abierto para lectura. El
/// productor debe ignorarse porque V4L2 suele abrirse con `O_RDWR`: `(pid,
/// None)` ignora todo el proceso y `(pid, Some(fd))` sólo ese descriptor.
/// Los procesos que `/proc` no permite inspeccionar se omiten sin convertir la
/// detección auxiliar en un fallo del pipeline.
pub fn video_device_has_readers(
    path: &str,
    ignored: &[(u32, Option<i32>)],
) -> Result<bool, String> {
    let target =
        fs::metadata(path).map_err(|error| format!("No se pudo inspeccionar {path}: {error}"))?;
    if !target.file_type().is_char_device() {
        return Err(format!("{path} no es un dispositivo de caracteres"));
    }
    let target_rdev = target.rdev();
    let processes =
        fs::read_dir("/proc").map_err(|error| format!("No se pudo inspeccionar /proc: {error}"))?;

    for process in processes.filter_map(Result::ok) {
        let Some(pid) = process
            .file_name()
            .to_str()
            .and_then(|value| value.parse::<u32>().ok())
        else {
            continue;
        };
        if ignored.contains(&(pid, None)) {
            continue;
        }
        let Ok(descriptors) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        for descriptor in descriptors.filter_map(Result::ok) {
            let fd = descriptor
                .file_name()
                .to_str()
                .and_then(|value| value.parse::<i32>().ok());
            if fd.is_some() && ignored.contains(&(pid, fd)) {
                continue;
            }
            let Ok(metadata) = fs::metadata(descriptor.path()) else {
                continue;
            };
            if !metadata.file_type().is_char_device() || metadata.rdev() != target_rdev {
                continue;
            }
            let fdinfo = process.path().join("fdinfo").join(descriptor.file_name());
            if fs::read_to_string(fdinfo)
                .ok()
                .is_some_and(|contents| fdinfo_opens_for_read(&contents))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn fdinfo_opens_for_read(contents: &str) -> bool {
    let Some(flags) = contents
        .lines()
        .find_map(|line| line.strip_prefix("flags:").map(str::trim))
        .and_then(|value| u32::from_str_radix(value, 8).ok())
    else {
        return false;
    };
    // O_ACCMODE ocupa los dos bits inferiores: O_WRONLY es el único modo que
    // no permite leer. O_RDONLY (0) y O_RDWR (2) representan consumidores.
    flags & 0o3 != 0o1
}

pub fn cuda_available() -> bool {
    let driver_available = Command::new("nvidia-smi")
        .arg("--query-gpu=name")
        .arg("--format=csv,noheader")
        .output()
        .map(|output| output.status.success() && !output.stdout.is_empty())
        .unwrap_or(false);
    let libraries = Command::new("ldconfig")
        .arg("-p")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    driver_available
        && libraries.contains("libcudart.so")
        && libraries.contains("libcublas.so")
        && libraries.contains("libcudnn.so")
}

#[cfg(test)]
mod tests {
    use super::{
        fdinfo_opens_for_read, has_capture_capability, parse_video_formats,
        video_device_has_readers,
    };
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn accepts_video_capture_capability() {
        assert!(has_capture_capability(":capture:"));
    }

    #[test]
    fn rejects_metadata_and_output_capabilities() {
        assert!(!has_capture_capability(":"));
        assert!(!has_capture_capability(":metadata_capture:"));
        assert!(!has_capture_capability(":video_output:"));
    }

    #[test]
    fn parses_discrete_v4l2_formats_and_frame_rates() {
        let output = r#"
ioctl: VIDIOC_ENUM_FMT
        Type: Video Capture

        [0]: 'MJPG' (Motion-JPEG, compressed)
                Size: Discrete 1280x720
                        Interval: Discrete 0.033s (30.000 fps)
                        Interval: Discrete 0.017s (60.000 fps)
                Size: Discrete 1920x1080
                        Interval: Discrete 0.033s (30.000 fps)
        [1]: 'YUYV' (YUYV 4:2:2)
                Size: Discrete 640x480
                        Interval: Discrete 0.033s (29.970 fps)
                        Interval: Discrete 0.133s (7.500 fps)
        "#;

        let formats = parse_video_formats(output);

        assert_eq!(formats.len(), 3);
        assert_eq!(formats[0].pixel_format, "MJPG");
        assert_eq!(formats[0].description, "Motion-JPEG, compressed");
        assert_eq!((formats[0].width, formats[0].height), (1280, 720));
        assert_eq!(formats[0].frame_rates, vec![30, 60]);
        assert_eq!(formats[2].pixel_format, "YUYV");
        assert_eq!(formats[2].frame_rates, vec![30]);
    }

    #[test]
    fn distinguishes_v4l2_readers_from_the_writer_using_fd_flags() {
        assert!(fdinfo_opens_for_read("pos:\t0\nflags:\t0100000\n"));
        assert!(fdinfo_opens_for_read("pos:\t0\nflags:\t0100002\n"));
        assert!(!fdinfo_opens_for_read("pos:\t0\nflags:\t0100001\n"));
        assert!(!fdinfo_opens_for_read("pos:\t0\n"));
    }

    #[test]
    #[ignore = "requiere v4l2loopback y FFmpeg; ocupa temporalmente la cámara virtual"]
    fn detects_a_real_v4l2_consumer() {
        let path =
            std::env::var("MASKI_VIRTUAL_CAMERA").unwrap_or_else(|_| "/dev/video10".to_string());
        let mut producer = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=10",
                "-vf",
                "format=yuyv422",
                "-pix_fmt",
                "yuyv422",
                "-f",
                "v4l2",
                &path,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(500));
        assert!(!video_device_has_readers(&path, &[(producer.id(), None)]).unwrap());

        let mut consumer = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "v4l2",
                "-video_size",
                "320x240",
                "-i",
                &path,
                "-t",
                "3",
                "-f",
                "null",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        let mut detected = false;
        while started.elapsed() < Duration::from_secs(2) {
            detected = video_device_has_readers(&path, &[(producer.id(), None)]).unwrap();
            if detected {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }

        let _ = consumer.kill();
        let _ = consumer.wait();
        let _ = producer.kill();
        let _ = producer.wait();
        assert!(detected, "no se detectó el descriptor de lectura de FFmpeg");
    }
}
