//! Capa Linux sin privilegios y sin dependencias nativas en el enlace:
//! detección de dispositivos y, para la fuente veadotube, importación de
//! DMA-BUF (EGL/GLES se cargan en ejecución) y syncobj de DRM.

pub mod dmabuf;
pub mod syncobj;

use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::Command,
    sync::OnceLock,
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

/// Impide heredar descriptores nativos (v4l abre sin O_CLOEXEC) al ejecutar
/// un hijo. Sólo conserva stdin/stdout/stderr; actúa después de fork para
/// cubrir también aperturas concurrentes del proceso principal.
pub fn prevent_descriptor_inheritance(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Se consulta antes de fork: sólo se usan syscalls sin locks en pre_exec.
    let max_fd = unsafe { nix::libc::sysconf(nix::libc::_SC_OPEN_MAX) };
    // SAFETY: close_range/fcntl sólo cambian flags en el hijo, sin asignar
    // memoria ni tomar locks. Stdio y el canal de error de exec se conservan.
    unsafe {
        command.pre_exec(move || {
            if nix::libc::close_range(3, u32::MAX, nix::libc::CLOSE_RANGE_CLOEXEC as i32) == 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if !matches!(
                error.raw_os_error(),
                Some(nix::libc::ENOSYS | nix::libc::EINVAL)
            ) || max_fd < 0
            {
                return Err(error);
            }
            // Kernels anteriores a 5.11 no admiten CLOSE_RANGE_CLOEXEC.
            for fd in 3..max_fd.min(i32::MAX as _) as i32 {
                let flags = nix::libc::fcntl(fd, nix::libc::F_GETFD);
                if flags >= 0
                    && nix::libc::fcntl(fd, nix::libc::F_SETFD, flags | nix::libc::FD_CLOEXEC) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

fn has_capture_capability(capabilities: v4l::capability::Flags) -> bool {
    capabilities.intersects(
        v4l::capability::Flags::VIDEO_CAPTURE | v4l::capability::Flags::VIDEO_CAPTURE_MPLANE,
    )
}

/// QUERYCAP usa las capacidades del nodo (device_caps), excluyendo metadatos.
pub fn is_capture_device(path: &str) -> bool {
    v4l::Device::with_path(path)
        .and_then(|device| device.query_caps())
        .is_ok_and(|caps| has_capture_capability(caps.capabilities))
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

/// Nombre con el que `load-virtual-camera.sh` crea la salida. Los scripts y
/// Maski aceptan otro mediante `MASKI_VIRTUAL_CAMERA_LABEL`.
pub const VIRTUAL_CAMERA_LABEL: &str = "Maski Virtual Camera";

pub fn virtual_camera_label() -> String {
    std::env::var("MASKI_VIRTUAL_CAMERA_LABEL")
        .ok()
        .filter(|label| !label.trim().is_empty())
        .unwrap_or_else(|| VIRTUAL_CAMERA_LABEL.to_string())
}

/// Busca la salida por su nombre exacto: otros v4l2loopback (OBS, pruebas o
/// cualquier «loopback») nunca se eligen para publicar.
pub fn maski_virtual_camera() -> Option<String> {
    virtual_camera_in(Path::new("/sys/class/video4linux"), &virtual_camera_label())
}

fn virtual_camera_in(root: &Path, label: &str) -> Option<String> {
    fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.to_string();
            let number = id.strip_prefix("video")?.parse::<u32>().ok()?;
            let name = fs::read_to_string(entry.path().join("name")).ok()?;
            (name.trim() == label.trim()).then(|| (number, format!("/dev/{id}")))
        })
        .min()
        .map(|(_, path)| path)
}

/// Con `exclusive_caps=1`, v4l2loopback anuncia sólo salida sin productor y
/// sólo captura mientras alguien publica; nunca ambas. Chrome/WebRTC (Meet,
/// Discord web) no lista la cámara si anuncia las dos.
fn caps_are_exclusive(capabilities: v4l::capability::Flags) -> bool {
    use v4l::capability::Flags;
    !(capabilities.intersects(Flags::VIDEO_CAPTURE | Flags::VIDEO_CAPTURE_MPLANE)
        && capabilities.intersects(Flags::VIDEO_OUTPUT | Flags::VIDEO_OUTPUT_MPLANE))
}

/// Consulta QUERYCAP abriendo en sólo escritura: el detector de consumidores
/// no cuenta estos descriptores como lectores de la cámara virtual.
pub fn virtual_camera_exclusive_caps(path: &str) -> Result<bool, String> {
    use std::os::fd::AsRawFd;
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|error| format!("No se pudo abrir {path}: {error}"))?;
    let mut raw: v4l::v4l_sys::v4l2_capability = unsafe { std::mem::zeroed() };
    // SAFETY: QUERYCAP sólo escribe en la estructura, que vive durante la llamada.
    unsafe {
        v4l::v4l2::ioctl(
            file.as_raw_fd(),
            v4l::v4l2::vidioc::VIDIOC_QUERYCAP,
            &mut raw as *mut _ as *mut std::os::raw::c_void,
        )
    }
    .map_err(|error| format!("QUERYCAP falló en {path}: {error}"))?;
    Ok(caps_are_exclusive(
        v4l::capability::Capabilities::from(raw).capabilities,
    ))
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
    video_device_reader(path, ignored).map(|reader| reader.is_some())
}

/// Proceso de un lector, con las reglas de `video_device_has_readers`. Si hay
/// varios, prefiere uno que se reconozca como aplicación.
pub fn video_device_reader(
    path: &str,
    ignored: &[(u32, Option<i32>)],
) -> Result<Option<u32>, String> {
    let target =
        fs::metadata(path).map_err(|error| format!("No se pudo inspeccionar {path}: {error}"))?;
    if !target.file_type().is_char_device() {
        return Err(format!("{path} no es un dispositivo de caracteres"));
    }
    let target_rdev = target.rdev();
    let processes =
        fs::read_dir("/proc").map_err(|error| format!("No se pudo inspeccionar /proc: {error}"))?;
    let mut other = None;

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
                if application_of(pid).is_some() {
                    return Ok(Some(pid));
                }
                other.get_or_insert(pid);
                break;
            }
        }
    }
    Ok(other)
}

/// Aplicación que usa la cámara: `id` estable para los perfiles y nombre para
/// mostrar. El `id` es siempre el nombre en minúsculas; la ventana cuenta con ello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Application {
    pub id: String,
    pub name: String,
}

/// Parte del nombre del ejecutable, id y nombre. El orden importa: «chromium»
/// antes que «chrome».
const APPLICATIONS: &[(&str, &str, &str)] = &[
    ("vesktop", "discord", "Discord"),
    ("discord", "discord", "Discord"),
    ("zoom", "zoom", "Zoom"),
    ("teams", "teams", "Teams"),
    ("obs", "obs", "OBS"),
    ("zen", "zen", "Zen"),
    ("firefox", "firefox", "Firefox"),
    ("brave", "brave", "Brave"),
    ("msedge", "edge", "Edge"),
    ("chromium", "chromium", "Chromium"),
    ("chrome", "chrome", "Chrome"),
];

/// Aplicación de un proceso; `None` si terminó o si es el servidor de video,
/// que lee en nombre de otra.
pub fn application_of(pid: u32) -> Option<Application> {
    let process = Path::new("/proc").join(pid.to_string());
    let executable = fs::read_link(process.join("exe")).ok();
    let name = executable
        .as_deref()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| fs::read_to_string(process.join("comm")).ok())?;
    let command = fs::read(process.join("cmdline")).unwrap_or_default();
    identify_application(name.trim(), &String::from_utf8_lossy(&command))
}

fn identify_application(executable: &str, command: &str) -> Option<Application> {
    // Tras actualizar el paquete, el enlace del proceso en marcha lleva este sufijo.
    let executable = executable.trim_end_matches(" (deleted)");
    let lower = executable.to_lowercase();
    if lower.is_empty() || matches!(lower.as_str(), "pipewire" | "wireplumber") {
        return None;
    }
    let known = |text: &str| {
        APPLICATIONS
            .iter()
            .find(|(prefix, ..)| {
                // Al principio de una palabra: «jobs» no es OBS.
                text.match_indices(prefix).any(|(index, _)| {
                    !text[..index].ends_with(|character: char| character.is_alphanumeric())
                })
            })
            .map(|(_, id, name)| Application {
                id: (*id).into(),
                name: (*name).into(),
            })
    };
    // Con el Electron del sistema, la aplicación sólo está en los argumentos.
    let from_command = lower
        .starts_with("electron")
        .then(|| known(&command.to_lowercase()))
        .flatten();
    known(&lower).or(from_command).or_else(|| {
        Some(Application {
            id: lower.clone(),
            name: executable.to_string(),
        })
    })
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
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(detect_cuda)
}

fn detect_cuda() -> bool {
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

/// Avisos de aparición, desaparición y permisos de nodos videoN; no abre
/// cámaras ni lanza subprocessos cuando no hay cambios.
pub struct VideoDeviceWatcher {
    watch: nix::sys::inotify::Inotify,
}

impl VideoDeviceWatcher {
    pub fn new() -> std::io::Result<Self> {
        Self::at(Path::new("/dev"))
    }

    fn at(path: &Path) -> std::io::Result<Self> {
        use nix::sys::inotify::{AddWatchFlags as Flags, InitFlags, Inotify};
        let watch = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)?;
        watch.add_watch(
            path,
            Flags::IN_CREATE
                | Flags::IN_DELETE
                | Flags::IN_MOVED_FROM
                | Flags::IN_MOVED_TO
                | Flags::IN_ATTRIB,
        )?;
        Ok(Self { watch })
    }

    pub fn has_changes(&self) -> std::io::Result<bool> {
        use nix::{errno::Errno, sys::inotify::AddWatchFlags as Flags};
        let mut changed = false;
        loop {
            match self.watch.read_events() {
                Ok(events) => {
                    for event in events {
                        if event.mask.intersects(Flags::IN_IGNORED | Flags::IN_UNMOUNT) {
                            return Err(std::io::Error::other("Se perdió la vigilancia de /dev"));
                        }
                        changed |= event.mask.contains(Flags::IN_Q_OVERFLOW)
                            || event
                                .name
                                .as_ref()
                                .and_then(|name| name.to_str())
                                .is_some_and(is_video_node);
                    }
                }
                Err(Errno::EAGAIN) => return Ok(changed),
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// Avisa cuando alguien abre o cierra un nodo: inotify sobre el propio nodo,
/// no sobre `/dev`, así que no cuesta nada mientras nadie lo toca. Los
/// descriptores heredados o pasados entre procesos no generan avisos.
pub struct DeviceOpenWatcher {
    watch: nix::sys::inotify::Inotify,
}

impl DeviceOpenWatcher {
    pub fn new(path: impl AsRef<Path>) -> std::io::Result<Self> {
        use nix::sys::inotify::{AddWatchFlags as Flags, InitFlags, Inotify};
        let watch = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)?;
        watch.add_watch(path.as_ref(), Flags::IN_OPEN | Flags::IN_CLOSE)?;
        Ok(Self { watch })
    }

    /// Espera hasta `timeout` a que se abra o se cierre el nodo; devuelve si
    /// ocurrió y descarta los avisos acumulados.
    pub fn wait(&self, timeout: std::time::Duration) -> std::io::Result<bool> {
        use nix::{
            errno::Errno,
            poll::{PollFd, PollFlags, PollTimeout, poll},
        };
        use std::os::fd::AsFd;
        let mut descriptors = [PollFd::new(self.watch.as_fd(), PollFlags::POLLIN)];
        let timeout = PollTimeout::try_from(timeout).unwrap_or(PollTimeout::MAX);
        match poll(&mut descriptors, timeout) {
            Ok(0) | Err(Errno::EINTR) => return Ok(false),
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        let mut changed = false;
        loop {
            match self.watch.read_events() {
                Ok(events) => changed |= !events.is_empty(),
                Err(Errno::EAGAIN) => return Ok(changed),
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn is_video_node(name: &str) -> bool {
    name.strip_prefix("video").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::{
        caps_are_exclusive, fdinfo_opens_for_read, has_capture_capability, parse_video_formats,
        video_device_has_readers, virtual_camera_in,
    };
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn child_process_does_not_inherit_native_descriptors() {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let file = std::fs::File::open("/dev/null").unwrap();
        // F_DUPFD crea una copia sin CLOEXEC, igual que un descriptor de v4l.
        // Un número alto evita colisiones con canales de stdio del shell.
        let fd = unsafe { nix::libc::fcntl(file.as_raw_fd(), nix::libc::F_DUPFD, 200) };
        assert!(fd >= 200);
        // SAFETY: fd es una copia exclusiva y válida devuelta por fcntl.
        let inherited = unsafe { OwnedFd::from_raw_fd(fd) };
        let check = format!("test ! -e /proc/self/fd/{}", inherited.as_raw_fd());
        assert!(
            !Command::new("sh")
                .args(["-c", &check])
                .status()
                .unwrap()
                .success()
        );
        let mut command = Command::new("sh");
        command.args(["-c", &check]);
        super::prevent_descriptor_inheritance(&mut command);
        assert!(command.status().unwrap().success());
    }

    #[test]
    fn accepts_video_capture_capability() {
        assert!(has_capture_capability(
            v4l::capability::Flags::VIDEO_CAPTURE
        ));
        assert!(has_capture_capability(
            v4l::capability::Flags::VIDEO_CAPTURE_MPLANE
        ));
    }

    #[test]
    fn rejects_metadata_and_output_capabilities() {
        assert!(!has_capture_capability(v4l::capability::Flags::empty()));
        assert!(!has_capture_capability(
            v4l::capability::Flags::META_CAPTURE
        ));
        assert!(!has_capture_capability(
            v4l::capability::Flags::VIDEO_OUTPUT
        ));
    }

    #[test]
    fn selects_only_the_exact_virtual_camera_label() {
        let root = std::env::temp_dir().join(format!("maski-sysfs-{}", std::process::id()));
        for (id, name) in [
            ("video2", "OBS loopback"),
            ("video3", "Dummy video device (0x0000)"),
            ("video4", "Maski Virtual Camera (pruebas)"),
            ("video12", "Maski Virtual Camera\n"),
            ("video11", "Maski Virtual Camera\n"),
            ("v4l-subdev0", "Maski Virtual Camera\n"),
        ] {
            std::fs::create_dir_all(root.join(id)).unwrap();
            std::fs::write(root.join(id).join("name"), name).unwrap();
        }
        let label = super::VIRTUAL_CAMERA_LABEL;
        assert_eq!(
            virtual_camera_in(&root, label).as_deref(),
            Some("/dev/video11")
        );
        assert_eq!(
            virtual_camera_in(&root, "OBS loopback").as_deref(),
            Some("/dev/video2")
        );
        assert_eq!(virtual_camera_in(&root, "loopback"), None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(virtual_camera_in(&root, label), None);
    }

    #[test]
    fn exclusive_caps_never_announce_capture_and_output_together() {
        use v4l::capability::Flags;
        assert!(caps_are_exclusive(Flags::VIDEO_OUTPUT | Flags::STREAMING));
        assert!(caps_are_exclusive(Flags::VIDEO_CAPTURE | Flags::STREAMING));
        assert!(!caps_are_exclusive(
            Flags::VIDEO_CAPTURE | Flags::VIDEO_OUTPUT | Flags::STREAMING
        ));
        assert!(!caps_are_exclusive(
            Flags::VIDEO_CAPTURE_MPLANE | Flags::VIDEO_OUTPUT_MPLANE
        ));
    }

    #[test]
    #[ignore = "requiere v4l2loopback con la cámara virtual de Maski"]
    fn reads_exclusive_caps_from_the_real_virtual_camera() {
        let path = super::maski_virtual_camera().expect("sin «Maski Virtual Camera»");
        let expected =
            std::env::var("MASKI_EXPECT_EXCLUSIVE_CAPS").map_or(true, |value| value == "1");
        assert_eq!(super::virtual_camera_exclusive_caps(&path), Ok(expected));
    }

    #[test]
    fn watches_video_node_creation_and_deletion_without_irrelevant_events() {
        let path = std::env::temp_dir().join(format!("maski-watch-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let watcher = super::VideoDeviceWatcher::at(&path).unwrap();
        assert!(!watcher.has_changes().unwrap());
        std::fs::write(path.join("unrelated"), b"x").unwrap();
        assert!(!watcher.has_changes().unwrap());
        std::fs::write(path.join("video98"), b"x").unwrap();
        assert!(watcher.has_changes().unwrap());
        assert!(!watcher.has_changes().unwrap());
        std::fs::remove_file(path.join("video98")).unwrap();
        assert!(watcher.has_changes().unwrap());
        drop(watcher);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn notices_opens_and_closes_of_the_watched_node() {
        use std::time::Duration;
        let path = std::env::temp_dir().join(format!("maski-aperturas-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let watcher = super::DeviceOpenWatcher::new(&path).unwrap();
        assert!(!watcher.wait(Duration::from_millis(20)).unwrap());
        let file = std::fs::File::open(&path).unwrap();
        assert!(watcher.wait(Duration::from_millis(500)).unwrap());
        // Los avisos acumulados se descartan juntos.
        assert!(!watcher.wait(Duration::from_millis(20)).unwrap());
        drop(file);
        assert!(watcher.wait(Duration::from_millis(500)).unwrap());
        drop(watcher);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn identifies_the_application_behind_a_reader() {
        let id = |executable: &str, command: &str| {
            super::identify_application(executable, command).map(|application| application.id)
        };
        for (executable, expected) in [
            ("chrome", "chrome"),
            ("chromium", "chromium"),
            ("zen-bin", "zen"),
            ("firefox", "firefox"),
            ("Discord", "discord"),
            ("vesktop.bin", "discord"),
            ("zoom", "zoom"),
            (".obs-wrapped", "obs"),
            ("chrome (deleted)", "chrome"),
            ("jobs", "jobs"),
            ("electron", "electron"),
        ] {
            assert_eq!(
                id(executable, "").as_deref(),
                Some(expected),
                "{executable}"
            );
        }
        assert_eq!(
            id(
                "electron37",
                "/usr/lib/electron37/electron\0/usr/share/discord/app.asar"
            )
            .as_deref(),
            Some("discord")
        );
        // PipeWire lee en nombre de otra aplicación.
        assert_eq!(id("wireplumber", ""), None);
        assert!(super::application_of(std::process::id()).is_some());
        assert_eq!(super::application_of(u32::MAX), None);
    }

    #[test]
    fn finds_the_process_that_reads_a_device() {
        // Casi nadie abre /dev/full: hace de cámara para el propio test.
        let own = [(std::process::id(), None)];
        let before = super::video_device_reader("/dev/full", &own).unwrap();
        let _reader = std::fs::File::open("/dev/full").unwrap();
        assert_eq!(
            super::video_device_reader("/dev/full", &own).unwrap(),
            before
        );
        if before.is_none() {
            assert_eq!(
                super::video_device_reader("/dev/full", &[]).unwrap(),
                Some(std::process::id())
            );
        }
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
