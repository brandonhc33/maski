//! Detección Linux sin privilegios y sin dependencias nativas adicionales.

use serde::{Deserialize, Serialize};
use std::{fs, path::Path, process::Command};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoDevice {
    pub id: String,
    pub path: String,
    pub name: String,
    pub is_virtual: bool,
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

pub fn v4l2loopback_loaded() -> bool {
    Path::new("/sys/module/v4l2loopback").exists()
}

pub fn maski_virtual_camera() -> Option<String> {
    list_video_devices()
        .into_iter()
        .find(|device| device.is_virtual)
        .map(|device| device.path)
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
    use super::has_capture_capability;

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
}
