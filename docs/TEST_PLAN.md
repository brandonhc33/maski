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
11. Comparar el recorte con suavizado temporal al 0%, 65% y 100% en cabello y
    manos en movimiento, verificando reducción de parpadeo sin congelar la máscara.
12. Con poca luz, alternar Fluidez: Sí debe fijar exposición para sostener los
    FPS; No debe devolver el control de exposición a la webcam, permitiendo
    menos FPS. Cambiar en vivo varias veces y comprobar que vuelve la captura.
13. Alternar Brillo de la webcam entre Sin cambios, Manual y Automático.
    Comparar cabello y manos en el recorte y observar saturación y ruido.
    En Automático el valor debe quedarse cerca del de fábrica; al volver a
    Sin cambios o detener debe restaurarse el brillo original. Detener debe
    restaurar también el modo de exposición anterior al inicio.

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

- [x] Chrome/Chromium (preview WebRTC) (08-10-2026, Google Chrome 154 con
  perfil temporal, escenario `browsers`; detección del consumidor < 1 s).
- [ ] Google Meet en Chromium (preview y llamada de prueba).
- [ ] Discord (preview y llamada de prueba).
- [ ] Zoom (preview y llamada de prueba).
- [ ] Firefox. Sólo expone sus cámaras tras conceder permiso a una: con la
  webcam ocupada por Maski hay que elegir «Maski Virtual Camera» en su diálogo.
- [x] FFmpeg como consumidor V4L2 (22-07-2026).

## Validación del Hito 4

Ejecutar con el pipeline activo a 1280×720/30 FPS:

1. Confirmar `Webcam: Conectada` y `Consumidor: En espera` en Maski.
2. Abrir `/dev/video10` en cada aplicación de la matriz. En menos de un segundo
   debe aparecer `Consumidor: Conectado`; al cerrar la captura debe volver a
   `En espera` en menos de un segundo.
3. Desconectar físicamente la webcam. El motor debe permanecer en estado activo,
   marcar `Webcam: Reconectando`, publicar 0 FPS y conservar abierta la cámara
   virtual.
4. Reconectar la webcam al mismo puerto. La imagen debe volver sin intervención
   en aproximadamente 1–2 segundos aunque Linux le asigne otro `/dev/videoN`.
5. Repetir cinco ciclos y comprobar que no queda una máscara anterior, que el
   consumidor no necesita reabrir `/dev/video10` y que el RSS no crece de forma
   sostenida.

La detección V4L2 aislada puede repetirse con:

```bash
cargo test -p maski-linux detects_a_real_v4l2_consumer -- --ignored --nocapture
cargo test -p maski-linux reads_exclusive_caps_from_the_real_virtual_camera -- --ignored --nocapture
```

Con v4l2loopback cargado sin `Maski Virtual Camera` (o sin `exclusive_caps=1`),
el pie debe mostrar «Sin cámara virtual» («Sin exclusive_caps») y el
desplegable de diagnóstico, la explicación y
`sudo ./scripts/load-virtual-camera.sh --reload`. Recargar elimina también las
demás cámaras de v4l2loopback; cerrar antes OBS u otros productores.

## Comparación visual de poca luz (1.9)

Esta revisión necesita confirmación del usuario; no se aprueba con pruebas
sintéticas, métricas de luminancia ni una prueba de rendimiento.

1. Esperar a que termine cualquier prueba de hardware. Mantener la misma luz,
   posición y modelo, con 1280×720/30, Fluidez activada, calidad Automática y
   fondo sólido contrastante. Dejar brillo y contraste de Maski en 100 %:
   esos ajustes se aplican después de la inferencia.
2. Observar «Brillo de la webcam: Sin cambios» durante 20 s. Mover despacio
   manos y cabello, y comprobar el fondo oscuro junto al pelo y la silla.
3. Elegir Automático y esperar 15–20 s para que se estabilice. Repetir los
   movimientos y comparar pérdida de cabello/manos, inclusión del fondo,
   parpadeo, ruido y zonas quemadas. Si el control ya está en su techo,
   Automático puede conservar el mismo brillo: no presupone una mejora.
4. Comparar también Manual con cambios pequeños; volver a Sin cambios y
   detener. Verificar la restauración de brillo y exposición con
   `v4l2-ctl -d /dev/video0 --list-ctrls` (adaptar el nodo a la cámara).
5. Registrar qué modo mejora el recorte, qué defectos quedan y la aprobación
   o rechazo explícito del usuario. El criterio 1.9 permanece abierto hasta
   esa respuesta.

## Validación nativa automatizada (Tauri/WebKitGTK)

`scripts/native-validation/run.mjs` maneja la aplicación real con
`WebKitWebDriver` (`TAURI_WEBVIEW_AUTOMATION=true`), con datos XDG y Descargas
aislados en `/tmp/maski-native`; nunca usa la biblioteca ni los perfiles
personales. Acciona la bandeja por StatusNotifierItem/dbusmenu y comprueba
nodos, descriptores y controles de la webcam con `/proc` y `v4l2-ctl`.
Exige Maski cerrado y los nodos libres; no compilar durante la ejecución.

```bash
npx tauri build --no-bundle
node scripts/native-validation/run.mjs library csp engine cycles errors diagnostics download
cargo build -p maski-app
MASKI_BINARY=target/debug/maski-app node scripts/native-validation/run.mjs hmr
```

`MASKI_NATIVE_LIBRARY` (200), `MASKI_NATIVE_SWITCHES` (60),
`MASKI_NATIVE_CYCLES` (20), `MASKI_NATIVE_RATE` y `MASKI_NATIVE_CUT_BYTES`
ajustan tamaños; `MASKI_NATIVE_KEEP_LIBRARY=1` reutiliza los fondos generados.
Los fotogramas capturados de la salida se borran al terminar. Siguen siendo
manuales la reconexión física, el respaldo FFmpeg con una cámara que lo
necesite y las revisiones visuales.

## Respuesta y concurrencia del motor (Fase 3)

Además de las pruebas automáticas, revisar en Tauri nativo:

1. Iniciar y detener mientras se navega entre Fondo, Recorte y Cámara. La
   ventana debe responder durante la carga ONNX y la espera del pipeline;
   los controles de inicio y modelo deben impedir solicitudes duplicadas.
2. Alternar operaciones desde ventana y bandeja; debe existir como máximo
   un pipeline y los nodos deben quedar libres al detener. Repetir 20 ciclos.
3. Provocar un error de inicio, consultar el estado y volver a iniciar con una
   configuración válida. No debe quedar un estado de transición atascado.

La navegación con IPC simulado comprueba el frontend; no acredita por sí sola
la respuesta de WebKitGTK ni las operaciones concurrentes sobre hardware.
Los puntos 1–3, 5 y 6 y la ruta de error del 7 (webcam retenida por otro
proceso) están acreditados en nativo el 08-10-2026; quedan el 4 y el éxito
del respaldo del 7.

4. Conectar/desconectar la webcam: el selector debe actualizarse por avisos
   de dispositivos. Si falla la vigilancia, usar Actualizar cámaras y comprobar
   el último error en el desplegable de diagnóstico.
5. Descargar un modelo aceptando su licencia, comprobar progreso de bytes,
   verificación y recuperación ante un fallo de red. La navegación debe seguir
   disponible. Los pesos instalados no se alteran si falla tamaño/SHA-256.
6. Usar Exportar diagnóstico: comprobar el JSON en Descargas, sus métricas,
   sistema y últimos errores, y que otra exportación cree otro archivo.
7. Con una cámara que necesite respaldo FFmpeg, provocar un error de captura:
   el detalle debe aparecer en estado y diagnóstico sin bloquear stdout ni
   dejar un proceso o lector huérfano.

## Biblioteca y CSP (Fase 4)

Acreditado en Tauri/WebKitGTK nativo el 08-10-2026 con los escenarios
`library`, `csp` y `hmr`; las pruebas Chromium con IPC simulado comprueban el
frontend y la política sobre el build, no el protocolo nativo.

1. Abrir una biblioteca existente: comprobar miniaturas sin perder ids,
   originales ni fondos seleccionados. La siguiente apertura no debe volver
   a decodificar originales que ya tengan miniatura.
2. Importar PNG, JPEG y WebP, incluidos nombres con espacios/acentos. Probar
   una imagen corrupta y otra de más de 12 MiB: deben mostrar un error sin
   añadir archivos parciales. Eliminar una imagen y reiniciar la aplicación.
3. Elegir imágenes cuadradas, verticales y muy anchas: verificar cover centrado
   sin deformar en miniatura y salida. Mover sliders debe conservar el fondo;
   cambiar rápidamente entre imágenes no debe aplicar una selección antigua.
4. Con una biblioteca grande, registrar duración del primer listado y de los
   siguientes, respuesta de navegación y RSS durante cambios de fondo. El
   límite LRU no limita todo el RSS ni los lectores retenidos.
5. En el build de producción comprobar que preview, miniaturas, IPC y exportación
   funcionan sin infracciones CSP. Comprobar que el protocolo de assets rechaza
   archivos fuera de `backgrounds/thumbnails` y recursos remotos. Repetir en
   desarrollo para verificar HMR con su política separada: en escritorio la
   envía Vite como cabecera. Si WebKit conserva una respuesta HTML anterior,
   vaciar su caché para que se aplique.

## Fondos de video — Fase 7

1. Importar MP4, GIF y WebP animado. Comprobar primer frame en la miniatura,
   duración de una vuelta y cambios de imagen al reproducir. WebP estático
   debe continuar como imagen, sin selector de resolución del video.
2. Reproducir 720p y 1080p con vista previa y confirmar un único FFmpeg,
   `-hwaccel cuda` o `vaapi` cuando el equipo lo admite, y 30 FPS de salida.
   Un dispositivo no disponible debe dar paso a CPU y conservar la cámara.
3. Cerrar la ventana sin consumidor, esperar dos segundos y medir CPU del
   decodificador durante 1,5 s: no debe avanzar. Abrir desde la bandeja o una
   segunda instancia debe reanudar el mismo PID, sin acelerar para ponerse al día.
4. Con la ventana oculta, conectar un consumidor V4L2. Debe reanudar el video;
   al cerrar el consumidor, volver a pausar con el mismo PID. Detener mientras
   está en pausa debe recoger el decodificador y restaurar los controles.

El escenario `video` del arnés nativo incluye los cuatro pasos. La captura
WebDriver de la biblioteca es opcional (`MASKI_NATIVE_SCREENSHOT=1`) porque
puede bloquearse en algunas sesiones gráficas; las comprobaciones usan la
importación real, el DOM, CPU del proceso y frames de la salida V4L2. El arnés
activa la carga inmediata de la miniatura seleccionada para comprobar su
decodificación: WebDriver puede dejar `loading=lazy` en espera aun si está visible.

```bash
MASKI_NATIVE_VIDEO_1080=/ruta/video-1080.mp4 MASKI_NATIVE_VIDEO_4K=/ruta/video-4k.mp4 node scripts/native-validation/run.mjs video
cargo test -p maski-app decodes_with_nvdec_without_software_fallback -- --ignored --nocapture
```

Para repetir la comparación CPU de 40 s con un fondo en movimiento, usar
`MASKI_SOAK_PREVIEW=1` junto con `MASKI_SOAK_BACKGROUND=/ruta/fondo.video`,
`MASKI_SOAK_SECONDS=40`, `MASKI_SOAK_CPU=1` y `MASKI_SOAK_PRIORITIZE_FPS=1`.
Sin vista previa ni consumidor, el fondo se pausa y esa medición sólo ejercita
la composición del último frame.
