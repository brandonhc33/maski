# Roadmap

## Hito 0 — Base incluida en este ZIP

- [x] Tauri 2 + React/Vite.
- [x] Workspace Rust 2024.
- [x] UI inicial de Maski.
- [x] Detección de cámaras V4L2.
- [x] Detección de CUDA, modelo y loopback.
- [x] Scripts CachyOS y Ubuntu.
- [x] Contrato de segmentación y pruebas.

## Hito 1 — Captura real

- [x] Agregar `CaptureWorker` con FFmpeg y cola acotada.
- [x] Enumerar formatos soportados mediante V4L2.
- [x] Capturar a 720p/30 FPS cuando la webcam lo admite.
- [x] Entregar métricas básicas de FPS.
- [x] Mostrar preview JPEG procesado desde el pipeline nativo.

Criterio de aceptación: Maski mantiene 30 FPS de captura durante 10 minutos sin
crecimiento continuo de memoria.

Validación del 22-07-2026 (`--release`, 1280×720/30, RVM MobileNetV3 FP32):

- [x] Pipeline estable durante 10 minutos, sin crecimiento de memoria (RSS:
  1.130.832 → 1.130.768 KiB).
- [ ] Rendimiento: 19/22,1/23 FPS mínimo/promedio/máximo; aún no sostiene 30 FPS.

## Hito 2 — Inferencia ONNX

- [x] Integrar ONNX Runtime con CPU.
- [x] Implementar RVM MobileNetV3 y ResNet50.
- [x] Mantener estados recurrentes.
- [x] Añadir CUDA y fallback automático.
- [x] Medir inferencia p50/p95 mediante una ventana móvil visible en la UI.

Criterio: 720p/30 FPS o más en RTX 3060 Ti con latencia total inferior a 80 ms.

## Hito 3 — Composición

- [x] Fondo transparente interno (negro en salida V4L2 sin alfa).
- [x] Fondo sólido.
- [x] Desenfoque regulable.
- [x] Imagen personalizada.
- [x] Feather y threshold.
- [x] Suavizado temporal para reducir parpadeo.

## Hito 4 — Cámara virtual

- [x] Negociar YUYV con `/dev/video10` mediante FFmpeg.
- [x] Escribir frames mediante FFmpeg/V4L2.
- [x] Detectar consumidor conectado.
- [x] Recuperarse al desconectar la webcam.
- [ ] Pruebas con Chrome, Meet, Discord y Zoom.

Implementación del 22-07-2026:

- [x] Detección de lectores V4L2 mediante `/proc`, excluyendo el proceso productor
  y estabilizando cambios durante dos muestras.
- [x] Prueba real productor/consumidor con FFmpeg sobre `/dev/video10`.
- [x] Reapertura automática cada segundo después de perder la webcam, conservando
  el pipeline de salida y buscando el dispositivo por identidad estable de sysfs.
- [x] Reinicio de máscara, suavizado temporal y estados recurrentes al recuperar
  la señal.
- [ ] Validación manual de desconexión física y matriz de aplicaciones según
  `docs/TEST_PLAN.md`.

## Hito 5 — Producto

- [x] Presets por cámara con guardado automático.
- [x] Instancia única con reactivación de la ventana existente.
- [ ] Inicio automático.
- [x] System tray.
- [ ] Paquetes AppImage, `.deb` y Arch/AUR.
- [ ] Diagnóstico exportable.
- [ ] Actualizaciones firmadas.
- [ ] Telemetría opcional y desactivada por defecto.

## Hito 6 — Avatar desde veadotube

Maski no dibuja avatares: recibe el de veadotube por PipeWire y lo publica en
la cámara virtual. Detalle en [`PLAN_VEADOTUBE.md`](PLAN_VEADOTUBE.md).

- [x] Prueba de la salida PipeWire de veadotube mini 2.2 (importación EGL/GLES).
- [x] Servicio de salida independiente de la fuente.
- [x] Fuente veadotube con cambio en caliente desde la cámara.
- [x] Expresiones desde Maski por la API de veadotube, guardadas por perfil,
  y submenú «Fuente» en la bandeja.
- [x] Soak de 30 min, latencia voz → cámara virtual y documentación.
- [ ] Probar la versión completa de veadotube cuando deje el acceso
  anticipado.
