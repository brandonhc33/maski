# Dependencias

## Incluidas ahora

- Tauri 2.
- React + TypeScript + Vite.
- `serde`, `thiserror`.
- `ort` con ONNX Runtime y soporte CPU/CUDA.
- `image` y `rayon` para composición paralela.
- FFmpeg para captura MJPEG/YUYV y salida V4L2.
- `v4l2loopback` como módulo externo del kernel.

## Dependencias del sistema en Linux

- WebKitGTK 4.1 para Tauri 2.
- Toolchain de compilación C/C++.
- `v4l2loopback` y headers del kernel.
- `v4l-utils`.
- FFmpeg para captura, conversión y escritura V4L2.
- `jq` para administrar el registro de modelos.
- Driver NVIDIA, CUDA Toolkit, cuBLAS y cuDNN sólo para aceleración GPU.
