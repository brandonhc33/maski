# Plan de pruebas

## Entorno mínimo

- CachyOS o Arch Linux en Wayland.
- Webcam USB o integrada.
- `v4l2loopback`.
- Chrome/Chromium.
- GPU opcional; CPU debe seguir funcionando.

## Pruebas funcionales

1. Enumerar cámara al abrir Maski.
2. Desconectar y reconectar cámara.
3. Cambiar resolución y FPS.
4. Iniciar/detener 20 veces.
5. Ver `Maski Virtual Camera` en Chrome.
6. Abrir la cámara simultáneamente en un consumidor.
7. Probar fondo sólido, blur e imagen.
8. Cambiar de CUDA a CPU durante una sesión nueva.
9. Probar sin modelo y mostrar error comprensible.
10. Suspender y reanudar el equipo.

## Rendimiento

Registrar:

- FPS de entrada, inferencia y salida.
- Latencia p50/p95.
- Frames descartados.
- RAM y VRAM.
- Tiempo de inicio del modelo.

Objetivo MVP en RTX 3060 Ti:

- 1280x720 a 30 FPS.
- Latencia total menor a 80 ms.
- Sin crecimiento sostenido de RAM durante 30 minutos.

## Compatibilidad

- Google Meet en Chromium.
- Discord.
- Zoom.
- Firefox.
- Grabadores que acepten V4L2.
