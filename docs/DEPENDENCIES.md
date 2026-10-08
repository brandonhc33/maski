# Dependencias

## Incluidas ahora

- Tauri 2.
- React + TypeScript + Vite.
- ESLint con `react-hooks`; parser Babel para TS/TSX y comprobación de tipos con `tsc`.
- Playwright/Chromium para las pruebas de interfaz en desarrollo y CI.
- `serde`, `thiserror`.
- `ort` con ONNX Runtime y soporte CPU/CUDA.
- `image` y `rayon` para composición paralela.
- `fast_image_resize` 6.1 para escalado SIMD de desenfoque, fondos, vista previa
  y preproceso de inferencia.
- `v4l`, `zune-jpeg` y `yuvutils-rs` para captura y salida V4L2 directas.
- FFmpeg opcional como respaldo si falla la captura directa o para formatos
  distintos de MJPEG/YUYV.
- `v4l2loopback` como módulo externo del kernel.

## Dependencias del sistema en Linux

- WebKitGTK 4.1 para Tauri 2.
- Toolchain de compilación C/C++.
- `v4l2loopback` y headers del kernel.
- `v4l-utils`.
- FFmpeg (opcional) como respaldo de captura; no es requisito de inicio.
  FFmpeg y ffprobe son necesarios para importar y reproducir fondos de video
  o GIF. WebP animado necesita una compilación con soporte de animaciones WebP.
  NVDEC necesita el driver NVIDIA y FFmpeg con CUDA; VAAPI necesita un nodo
  render DRM, su driver VAAPI y FFmpeg con VAAPI. Si fallan, se reproduce por CPU.
- `jq` para administrar el registro de modelos.
- Driver NVIDIA, CUDA Toolkit, cuBLAS y cuDNN sólo para aceleración GPU.
