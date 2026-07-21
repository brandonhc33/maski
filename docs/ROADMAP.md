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
- [ ] Enumerar formatos soportados mediante V4L2.
- [x] Capturar a 720p/30 FPS cuando la webcam lo admite.
- [x] Entregar métricas básicas de FPS.
- [ ] Mostrar preview mediante stream MJPEG local o textura compartida.

Criterio de aceptación: Maski mantiene 30 FPS de captura durante 10 minutos sin
crecimiento continuo de memoria.

## Hito 2 — Inferencia ONNX

- [x] Integrar ONNX Runtime con CPU.
- [x] Implementar RVM MobileNetV3 y ResNet50.
- [x] Mantener estados recurrentes.
- [x] Añadir CUDA y fallback automático.
- [ ] Medir inferencia p50/p95.

Criterio: 720p/30 FPS o más en RTX 3060 Ti con latencia total inferior a 80 ms.

## Hito 3 — Composición

- [x] Fondo transparente interno (negro en salida V4L2 sin alfa).
- [x] Fondo sólido.
- [x] Desenfoque regulable.
- [x] Imagen personalizada.
- [x] Feather y threshold.
- [ ] Suavizado temporal para reducir parpadeo.

## Hito 4 — Cámara virtual

- [x] Negociar YUYV con `/dev/video10` mediante FFmpeg.
- [x] Escribir frames mediante FFmpeg/V4L2.
- [ ] Detectar consumidor conectado.
- [ ] Recuperarse al desconectar la webcam.
- [ ] Pruebas con Chrome, Meet, Discord y Zoom.

## Hito 5 — Producto

- [ ] Presets.
- [ ] Inicio automático.
- [ ] System tray.
- [ ] Paquetes AppImage, `.deb` y Arch/AUR.
- [ ] Diagnóstico exportable.
- [ ] Actualizaciones firmadas.
- [ ] Telemetría opcional y desactivada por defecto.
