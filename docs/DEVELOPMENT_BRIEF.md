# Brief para continuar Maski con un agente de código

## Objetivo

Construir una aplicación Linux de eliminación de fondo en tiempo real que use
Tauri 2 para la aplicación de escritorio y Rust para todo el pipeline de video.
La salida debe aparecer como `Maski Virtual Camera` para que navegadores y apps
de videollamada la detecten como una webcam normal.

## Estado actual

La UI está creada y el backend ya detecta:

- Dispositivos V4L2.
- Cámaras virtuales.
- Módulo `v4l2loopback`.
- NVIDIA mediante `nvidia-smi`.
- Presencia de un modelo local.

`maski-core` define el trait `SegmentationEngine`. La UI ya abre y valida una
vista previa directa con `getUserMedia`; `start_engine` registra ese estado. La
captura Rust destinada a inferencia y salida V4L2 todavía no está implementada.

## Primera tarea recomendada

Implementar el Hito 1 de `docs/ROADMAP.md`:

1. Crear `crates/maski-video`.
2. Definir `CaptureConfig`, `CaptureWorker` y `CapturedFrame`.
3. Empezar con Linux/V4L2 y 1280x720 a 30 FPS.
4. Usar un canal bounded de capacidad 2.
5. Descartar el frame más antiguo si el consumidor se atrasa.
6. Exponer métricas agregadas, no buffers, hacia Tauri.
7. Detener el hilo limpiamente al cerrar o cambiar cámara.
8. Agregar pruebas de configuración y lifecycle sin requerir webcam.

## Restricciones

- No procesar frames en React.
- No enviar RGBA completo mediante eventos Tauri.
- No ejecutar sudo desde la aplicación.
- No guardar imágenes en disco por defecto.
- No agregar crates nativos sin documentar el motivo.
- Mantener fallback CPU.
- No bloquear el hilo principal de Tauri.
- Mantener el código del modelo separado de captura y salida V4L2.

## Criterios para aprobar cada cambio

- `cargo fmt` limpio.
- `cargo clippy` sin warnings en código nuevo.
- Pruebas unitarias.
- Memoria estable durante pruebas prolongadas.
- Cancelación limpia de threads.
- Errores visibles y accionables en la UI.
