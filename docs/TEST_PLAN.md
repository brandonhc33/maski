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
12. Con poca luz, alternar «Mantener los FPS con poca luz»: activado debe fijar exposición para sostener los
    FPS; desactivado debe devolver el control de exposición a la webcam, permitiendo
    menos FPS. Cambiar en vivo varias veces y comprobar que vuelve la captura.
13. Alternar Luz de la webcam entre Sin cambios, Manual y Automático.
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
- [x] Chrome con Maski detenido (cámara virtual en reposo) (18-10-2026,
  escenario `browsers`): la lista, recibe la imagen de espera y la misma pista
  sigue viva al Iniciar y al Detener. Con el binario de
  `measures_the_idle_output_cpu` como emisor (17-10-2026), Chrome 155 la ve en
  la misma página sin recargar (con `devicechange`), al recargar y en una
  pestaña nueva, y la pierde al cerrarse; Firefox, sólo en una pestaña nueva.
- [ ] Google Meet en Chromium (preview y llamada de prueba).
- [ ] Discord (preview y llamada de prueba).
- [ ] Zoom (preview y llamada de prueba).
- [ ] Firefox. Sólo expone sus cámaras tras conceder permiso a una: con la
  webcam ocupada por Maski hay que elegir «Maski Virtual Camera» en su diálogo.
- [x] FFmpeg como consumidor V4L2 (22-07-2026).

## Validación del Hito 4

Ejecutar con el pipeline activo a 1280×720/30 FPS:

1. Abrir el estado («Todo bien») y confirmar `Webcam: Recibiendo imagen` y
   `Uso: Ninguna app la está usando`.
2. Abrir `/dev/video10` en cada aplicación de la matriz. En menos de un segundo
   debe aparecer `Una app la está usando`; al cerrar la captura debe volver a
   `Ninguna app la está usando` en menos de un segundo.
3. Desconectar físicamente la webcam. El motor debe permanecer en estado activo,
   marcar `Webcam: Sin señal`, publicar 0 FPS y conservar abierta la cámara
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
Usa `python3` con Pillow y numpy: si el de mise o pyenv no los tiene, poner
delante en `PATH` una carpeta con un enlace `python3` a `/usr/bin/python3`.

```bash
npx tauri build --no-bundle
node scripts/native-validation/run.mjs library csp engine cycles errors diagnostics download
node scripts/native-validation/run.mjs tray autostart browsers
cargo build -p maski-app
MASKI_BINARY=target/debug/maski-app node scripts/native-validation/run.mjs hmr
```

Con Maski abierto y el motor detenido la salida sigue abierta en reposo:
`nodesFree(pid)` exige la webcam libre y la salida sólo en manos de Maski, con
un descriptor; sin pid, con la aplicación ya cerrada, ambas libres. `errors`
espera la salida en reposo tras el error de inicio. `tray` acciona los
submenús «Perfil» y «Origen» (antes «Fuente») con el motor detenido y en
marcha: el submenú se rehace al guardar un perfil, elegir detenido no arranca
nada ni vuelve a aplicar la fuente, y en marcha la salida publica el fondo
del perfil con un solo descriptor. `autostart` abre Maski con `--bandeja`
(ventana oculta, icono en la bandeja y cámara virtual en reposo) y comprueba
que abrirlo otra vez muestra la ventana; `engine` comprueba que sin
`--bandeja` se muestra. `browsers` abre Google Chrome antes de Iniciar: lista
«Maski Virtual Camera» y recibe la imagen de espera (`#171923`), Maski cuenta
la llamada, con esa misma pista Iniciar pasa al color publicado y Detener
vuelve a la espera sin cortarla; después mide en marcha la detección del
consumidor en 5 aperturas. El perfil del arnés usa 1280×720 a 30 FPS, el
formato del reposo: con otro, el inicio se rechazaría con Chrome leyendo.

`MASKI_NATIVE_LIBRARY` (200), `MASKI_NATIVE_SWITCHES` (60),
`MASKI_NATIVE_CYCLES` (20), `MASKI_NATIVE_RATE` y `MASKI_NATIVE_CUT_BYTES`
ajustan tamaños; `MASKI_NATIVE_KEEP_LIBRARY=1` reutiliza los fondos generados
(los devuelve a la raíz para repetir la migración). El escenario `library`
genera la biblioteca con el formato anterior, en la raíz de `backgrounds/`, y
comprueba que la primera apertura la lleva entera a `habitual/` con su
resumen en `migracion.log`, sin tocar los originales, y que la segunda no
vuelve a migrar. Importa además en la de espera por IPC (el botón abriría el
selector de archivos del sistema): su miniatura carga por el protocolo de
assets, la habitual no puede borrarla y se borra en la suya. `video` y `csp`
usan `habitual/`.
Los fotogramas capturados de la salida se borran al terminar. Siguen siendo
manuales la reconexión física, el respaldo FFmpeg con una cámara que lo
necesite y las revisiones visuales.

## Respuesta y concurrencia del motor (Fase 3)

Además de las pruebas automáticas, revisar en Tauri nativo:

1. Iniciar y detener mientras se navega entre Fondo, Recorte y Cámara. La
   ventana debe responder durante la carga ONNX y la espera del pipeline;
   los controles de inicio y modelo deben impedir solicitudes duplicadas.
2. Alternar operaciones desde ventana y bandeja; debe existir como máximo
   un pipeline y, al detener, la webcam libre y la salida sólo en manos de
   Maski, con un descriptor (el reposo). Repetir 20 ciclos.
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
frontend y la política sobre el build, no el protocolo nativo. Con las dos
bibliotecas ([`PLAN_FONDOS.md`](PLAN_FONDOS.md)) el arnés está adaptado pero
aún no se ha ejecutado en nativo.

1. Abrir una biblioteca existente: comprobar miniaturas sin perder ids,
   originales ni fondos seleccionados. Una biblioteca con el formato anterior
   se reparte entre `habitual/` y `espera/` según los perfiles, con su
   registro en `migracion.log`. La siguiente apertura no debe volver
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
   funcionan sin infracciones CSP. Comprobar que el protocolo de assets carga
   miniaturas de `backgrounds/habitual/thumbnails` y
   `backgrounds/espera/thumbnails` y rechaza el resto de archivos (también los
   originales) y los recursos remotos. Repetir en
   desarrollo para verificar HMR con su política separada: en escritorio la
   envía Vite como cabecera. Si WebKit conserva una respuesta HTML anterior,
   vaciar su caché para que se aplique.

## Fondos de video — Fase 7

1. Importar MP4, GIF y WebP animado. Comprobar primer frame en la miniatura,
   duración de una vuelta y cambios de imagen al reproducir. WebP estático
   debe continuar como imagen, sin selector de resolución del video.
2. Reproducir 720p y 1080p con vista previa y confirmar un único FFmpeg por
   CPU y 30 FPS de salida. Con un video de más de 1080p en Máxima, `-hwaccel
   cuda` o `vaapi` cuando el equipo lo admite.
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
`MASKI_SOAK_BACKGROUND=/ruta/fondo.video`,
`MASKI_SOAK_SECONDS=40`, `MASKI_SOAK_CPU=1` y `MASKI_SOAK_PRIORITIZE_FPS=1`.
Sin vista previa ni consumidor, el fondo se pausa y esa medición sólo ejercita
la composición del último frame.

## Pruebas ignoradas

Necesitan hardware, PipeWire o tiempo. Se ejecutan una a una con
`cargo test -p <paquete> <nombre> -- --ignored --nocapture` (con `--release`
los soaks y las de veadotube). Entre paréntesis, el valor por defecto.

| Prueba | Requisitos | Variables |
| --- | --- | --- |
| `maski-linux`: `reads_exclusive_caps_from_the_real_virtual_camera` | v4l2loopback con la cámara virtual de Maski | `MASKI_EXPECT_EXCLUSIVE_CAPS` (`1`: espera `exclusive_caps=1`) |
| `maski-linux`: `detects_a_real_v4l2_consumer` | v4l2loopback y FFmpeg; ocupa la cámara virtual | `MASKI_VIRTUAL_CAMERA` (`/dev/video10`) |
| `output::tests::publishes_frames_and_ignores_its_own_descriptor` | v4l2loopback y FFmpeg; ocupa la cámara virtual | `MASKI_VIRTUAL_CAMERA` (`/dev/video10`) |
| `idle_output::tests::keeps_the_virtual_camera_announced_from_idle_to_running_and_back` | v4l2loopback con `exclusive_caps=1`, PipeWire y FFmpeg; ocupa la cámara virtual. Muestrea el anuncio cada 5 ms de reposo a marcha y de vuelta con el mismo descriptor | `MASKI_VIRTUAL_CAMERA` (la «Maski Virtual Camera») |
| `idle_output::tests::measures_the_idle_output_cpu` | v4l2loopback y FFmpeg; ocupa la cámara virtual el doble de la duración. CPU de `maski-reposo` y `maski-consumer` sin y con un lector (en release) | `MASKI_IDLE_SECONDS` (20), `MASKI_VIRTUAL_CAMERA` |
| `capture::tests::applies_and_restores_automatic_exposure` | Una webcam libre con exposición automática | — |
| `pipeline::tests::fp32_cuda_preserves_recurrent_outputs_and_reset` | Pesos FP32, CUDA, cuBLAS y cuDNN | — |
| `pipeline::tests::fp16_cuda_preserves_recurrent_outputs_and_reset` | Pesos FP16, CUDA, cuBLAS y cuDNN | — |
| `pipeline::tests::exports_refiner_comparison` | Una webcam; guarda imágenes de la cámara | `MASKI_REFINER_COMPARISON_DIR` (carpeta de salida, obligatoria), `MASKI_REFINER_COMPARISON_FRAMES` (90), `MASKI_SOAK_MODEL`, `MASKI_SOAK_CPU` |
| `background_video::tests::decodes_with_nvdec_without_software_fallback` | NVIDIA con NVDEC y FFmpeg con CUDA | — |
| `background_migration::tests::migrates_a_copy_of_a_real_library` | Una **copia** de una biblioteca real y de su `profiles.json` (mueve los archivos de la copia) | `MASKI_MIGRATION_LIBRARY` (la copia de `backgrounds/`, obligatoria), `MASKI_MIGRATION_PROFILES` (la copia de `profiles.json`, obligatoria) |
| `service::tests::measures_the_cost_with_and_without_viewers` | Una webcam, v4l2loopback, FFmpeg y un minuto | `MASKI_SOAK_MODEL`. Muestra la CPU a la vista, en reposo y con un lector, y cuánto tarda en despertar |
| `service::tests::sustains_processed_frames_for_ten_minutes` | Una webcam y v4l2loopback | `MASKI_SOAK_SECONDS` (600), `MASKI_SOAK_MIN_FPS` (27), `MASKI_SOAK_MODEL` (`rvm-mobilenetv3-fp32`), `MASKI_SOAK_CPU` (sin CUDA), `MASKI_SOAK_REFINER` (`1` Detalle, `0` Rendimiento; Automática), `MASKI_SOAK_BRIGHTNESS` (`auto` o un porcentaje; sin cambios), `MASKI_SOAK_PRIORITIZE_FPS` (Fluidez), `MASKI_SOAK_TOGGLE_FLUIDITY` (la alterna cada 10 s), `MASKI_SOAK_BACKGROUND` (imagen o carpeta `.video`; desenfoque), y a los 2 s `MASKI_SOAK_SWAP_MODEL`, `MASKI_SOAK_SWAP_BACKEND` (`cpu` o `cuda`) y `MASKI_SOAK_SWAP_REFINER` |
| `veadotube_source::tests::receives_a_shared_memory_producer_and_survives_its_restart` | PipeWire; crea un emisor sintético de memoria compartida en el proceso | — |
| `veadotube_source::tests::receives_a_running_veadotube_through_the_gpu` | veadotube con su servidor PipeWire (instancia aislada) y la GPU | `MASKI_VEADOTUBE_INSTANCES` (`~/.veadotube/instances`), `MASKI_VEADOTUBE_DUMP` (PNG del frame, premultiplicado) |
| `veadotube_client::tests::follows_a_running_veadotube` | veadotube con su servidor WebSocket (instancia aislada) | `MASKI_VEADOTUBE_INSTANCES`, `MASKI_VEADOTUBE_RESTART` (espera a que se cierre y se vuelva a abrir veadotube) |
| `service::tests::switches_sources_without_closing_the_virtual_camera` | Una webcam, v4l2loopback, PipeWire y FFmpeg; lee la cámara virtual | `MASKI_VEADOTUBE_INSTANCES` (sin ella, un emisor sintético), `MASKI_OUTPUT_DUMP` (frame publicado sobre un fondo claro), `MASKI_VEADOTUBE_RESTART` |
| `service::tests::sustains_the_veadotube_avatar_for_thirty_minutes` | veadotube (instancia aislada), v4l2loopback y FFmpeg; lee la cámara virtual todo el soak | `MASKI_VEADOTUBE_INSTANCES`, `MASKI_SOAK_SECONDS` (1800), `MASKI_SOAK_MIN_FPS` (27), `MASKI_SOAK_BACKGROUND`, `MASKI_SOAK_PREVIEW` |
| `service::tests::measures_voice_to_virtual_camera_latency` | veadotube (instancia aislada) oyendo una fuente virtual con reloj, v4l2loopback y ráfagas de audio en esa fuente | `MASKI_VEADOTUBE_INSTANCES`, `MASKI_VOICE_SOURCE` (`maski-sin-microfono`), `MASKI_VOICE_SECONDS` (55), `MASKI_VOICE_QUANTUM` (256) |

Las que leen la cámara virtual fallan si una llamada la está usando
(v4l2loopback 0.15.4 sólo admite un lector en streaming): comprobar antes que
nadie usa `/dev/video0` ni `/dev/video10`. Los soaks se ejecutan
desacoplados (`setsid nohup`) y sin editar el árbol mientras corren: el
editor lanza `cargo check` y puede recompilar dentro de la medición.

## Fuente veadotube

Pruebas de [`PLAN_VEADOTUBE.md`](PLAN_VEADOTUBE.md) con veadotube mini 2.2
(zip de itch.io). Nunca con la instancia ni la configuración del usuario
(`~/.veadotube`): siempre con una **instancia aislada**.

### Instancia aislada

1. `HOME=/tmp/maski-v2/home` con una copia de `~/.veadotube/data/mini`. En
   `data.yaml`: `background: transparent`, `frameServer: true`,
   `websocket: true`, `micName: 'maski-sin-microfono'` y
   `windowName: 'veadotube de PRUEBA de Maski (no usar)'`; en `window.yaml`:
   `frameRate: 30`, `size: [960, 540]` y `maximized: false`. `/tmp` se vacía
   al reiniciar: recrearla. Revisar `micName` antes de cada prueba.
2. Su ventana aparece en el escritorio: avisar antes de una prueba larga para
   que nadie la use ni la cierre.
3. **Micrófono**: con un `micName` inexistente, SDL abre el micrófono
   predeterminado (el real). Antes de lanzarla, crear con
   `pw-loopback -m '[ MONO ]' -g pipewire.dummy` la entrada
   `maski-voz-entrada` (`media.class=Audio/Sink`) y la fuente
   `maski-sin-microfono` (`media.class=Audio/Source`, con `node.description`
   igual al `micName`), las dos con `priority.session=0` y
   `priority.driver=0`. SDL elige por `node.description` y sólo enumera
   `Audio/Source` exacta (no `Audio/Source/Virtual`); un null-sink con esa
   clase no tiene puertos y bloquea a SDL ~12 s. El grupo `pipewire.dummy` le
   da el reloj del sistema: sin él, con Maski leyendo el video, la cadena
   sigue al nodo de video de veadotube, que avanza 1024 muestras por frame (el
   64 % del tiempo real).
4. Lanzarla con ese `HOME` y comprobar en su registro
   (`.veadotube/logs`, `sdl/audio … opening stream`) que SDL abrió
   `maski-sin-microfono`, y con `pw-link -l` que su captura («SDL
   Application») sólo enlaza esa fuente; si no, cerrarla. No mover streams de
   SDL con `pw-metadata`: WirePlumber guardaría el destino para toda «SDL
   Application», también la veadotube del usuario.
5. Cerrarla entre pruebas con SIGTERM sólo al PID de `veadotube-mini` cuyo
   `/proc/PID/environ` tenga ese `HOME` (al cerrarse borra su archivo de
   instancia; `pgrep -f` también encuentra el propio shell), y quitar el
   loopback.

Las pruebas reciben
`MASKI_VEADOTUBE_INSTANCES=/tmp/maski-v2/home/.veadotube/instances`. Los
scripts que siguen estos pasos están fuera del repositorio: un envoltorio
que cancela si `/dev/video10` está en uso o ya hay una aislada, monta el
micrófono, lanza la instancia, ejecuta la orden y al salir lo cierra todo; un
script que la cierra y la reabre al ver «reinicia veadotube ahora» (para
`MASKI_VEADOTUBE_RESTART`), y otro que reproduce las ráfagas de la prueba de
voz.

### Audio de prueba

Nunca por los altavoces. `pw-play --target <fuente>` no enlaza con una fuente
y WirePlumber lo manda al altavoz. Para la prueba de voz:

1. Esperar a «reproduce las ráfagas ahora» en su salida. `pw-play --target 0`
   (no se enlaza solo) con un WAV que empieza con 2 s de silencio; durante
   ese silencio, enlazarlo con `pw-link` sólo a `maski-voz-entrada` y cortarlo
   si aparece cualquier otro enlace.
2. Vigilar los enlaces durante toda la reproducción y cortarla si la prueba
   termina: al salir se quita el loopback y `pw-play` no puede quedar vivo
   sin su destino.
3. Probar siempre antes con el mismo WAV en silencio y revisar `pw-link -l`.

Las ráfagas de V4.3: 18 de 350 ms de onda cuadrada de 220 Hz (amplitud 0,8)
separadas 1,6–2,6 s tras 2 s de silencio (47,9 s). La prueba falla si la
fuente no va a 48 kHz (±2 %), es decir, si le falta el reloj.

### Comparación de la fuente cámara

Frente a otro commit, soaks de 40 s (`MASKI_SOAK_SECONDS=40`) en orden ABBA
en las variantes sin Fluidez, con Fluidez
(`MASKI_SOAK_PRIORITIZE_FPS=1`) y con Fluidez, fondo de video y vista previa
(`MASKI_SOAK_BACKGROUND=<carpeta .video>`). El
commit anterior va en un worktree en `/tmp` con `dist/` y
`models/rvm_mobilenetv3_fp32.onnx` copiados (en las pruebas el modelo se
busca junto al repositorio) y, como `/tmp` es tmpfs, el `target` en disco
(`.cargo/config.toml` con `target-dir`). Compilar los dos árboles con la
orden del soak y `--no-run` hasta que ninguno muestre `Compiling`. Con poca
luz y sin Fluidez la webcam da menos de 27 FPS y la prueba falla su umbral en
los dos árboles; la CPU por hilo de esa variante no vale.

### Pendiente manual

- El submenú **Origen** de la bandeja (antes **Fuente**; Cámara ·
  veadotube, marcado el actual, guarda la elección en el perfil activo) y el
  submenú **Perfil** no se han usado a mano: la lógica tiene pruebas en Rust
  y en la interfaz, y el escenario `tray` del arnés los acciona por dbusmenu
  (pasa el 18-10-2026).
- En una llamada real (Meet, Discord o Zoom): cambiar Cámara ↔ veadotube con
  la llamada abierta, elegir expresiones, aplicar un perfil con veadotube e
  iniciar sin webcam conectada.
- La versión completa de veadotube (en acceso anticipado el 17-10-2026): el
  descubrimiento y el cliente son genéricos, pero no se ha probado.
- Perfil según la app: abrir la cámara desde Chrome, Zen, Discord y Zoom, y
  comprobar el nombre («Discord te está viendo») y el cambio de perfil. La
  identificación tiene pruebas con nombres de ejecutable, no con esas apps.
- Modo mini en el escritorio propio: tamaño, «siempre encima» y vuelta desde una
  ventana maximizada. En X11 (Xvfb con openbox) cambia y recupera el tamaño.
