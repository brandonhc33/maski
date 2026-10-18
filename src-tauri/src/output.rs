//! Salida a la cámara virtual. Convierte RGBA → YUYV con `yuvutils-rs` y lo
//! escribe directamente en v4l2loopback, sin procesos intermedios.

use std::{io::Write, os::raw::c_int};
use v4l::{
    Device, Format, FourCC,
    video::{Output, output::Parameters},
};
use yuvutils_rs::{
    BufferStoreMut, YuvConversionMode, YuvPackedImageMut, YuvPlanarImage, YuvPlanarImageMut,
    YuvRange, YuvStandardMatrix, rgba_to_yuv422, yuv422_to_yuyv422,
};

/// Formato con que se abre la cámara virtual: los consumidores lo leen al
/// abrirla y no puede cambiar mientras uno la usa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl std::fmt::Display for OutputFormat {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}×{} a {} FPS",
            self.width, self.height, self.fps
        )
    }
}

/// Productor de `/dev/video10`. Se usa `write()` y no el `OutputStream` mmap de
/// `v4l`: ese stream encola cada buffer recién al pedir el siguiente, lo que
/// retrasaría un frame cada publicación (y el primero hasta el segundo). En
/// v4l2loopback, `write()` copia al siguiente buffer del anillo y lo publica en
/// el acto, sin bloquear.
///
/// Con `exclusive_caps=1` el nodo se anuncia como cámara mientras este
/// descriptor sigue abierto: el reposo y el servicio se lo pasan sin cerrarlo.
pub(crate) struct VirtualCameraOutput {
    device: Device,
    converter: YuyvConverter,
    path: String,
    format: OutputFormat,
}

impl VirtualCameraOutput {
    pub(crate) fn open(path: &str, width: u32, height: u32, fps: u32) -> Result<Self, String> {
        let device =
            Device::with_path(path).map_err(|error| format!("No se pudo abrir {path}: {error}"))?;
        let format = device
            .set_format(&Format::new(width, height, FourCC::new(b"YUYV")))
            .map_err(|error| output_format_error(path, &error.to_string()))?;
        if format.width != width || format.height != height || format.fourcc != FourCC::new(b"YUYV")
        {
            return Err(output_format_error(
                path,
                &format!(
                    "aceptó {}×{} {} en lugar de {width}×{height} YUYV",
                    format.width, format.height, format.fourcc
                ),
            ));
        }
        // La cadencia sólo informa a los consumidores; sin ella siguen
        // recibiendo frames, así que un fallo no detiene la salida.
        let _ = device.set_params(&Parameters::with_fps(fps));
        Ok(Self {
            device,
            converter: YuyvConverter::new(width, height, format.stride),
            path: path.to_string(),
            format: OutputFormat { width, height, fps },
        })
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn format(&self) -> OutputFormat {
        self.format
    }

    /// Productor que la detección de consumidores debe ignorar.
    pub(crate) fn producer(&self) -> (u32, Option<c_int>) {
        (std::process::id(), Some(self.descriptor()))
    }

    /// Si alguien lee la cámara virtual. Ante la duda (no se pudo
    /// inspeccionar `/proc`) se supone que sí: cerrarla cortaría una llamada.
    pub(crate) fn has_readers(&self) -> bool {
        maski_linux::video_device_has_readers(&self.path, &[self.producer()]).unwrap_or(true)
    }

    /// Descriptor propio sobre la cámara virtual. Está abierto con `O_RDWR`, así
    /// que la detección de consumidores debe ignorarlo.
    pub(crate) fn descriptor(&self) -> c_int {
        self.device.handle().fd()
    }

    pub(crate) fn convert(&mut self, rgba: &[u8]) -> Result<(), String> {
        self.converter.convert(rgba)
    }

    /// Publica el último frame convertido.
    pub(crate) fn write(&mut self) -> Result<(), String> {
        self.device
            .write_all(&self.converter.yuyv)
            .map_err(|error| format!("No se pudo escribir en la cámara virtual: {error}"))
    }
}

/// Convierte RGBA al YUYV BT.601 de rango limitado, lo mismo que producía
/// `format=yuyv422` en FFmpeg. `yuvutils-rs` no trae RGBA → YUYV directo: pasa
/// por YUV 4:2:2 planar y luego empaqueta. Los buffers se reutilizan.
struct YuyvConverter {
    width: u32,
    height: u32,
    stride: u32,
    y_plane: Vec<u8>,
    u_plane: Vec<u8>,
    v_plane: Vec<u8>,
    yuyv: Vec<u8>,
}

impl YuyvConverter {
    fn new(width: u32, height: u32, stride: u32) -> Self {
        let stride = stride.max(width * 2);
        let chroma_size = width.div_ceil(2) as usize * height as usize;
        Self {
            width,
            height,
            stride,
            y_plane: vec![0; (width * height) as usize],
            u_plane: vec![0; chroma_size],
            v_plane: vec![0; chroma_size],
            yuyv: vec![0; (stride * height) as usize],
        }
    }

    fn convert(&mut self, rgba: &[u8]) -> Result<(), String> {
        let chroma_width = self.width.div_ceil(2);
        let mut planar = YuvPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(&mut self.y_plane),
            y_stride: self.width,
            u_plane: BufferStoreMut::Borrowed(&mut self.u_plane),
            u_stride: chroma_width,
            v_plane: BufferStoreMut::Borrowed(&mut self.v_plane),
            v_stride: chroma_width,
            width: self.width,
            height: self.height,
        };
        rgba_to_yuv422(
            &mut planar,
            rgba,
            self.width * 4,
            YuvRange::Limited,
            YuvStandardMatrix::Bt601,
            YuvConversionMode::Balanced,
        )
        .map_err(|error| format!("No se pudo convertir el frame a YUV: {error}"))?;
        let planar = YuvPlanarImage {
            y_plane: &self.y_plane,
            y_stride: self.width,
            u_plane: &self.u_plane,
            u_stride: chroma_width,
            v_plane: &self.v_plane,
            v_stride: chroma_width,
            width: self.width,
            height: self.height,
        };
        let mut packed = YuvPackedImageMut {
            yuy: BufferStoreMut::Borrowed(&mut self.yuyv),
            yuy_stride: self.stride,
            width: self.width,
            height: self.height,
        };
        yuv422_to_yuyv422(&mut packed, &planar)
            .map_err(|error| format!("No se pudo empaquetar el frame YUYV: {error}"))
    }
}

fn output_format_error(path: &str, detail: &str) -> String {
    format!(
        "{path} no admite la salida YUYV ({detail}). Revisa que ningún otro programa esté \
         publicando en la cámara virtual."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };
    use yuvutils_rs::{YuvPackedImage, yuyv422_to_rgba};

    fn convert(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut converter = YuyvConverter::new(width, height, 0);
        converter.convert(rgba).unwrap();
        converter.yuyv
    }

    #[test]
    fn converts_gray_rgba_to_limited_range_yuyv() {
        let rgba = [128, 128, 128, 255].repeat(8);

        let yuyv = convert(&rgba, 4, 2);

        for pixel in yuyv.chunks_exact(4) {
            assert!(
                (125..=127).contains(&pixel[0]),
                "Y fuera de rango: {pixel:?}"
            );
            assert!(
                (127..=129).contains(&pixel[1]),
                "U fuera de rango: {pixel:?}"
            );
            assert!(
                (125..=127).contains(&pixel[2]),
                "Y fuera de rango: {pixel:?}"
            );
            assert!(
                (127..=129).contains(&pixel[3]),
                "V fuera de rango: {pixel:?}"
            );
        }
    }

    #[test]
    fn yuyv_round_trip_preserves_colors() {
        let colors = [[220, 40, 40, 255], [40, 200, 60, 255], [30, 60, 210, 255]];
        let rgba: Vec<u8> = colors.iter().flat_map(|color| color.repeat(4)).collect();
        let yuyv = convert(&rgba, 4, 3);
        let mut decoded = vec![0; rgba.len()];
        yuyv422_to_rgba(
            &YuvPackedImage {
                yuy: &yuyv,
                yuy_stride: 8,
                width: 4,
                height: 3,
            },
            &mut decoded,
            16,
            YuvRange::Limited,
            YuvStandardMatrix::Bt601,
        )
        .unwrap();

        for (expected, actual) in rgba.chunks_exact(4).zip(decoded.chunks_exact(4)) {
            for channel in 0..3 {
                assert!(
                    expected[channel].abs_diff(actual[channel]) <= 3,
                    "{expected:?} → {actual:?}"
                );
            }
        }
    }

    #[test]
    #[ignore = "requiere v4l2loopback y FFmpeg; ocupa temporalmente la cámara virtual"]
    fn publishes_frames_and_ignores_its_own_descriptor() {
        let path =
            std::env::var("MASKI_VIRTUAL_CAMERA").unwrap_or_else(|_| "/dev/video10".to_string());
        let (width, height) = (320, 240);
        let mut output = VirtualCameraOutput::open(&path, width, height, 10).unwrap();
        let rgba = [200, 120, 40, 255].repeat((width * height) as usize);
        output.convert(&rgba).unwrap();
        output.write().unwrap();
        let own = (std::process::id(), Some(output.descriptor()));
        assert!(
            maski_linux::video_device_has_readers(&path, &[]).unwrap(),
            "el descriptor O_RDWR del productor debería parecer un lector"
        );
        assert!(!maski_linux::video_device_has_readers(&path, &[own]).unwrap());

        let mut consumer = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "v4l2",
                "-i",
                &path,
                "-frames:v",
                "5",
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
        while started.elapsed() < Duration::from_secs(3) {
            output.write().unwrap();
            detected |= maski_linux::video_device_has_readers(&path, &[own]).unwrap();
            if let Ok(Some(status)) = consumer.try_wait() {
                assert!(status.success(), "FFmpeg no pudo leer la cámara virtual");
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let _ = consumer.kill();
        let _ = consumer.wait();
        assert!(detected, "no se detectó el descriptor de lectura de FFmpeg");
    }
}
