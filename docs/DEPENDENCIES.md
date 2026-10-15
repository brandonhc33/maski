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
- `libloading` 0.9 (ISC) para cargar EGL/GLES sólo al usar la fuente
  veadotube.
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
- Fuente veadotube: `libEGL.so.1` y `libGLESv2.so.2` (libglvnd, Mesa o el
  driver NVIDIA) con `EGL_EXT_platform_device`,
  `EGL_EXT_image_dma_buf_import_modifiers` y `EGL_KHR_surfaceless_context`, y
  un nodo `/dev/dri/renderD*` con syncobj timeline. Se cargan en ejecución: si
  faltan, sólo esa fuente deja de estar disponible.
- Driver NVIDIA, CUDA Toolkit, cuBLAS y cuDNN sólo para aceleración GPU.
