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
- `zip` 8.6 sólo con `deflate-flate2` para extraer MediaPipe Selfie, que se
  publica como ZIP.
- `v4l`, `zune-jpeg` y `yuvutils-rs` para captura y salida V4L2 directas.
- `libloading` 0.9 (ISC) para cargar EGL/GLES sólo al usar la fuente
  veadotube.
- `pipewire` 0.10.1 (MIT) con la *feature* `v0_3_34` para recibir el video de
  veadotube. Enlaza `libpipewire-0.3`; las constantes de la sincronización
  explícita (PipeWire ≥ 1.2) se declaran en Maski para compilar con los
  headers de Ubuntu 22.04 (0.3.48).
- `tungstenite` 0.30.0 (MIT o Apache-2.0, del 11-07-2026; la última en
  crates.io el 16-10-2026) sólo con la *feature* `handshake`, sin TLS, para la
  API WebSocket local de veadotube.
- `nix` 0.30 (MIT) con `inotify` en `maski-linux` y `event` y `poll` en la
  app (`eventfd` y `poll` del cliente de veadotube). Hay una 0.31; se sigue
  con la misma versión en los dos crates para no compilar dos.
- Verificado en crates.io el 17-10-2026: `pipewire` 0.10.1, `tungstenite`
  0.30.0, `libloading` 0.9.0 y `v4l` 0.14.0 siguen siendo las últimas; de
  `nix`, la 0.31.3. Las pruebas ignoradas de veadotube no añaden
  dependencias: usan `pipewire` (captura de audio) y `v4l` (lector de la
  cámara virtual).
- FFmpeg opcional como respaldo si falla la captura directa o para formatos
  distintos de MJPEG/YUYV.
- `v4l2loopback` como módulo externo del kernel.

## Dependencias del sistema en Linux

- WebKitGTK 4.1 para Tauri 2.
- `libpipewire-0.3` en ejecución, y sus headers (`libpipewire-0.3-dev` y
  `libspa-0.2-dev` en Ubuntu, `libpipewire` en Arch) más `clang` para
  compilar. veadotube necesita PipeWire ≥ 1.2 (sincronización explícita).
- Toolchain de compilación C/C++.
- `v4l2loopback` y headers del kernel.
- `v4l-utils`.
- FFmpeg (opcional) como respaldo de captura; no es requisito de inicio.
  FFmpeg y ffprobe son necesarios para importar y reproducir fondos de video
  o GIF. WebP animado necesita una compilación con soporte de animaciones WebP.
  Los videos de más de 1080p se decodifican con la GPU si se puede: NVDEC necesita el driver NVIDIA y FFmpeg con CUDA; VAAPI necesita un nodo
  render DRM, su driver VAAPI y FFmpeg con VAAPI. Si fallan, se reproduce por CPU.
- `jq` para administrar el registro de modelos.
- Fuente veadotube: `libEGL.so.1` y `libGLESv2.so.2` (libglvnd, Mesa o el
  driver NVIDIA) con `EGL_EXT_platform_device`,
  `EGL_EXT_image_dma_buf_import_modifiers` y `EGL_KHR_surfaceless_context`, y
  un nodo `/dev/dri/renderD*` con syncobj timeline. Se cargan en ejecución: si
  faltan, sólo esa fuente deja de estar disponible.
- veadotube mini 2.2 o posterior (opcional; la última el 17-10-2026), de
  [itch.io](https://olmewe.itch.io/veadotube-mini). Lo instala el usuario:
  Maski no lo distribuye (código cerrado, con sus propios términos) ni lo
  abre. Necesita su opción **PipeWire server** (PipeWire 1.2 o posterior),
  el fondo «transparente», «limitado a 30» y, para las expresiones, su
  servidor WebSocket. La versión completa de veadotube sigue en acceso
  anticipado y no se ha probado.
- Driver NVIDIA, CUDA Toolkit, cuBLAS y cuDNN sólo para aceleración GPU.
