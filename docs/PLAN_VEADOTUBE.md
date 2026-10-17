# Plan: avatar desde veadotube como fuente externa

Fecha: 14-10-2026. Rama `veadotube`, creada desde `dbd20b4` (punta de
`mejoras/plan`). Estado: V0 hecha (el video se importará por EGL/GLES) y V1
hecha (servicio de salida en `service.rs` y fuente de cámara en
`camera_source.rs`, sin regresiones medibles). V2 hecha (composición del
avatar, importación EGL/GLES, `VeadotubeSource`, cambio de fuente en caliente
y validación con veadotube mini real). V3 hecha: V3.1 (`VeadotubeClient`),
V3.2 (expresiones en la pestaña Cámara) y V3.3 (perfiles y bandeja). V4
hecha: V4.1 (iniciar sin webcam), V4.2 (soak de 30 min con veadotube), V4.3
(latencia voz → frame), V4.4 (cámara frente a `dbd20b4`) y V4.5
(documentación). Criterios cumplidos salvo el de la versión completa de
veadotube, que sigue en acceso anticipado (sección 6). V5 (cierre) hecha:
salida limitada a los FPS elegidos, selector «Origen» y la rama fusionada en
`main` y subida el 17-10-2026. Plan cerrado; sólo queda probar veadotube
completo cuando deje el acceso anticipado.

## 1. Decisión

- **Maski no implementa avatares 2D ni 3D**: ni renderer, ni editor, ni
  animación, ni captura de audio propia. El usuario lo decidió el 14-10-2026
  por complejidad. El trabajo anterior (planes y prueba `wgpu`) queda sólo en
  la rama local `avatar-2d`, que no se fusiona.
- **El avatar lo produce una app externa**: veadotube mini ahora y veadotube
  (versión completa) cuando deje el acceso anticipado. Ambas usan la misma
  salida PipeWire y la misma API, así que el cliente se diseña para las dos.
- **Maski hace sólo esto**: detectar la instancia, recibir su video con alfa
  por PipeWire, componerlo sobre el fondo con los espejos y el encuadre de
  Maski, publicarlo en la cámara virtual y cambiar estados (expresiones) por
  la API.
- **Sin captura de ventana, portal ni chroma key.** La salida PipeWire de
  veadotube ya entrega el avatar sin interfaz y con transparencia.
- **No se empaqueta veadotube.** El usuario lo instala; Maski lo detecta.
  Sus términos piden conservar el aviso, prohíben revenderlo, limitan quién
  puede usarlo y prohíben usar sus logos o avatares incluidos para promover
  otro programa o parecer asociado. En la interfaz: sólo el nombre, como
  compatibilidad, sin logos.

## 2. Datos verificados (14-10-2026)

| Tema | Dato | Fuente |
| --- | --- | --- |
| Versión | veadotube mini 2.2 (24-03-2026), Linux x64, SDL 3.4.2, .NET 10. Wayland desde 2.1 (SDL3). Precio libre, código cerrado. | [itch.io](https://olmewe.itch.io/veadotube-mini), [devlog 2.2](https://olmewe.itch.io/veadotube-mini/devlog/1468231/22-fix-integrate-optimise) |
| Salida de video | «PipeWire Video»: requiere mini 2.2 o veadotube 0.6 y activar el servidor PipeWire en la app. Oculta la interfaz y conserva la transparencia. | [Uso con OBS](https://veado.tube/docs/usage/obs/) |
| Emisor | [libfunnel](https://github.com/hoshinolina/libfunnel) (MIT): DMA-BUF sin copia, **alfa siempre premultiplicado**, modos en que el consumidor marca el ritmo. Sólo envía; no implementa recepción. | README de libfunnel |
| Consumidor de referencia | [obs-pwvideo](https://github.com/hoshinolina/obs-pwvideo), sin portales, reconexión automática. **GPL-2.0: consultar su comportamiento, no copiar código.** | README |
| Carpeta de datos | `~/.veadotube`. `instances/<id>`: JSON con `time`, `name`, `id`, `version`, `language`, `server` (`127.0.0.1:2424`). Ignorar JSON inválido o `time` con más de 10 s de antigüedad. Id `mini-<16 hex de arranque>-<8 hex de PID>` o `veado-…`. | [API](https://veado.tube/docs/tech/api/), [datos](https://veado.tube/docs/tech/data/) |
| API | WebSocket `ws://<server>?n=Maski` (rechaza clientes sin nombre); mensajes `nodes:{json}` e `instance:{json}`. GET `http://<server>/?cmd0=nodes&cmd1=…` con cabecera `Veadotube-Command: Success`/`Error`. CLI `veadotube-mini -i 0 nodes stateEvents mini list`. | [API](https://veado.tube/docs/tech/api/) |
| Nodos de mini | `stateEvents` id `mini`: pila de estados del avatar con `list`, `peek`, `thumb` (PNG 128×128 en base64), `set`, `push`, `pop`, `toggle` y `clear`. `boolean` id `mini`: pulsar para hablar. | [Nodos](https://veado.tube/docs/tech/api/nodes/) |
| Avatar mini | Cuatro imágenes por estado: boca cerrada, boca abierta y el parpadeo de cada una. Recomendado ~1024×1024; máximo recomendado 2048×2048. El archivo de avatar es binario por chunks y sólo está documentado en parte: Maski no lo genera. | [Imágenes](https://veado.tube/help/mini/creating-images), [formato](https://veado.tube/docs/tech/file/miniavatar/) |
| Crate | `pipewire` 0.10.1 (19-08-2026, MIT). El sistema de desarrollo tiene PipeWire 1.6.9. Ya figuraba en la fase 5 de `PLAN_MEJORAS.md` para otro uso. | crates.io |

## 3. Resultado de V0 (hecho)

Medido el 14-10-2026 con un programa de prueba sobre `pipewire` 0.10.1 fuera
del repositorio. Detalle y salidas en
[validation/2026-10-14-veadotube-pipewire.md](validation/2026-10-14-veadotube-pipewire.md).

1. **Nodo**: `node.name = veadotube-mini` (igual en todas las instancias),
   `Stream/Output/Video`, `BGRA`/`ABGR`/`RGBA`/`ARGB`, FPS `0/1`. veadotube
   marca el ritmo (`FUNNEL_ASYNC`): refresco del monitor con «sincronizado»,
   30,0 FPS estables con «limitado a 30». El tamaño es el del área cliente de
   la ventana (1920×1057 maximizada), no un cuadrado; redimensionar renegocia
   en ~3 ms perdiendo un frame.
2. **Memoria**: sólo DMA-BUF NVIDIA *block-linear* (negocia
   `0x300000000e08014`, comprimido). Un consumidor sólo `LINEAR` o sólo
   `MemFd`/`MemPtr` recibe `no more input formats`. Sincronización explícita
   obligatoria (2 `SyncObj` y meta `SyncTimeline`). El `mmap` funciona pero
   da el diseño en bloques a 83 MB/s. La importación EGL en la misma GPU
   funciona: 0,3 ms por buffer, espera de adquisición p50 ≤ 0,41 ms, lectura
   1920×1057 p50 1,9–2,9 ms y 0,9–2,1 ms escalando a 1280×720 en la GPU.
3. **Alfa**: premultiplicado (ningún píxel con `max(r,g,b) > a` entre
   139 242 semitransparentes). Sólo con el fondo «transparente» de veadotube;
   con «coloreado» llega opaco con el color pintado.
4. **Ventana**: tapada mantiene el ritmo; minimizada o en otro escritorio
   baja a ~19,5 FPS con «sincronizado» y mantiene 30,0 FPS con «limitado a
   30».
5. **Sesiones**: `frameServer: true` en `data.yaml` persiste; no se activa
   por API. Nodo a +1,28 s del lanzamiento; el puerto de la API cambia en cada
   arranque. Una vez el nodo quedó en `error` tras `Buffer allocation failed`
   y sólo se recuperó reiniciando veadotube; no se reprodujo.
6. **API**: GET `cmd3=set&cmd4=<estado>` funciona; la cabecera
   `Veadotube-Command` llega invertida; `thumb` sólo por WebSocket y no
   siempre 128×128. `set` → frame p50 100,2 ms con la app a 30 FPS.
7. **Voz → frame en PipeWire**: p50 57 ms (39–71) a 30 FPS. Falta el tramo de
   Maski y del consumidor (V4).
8. **Ejecutable**: zip de itch.io con `veadotube-mini` y `lib/`; sólo `-i`
   documentado. Se lanza sin argumentos.

**Decisión de memoria (14-10-2026, usuario)**: importar el DMA-BUF por
EGL/GLES y leerlo a RAM. Descartados Vulkan (más código sin ventaja medida) y
esperar un modo `LINEAR`/compartido de veadotube.

## 4. Arquitectura

- **Servicio de salida** (`service.rs`): dueño de la cámara virtual, el
  compositor, la vista previa y el reloj. La fuente sólo entrega primer plano
  y alfa. veadotube es otra variante de `SourceConfig`; cambiar de fuente no
  cierra `/dev/video10` (con `exclusive_caps=1`, cerrarla hace desaparecer la
  cámara de la llamada).
- **`VeadotubeSource`**: hilo propio con el bucle de `pipewire`; consumidor de
  video enlazado al `object.serial` del nodo `veadotube-mini` cuyo cliente
  tiene el PID de la instancia elegida (varias instancias comparten
  `node.name`), con `node.dont-fallback` para no acabar en otra fuente.
  Ofrece los modificadores que EGL puede importar (`eglQueryDmaBufModifiersEXT`,
  sin los *external only*), la meta `SyncTimeline` y buffers `DmaBuf`.
- **Importación EGL/GLES** (decisión de V0): pantalla EGL de plataforma
  dispositivo sobre el nodo DRM de render, contexto GLES 3 sin superficie en
  el hilo de la fuente. Una `EGLImage`, textura y FBO por buffer de PipeWire
  (se crean una vez y se liberan en `remove_buffer`). Por frame: esperar el
  punto de adquisición con `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`, escalar en la
  GPU al tamaño que necesita el compositor si es menor, `glReadPixels` a un
  slot de `FramePool` y señalar el punto de liberación siempre, incluso al
  descartar. Sólo se lee el más reciente; los demás se devuelven al momento.
  Sin frames durante **1 s** (decisión del 15-10-2026): conserva el último y
  luego muestra el fondo de espera con el estado «veadotube sin señal».
- **Composición premultiplicada** (hecha en V2.1): el compositor mezcla la
  webcam como `fg·a + bg·(1−a)` y el avatar como `fg + bg·(1−a)`, con el alfa
  del cuarto canal; una prueba golden comprueba bordes sin halo.
- **Encuadre** (decisión del 15-10-2026): el video es el lienzo de la ventana
  de veadotube (p. ej. 1920×1057) con el avatar dentro, y cambia de tamaño con
  la ventana. Maski encaja el **lienzo completo, centrado**, en la GPU; los
  márgenes transparentes muestran el fondo. El encuadre fino se hace en
  veadotube (sus ajustes de visualización mueven y escalan el avatar). El
  espejo de cámara y el de composición se aplican al avatar.
- **Ajustes de la webcam con veadotube** (decisiones del 15-10-2026): el fondo
  «Desenfoque» usa el fondo de espera (no hay habitación que desenfocar) y
  brillo y contraste de imagen no se aplican al avatar.
- **Configuración de veadotube**: fondo «transparente» y frecuencia «limitado
  a 30» (no se pueden fijar por la API). Maski detecta video opaco o menos de
  25 FPS y lo explica.
- **Webcam**: con la fuente veadotube no se abre `/dev/video0` ni se crea
  ninguna sesión ONNX. Comprobarlo en las pruebas.
- **Instancia**: con varias abiertas, la fuente usa la de arranque más
  reciente (segundo campo del id del archivo de instancia); con una, ésa.
  Sin selector de instancia (decisión del 16-10-2026): el video y las
  expresiones salen siempre de la misma instancia, la más reciente.
- **Control** (`VeadotubeClient`): descubre instancias en
  `~/.veadotube/instances` con la regla de los 10 s (el puerto cambia en cada
  arranque). WebSocket con `?n=Maski`: `thumb` no existe por GET, `listen`
  sigue los cambios hechos desde veadotube y la cabecera `Veadotube-Command`
  del GET llega invertida en 2.2. Tolera el mensaje inicial `instance`.
  Genérico: pide `list` y usa los `stateEvents` que haya, sin fijar el id
  `mini`, para servir también a la versión completa.
- **Errores del emisor**: nodo desaparecido (`defined target not found`):
  esperar a que reaparezca. Nodo en estado `error`: pedir reiniciar veadotube.
- **Seguridad**: la API es local y sin autenticación. Conectar sólo a
  `127.0.0.1`/`::1` leídos del archivo de instancia; validar el JSON; acotar
  el tamaño de mensajes y miniaturas (en V0, hasta 46 KB y tamaños como
  139×126: no suponer 128×128). Lanzar veadotube sólo desde una ruta elegida
  por el usuario, sin shell.
- **Interfaz**: Fuente (Cámara · veadotube), estado de conexión (no
  encontrado, sin servidor PipeWire, conectado con FPS) y expresiones con
  miniaturas. Sin posición ni tamaño: el encuadre fino se hace en veadotube
  (decisión del 15-10-2026). En V2 sólo un selector mínimo de fuente con su
  estado en la pestaña Cámara (decisión del 15-10-2026). Decisiones del
  16-10-2026 para V3: las expresiones van en la pestaña Cámara, bajo
  «Origen del video», como cuadrícula de miniaturas visible sólo con la
  fuente veadotube (un clic la activa); cada perfil guarda la fuente y la
  expresión preferida, y al aplicarlo cambia de fuente en caliente y pone
  esa expresión si existe en el avatar; la bandeja sólo permite cambiar de
  fuente (submenú «Fuente» con Cámara y veadotube). Decisiones del 16-10-2026
  para V3.3: la expresión preferida es la última elegida en la cuadrícula de
  Maski (autoguardada; los cambios hechos desde veadotube no cuentan); el
  selector y la bandeja guardan la fuente en el perfil activo; si la
  expresión no está en el avatar se avisa y el perfil la conserva; y sólo se
  pone al aplicar el perfil (al elegirlo, al abrir Maski y al iniciar desde
  la bandeja), no cuando veadotube se reinicia.

## 5. Etapas

Jornadas estimadas; revisadas al cerrar V0 (V2 crece por la importación EGL
y la sincronización explícita).

| Etapa | Contenido | Jornadas | Salida |
| --- | --- | --- | --- |
| V0 ✔ | Prueba: instalar veadotube mini 2.2 fuera del repo, activar PipeWire y responder la sección 3 con un programa de prueba (ignorado) sobre `pipewire` 0.10.1. | 1 | Hecha: [validation/2026-10-14-veadotube-pipewire.md](validation/2026-10-14-veadotube-pipewire.md); importación EGL/GLES. |
| V1 ✔ | Servicio de salida independiente de la fuente: terminar y medir el trabajo sin confirmar. | 3–5 | Hecha: [validation/2026-10-14-output-service.md](validation/2026-10-14-output-service.md); cámara sin regresiones medibles. |
| V2 ✔ | `VeadotubeSource`: importación EGL/GLES con sincronización explícita, composición premultiplicada, encuadre del lienzo, cambio de fuente en caliente, pérdida de señal y nodo en error. Productor PipeWire sintético para pruebas deterministas (memoria compartida, que la fuente también acepta). | 5–8 | Hecha: avatar en la cámara virtual sin webcam; [validation/2026-10-15-veadotube-source.md](validation/2026-10-15-veadotube-source.md). |
| V3 ✔ | `VeadotubeClient`, expresiones con miniaturas, perfiles y bandeja. | 3–5 | Hecha: expresiones desde Maski, guardadas por perfil. |
| V4 ✔ | Abrir veadotube desde Maski (opcional; descartado en V4), soak de 30 min, latencia voz → frame, documentación (README, ARCHITECTURE, TEST_PLAN, DEPENDENCIES). | 2–3 | Hecha: criterios cumplidos salvo la versión completa, sin probar (sección 6). |
| V5 ✔ | Cierre tras la revisión del usuario: salida a los FPS elegidos, selector «Origen», fusionar en `main` y subir. | 1 | Hecha: en `main`. |

**Resultado de V1** (14 y 15-10-2026): `dbd20b4` en un worktree frente al
código de V1, soaks de 40 s alternados en orden ABBA en las variantes sin
Fluidez, con Fluidez y con Fluidez, fondo de video y vista previa. Con Fluidez,
30/30,0/30 FPS y 29,9–30,1 máscaras/s en todas las ejecuciones de los dos
árboles; sin Fluidez, 7–8 FPS en ambos por la exposición automática con poca
luz. RSS sin tendencia (variación durante la prueba de −444 a +84 KiB), CPU
del proceso 135–147 % con desenfoque y 108–112 % con video en ambos, y las
demás latencias por etapa iguales. La inferencia p50 con desenfoque es bimodal
(~6 o ~10–12 ms) en los dos árboles y en una variante con el pool de rayon
creado como antes: depende de los relojes de la GPU, no de V1. Los hilos tienen
nombre (`maski-output`, `maski-inference`, `maski-consumer`, `maski-preview`,
`maski-rayon-N`) para medir la CPU por función.

### V2 por puntos

Un commit por punto, cada uno medido frente al anterior cuando toca la
fuente cámara.

| Punto | Contenido | Estado |
| --- | --- | --- |
| V2.1 | Composición del avatar: alfa premultiplicado, «Desenfoque» → fondo de espera, sin brillo ni contraste, espejos. | ✔ |
| V2.2 | Importación DMA-BUF por EGL/GLES (cargados en ejecución) y syncobj timeline en `maski-linux`; encaje del lienzo completo en la GPU. | ✔ |
| V2.3 | `VeadotubeSource`: instancia y nodo por PID, consumidor PipeWire (DMA-BUF y memoria compartida), 1 s sin señal, nodo en error y productor sintético para pruebas. | ✔ |
| V2.4 | Cambio de fuente en caliente en el servicio y selector mínimo en la pestaña Cámara; con veadotube, ni webcam ni sesiones ONNX. | ✔ |
| V2.5 | Validación con veadotube real (instancia aislada): 720p30, descriptores, bordes y cambio en caliente con un consumidor. | ✔ |

**Resultado de V2.1** (15-10-2026): `OutputCompositor` compone el avatar
(`compose_avatar_output_into`) con la mezcla `fg + bg·(1−a)`, genérica por
un parámetro `const` para no ramificar por píxel en el camino de la cámara.
La prueba golden compone un borde blanco con alfa 0–255 sobre blanco (sale
blanco en todo el borde) y sobre negro (sale el alfa); mezclado como la
webcam daría 191 en el píxel de alfa 128 (halo). Soaks ABBA de 40 s de la
cámara frente a `97db968` en
[validation/2026-10-15-avatar-compositor](validation/2026-10-15-avatar-compositor/):
composición p50 con desenfoque 4,1 y 4,0 ms antes frente a 3,9 y 3,5 ms
después; con fondo de video, 2,3 y 2,1 ms frente a 2,2 y 2,0 ms. 30 FPS,
29,9–30,1 máscaras/s y CPU del proceso 131–136 % (desenfoque) y 96–115 %
(video) en ambos árboles. Las dos primeras ejecuciones «después» con video
están en `descartadas/`: una coincidió con un `cargo check` del editor y otra
recompiló dentro de la medición; se repitió el par (rondas 3 y 4). La
inferencia p50 bimodal de V1 apareció también con fondo de video (11,7 y
11,8 ms en la ronda 4, con la GPU en P5 en ambos árboles).

**Resultado de V2.2** (15-10-2026): `maski_linux::dmabuf::GpuImporter` carga
`libEGL.so.1` y `libGLESv2.so.2` con `libloading` 0.9 sólo al crearse (Maski
sigue arrancando sin ellas), crea un contexto GLES 3 sin superficie en el
primer dispositivo EGL con nodo render, importa cada buffer una vez por clave
y `read_fitted` encaja el lienzo completo centrado sobre transparente
(`glBlitFramebuffer` lineal) y lo lee con la fila superior primero.
`maski_linux::syncobj` importa los syncobj del emisor, espera puntos con plazo
y los señala; cada uno se destruye al soltarlo. Pruebas en la RTX 3060 Ti
(controlador 615.78.08), que se omiten sin GPU: números de ioctl contra los
headers del kernel; un syncobj real creado, exportado e importado como lo
hace veadotube (plazo agotado con `ETIME`, señal y espera); y una textura
exportada como DMA-BUF *block-linear* (`AB24`, modificador
`0x300000000606010`) que se reimporta y se lee igual píxel a píxel, y encajada
en un destino más ancho con márgenes transparentes. Con NVIDIA, crear la
imagen exportable de una textura reasigna su memoria: la prueba sube los
píxeles después de exportar. No toca la fuente cámara: sin soak.

**Resultado de V2.3** (15-10-2026): `veadotube.rs` descubre instancias y
`veadotube_source.rs` implementa la fuente (descrita en ARCHITECTURE, «Fuente
veadotube»), todavía sin conectar al servicio. `pipewire` 0.10.1 con la
*feature* `v0_3_34` y las constantes de sincronización explícita declaradas
en Maski, para que la CI (ubuntu-22.04, PipeWire 0.3.48) siga compilando;
CI y scripts instalan `libpipewire-0.3-dev`/`libspa-0.2-dev` o `libpipewire`.
Pruebas:

- Unitarias: id e instancias (caducadas, JSON inválido, nombre distinto del
  id, milisegundos), elección del nodo por la instancia más reciente (sin
  recurrir a una anterior), lectura de memoria compartida en cualquier orden
  de bytes con encaje y límites, y opacidad medida dentro del lienzo.
- Con PipeWire (ignorada): un emisor sintético de memoria compartida en el
  mismo proceso, enlazado por el PID de un archivo de instancia. Llegan
  frames con el color exacto, informe «recibiendo» con el lienzo 32×18 y más
  de 15 FPS; al cerrarlo, sin señal a 1 s y «sin salida PipeWire»; al
  reabrirlo reconecta sola y detecta el video opaco.
- Con veadotube mini 2.2 real (ignorada; instancia aislada en
  `HOME=/tmp/maski-v2/home`, fondo transparente, limitado a 30, ventana
  960×540 y un micrófono inexistente): DMA-BUF *block-linear* con
  sincronización explícita, 30,2 y 29,9 FPS recibidos y entregados en dos
  ejecuciones, lienzo 960×540, no opaco y ningún canal por encima de su
  alfa en todo el frame. El frame volcado a PNG muestra el avatar correcto,
  sin voltear.

Dos errores encontrados al probar: el emisor sintético con `ALLOC_BUFFERS`
entregaba buffers sin memoria compartida (se quitó), y «sin señal» se medía
desde la última entrega a `poll`, de modo que tras una pausa habría saltado
al instante (ahora se mide desde la llegada del frame).

**Resultado de V2.4** (15-10-2026): el servicio guarda la fuente activa
(`ActiveSource`, cámara o veadotube) y `ServiceHandle::set_source` la cambia
en el bucle de salida: arranca la nueva antes de soltar la anterior, responde
con el resultado y nunca cierra `/dev/video10` (descrito en ARCHITECTURE,
«Pipeline recomendado»). Comando `set_source` y selector «Origen del video»
en la pestaña Cámara con el mensaje de estado de veadotube; con el avatar se
desactivan brillo de la webcam, brillo y contraste de imagen y Fluidez, y el
pie muestra «veadotube» o «Sin señal». Con veadotube no se valida la webcam
ni se carga un modelo, tampoco al elegir otro modelo (sólo se marca activo).
Las métricas de veadotube usan «captura» (intervalo entre frames) y
«decodificación» (espera, importación y lectura). El informe de la fuente ya
no lleva el tamaño del lienzo, que nadie usaba. Pruebas:

- UI: el selector cambia en vivo sin detener ni reiniciar el motor, muestra
  el estado y desactiva los ajustes de la webcam (31 pruebas).
- Con hardware (ignorada, `switches_sources_without_closing_the_virtual_camera`):
  emisor sintético, webcam, v4l2loopback y un FFmpeg leyendo `/dev/video10`
  durante todo el recorrido veadotube → cámara → veadotube → veadotube
  cerrado. 30 FPS en cada fase; con veadotube ni descriptor de la webcam ni
  hilo de inferencia; con la cámara, más de 30 máscaras en 4 s; al volver,
  webcam cerrada e inferencia terminada; cerrado veadotube, fondo de espera
  a 30 FPS con «veadotube no está abierto». El descriptor de salida es el
  mismo al final y FFmpeg sigue leyendo. El bucle deja de publicar 360 ms al
  pasar a la cámara (exposición y primer frame) y 127 ms al volver a
  veadotube (detener captura e inferencia); quien lee conserva el último
  frame.

Tres errores encontrados al probar: (1) la prueba veía un hilo
`maski-inference` tras soltar la cámara; con gdb resultó ser un hilo de
`libcuda.so` creado en la primera inferencia, que hereda el nombre y vive
lo que el proceso, no la inferencia (que sí termina y suelta la sesión): la
prueba sigue ahora el TID del hilo propio, el menor. (2) Sin señal, la salida
caía a 23 FPS porque `poll` esperaba 15 ms aunque tocara publicar el fondo
de espera; ahora no espera más allá de ese frame. (3) Si la nueva fuente no
arrancaba, el comando ya había guardado la elección y la interfaz quedaba
con la fuente equivocada; ahora espera la respuesta del servicio (sin
retener su mutex) y sólo guarda la elección si el cambio sale bien.

Soaks ABBA de 40 s de la cámara frente a `73f1aca` en
[validation/2026-10-15-source-switch](validation/2026-10-15-source-switch/):
30/30,0/30 FPS y 29,9–30,0 máscaras/s en todas las ejecuciones de los dos
árboles; CPU del proceso 133–137 % antes y 132–133 % después con
desenfoque, y 101–116 % frente a 100–116 % con fondo de video y vista
previa; variación de RSS de +12 a +80 KiB en ambos. Composición p50 con
desenfoque 3,6–3,9 ms antes y 3,6–3,8 ms después; con video, 2,1–2,6 ms
frente a 2,2–2,7 ms. Con video se repitió el par (rondas 3 y 4) porque la
composición p95 de «después» salió en 3,7 ms: en las ocho ejecuciones va de
2,3 a 3,0 ms antes y de 2,4 a 3,7 ms después, y las dos más altas (3,7 y
3,5 ms) coinciden con conversión p95 de 1,1 y 1,0 ms, un código que V2.4 no
toca; es carga del sistema sobre rayon, no el cambio. En las rondas 3 y 4 la
GPU estaba en P8 en los dos árboles y la inferencia p50 fue ~12 ms en ambos
(la bimodalidad de V1).

**Resultado de V2.5** (15-10-2026): veadotube mini 2.2 (sigue siendo la
última) en una instancia aislada (`HOME=/tmp/maski-v2/home`, fondo
transparente, limitado a 30, ventana 960×540 y un micrófono inexistente).
Detalle en
[validation/2026-10-15-veadotube-source.md](validation/2026-10-15-veadotube-source.md).
La prueba ignorada del servicio acepta ahora la instancia real
(`MASKI_VEADOTUBE_INSTANCES`), mide la cámara virtual con un lector de 5 s
antes de la «videollamada» (v4l2loopback 0.15.4 no admite dos lectores a la
vez), guarda un frame publicado (`MASKI_OUTPUT_DUMP`) y, con
`MASKI_VEADOTUBE_RESTART`, espera a que se cierre y vuelva a abrir
veadotube.

- 720p30: el lector recibe `yuyv422 1280x720` a 30,0 FPS; 30 FPS publicados
  en cada fase con señal y 30,1 y 30,0 FPS recibidos de veadotube.
- Con veadotube, ningún descriptor hacia la webcam ni hilo de inferencia;
  al volver de la cámara, webcam cerrada e inferencia terminada.
- Bordes: ningún canal por encima de su alfa en los 6 563 píxeles
  semitransparentes del frame; sobre un fondo claro, el contorno pasa al
  fondo sin franja.
- Cambio en caliente con FFmpeg leyendo: 364–385 ms hacia la cámara y
  159–162 ms hacia veadotube sin publicar; mismo descriptor de salida y
  FFmpeg vivo al final (27,0 FPS de media en toda la llamada).
- Reinicio de veadotube: al cerrarse quita su nodo y borra su archivo de
  instancia; Maski muestra «no está abierto» con el fondo de espera y se
  reconecta sola 2,1 s después de relanzarlo.

Dos mensajes engañosos encontrados en el reinicio y corregidos: con
veadotube cerrado quedaba fijo «no publica video: activa su servidor
PipeWire» (el temporizador no actualizaba el motivo sin nodo destino) y al
reconectar avisaba de 10 FPS (la ventana de FPS empezaba antes de volver la
señal; ahora empieza en el primer frame de la racha). La prueba sintética
comprueba los dos casos. Los cambios no tocan el bucle de la cámara: sin
soak.

### V3 por puntos

Un commit por punto. Ninguno toca el bucle de la cámara salvo que se diga;
si lo toca, soak ABBA frente al commit anterior.

| Punto | Contenido | Estado |
| --- | --- | --- |
| V3.1 | `VeadotubeClient` sin interfaz: hilo propio, instancia más reciente (la misma regla que la fuente), WebSocket a `127.0.0.1`/`::1` con `?n=Maski`, `nodes` `list` y `stateEvents` genéricos (sin fijar el id `mini`), `list`/`thumb`/`peek`/`listen`/`set`, caché de miniaturas por `thumbHash`, mensajes y miniaturas acotados, reconexión. Pruebas con un servidor WebSocket falso que imita a mini 2.2 y una ignorada con veadotube real aislado. | ✔ |
| V3.2 | Comandos y eventos de expresiones; cuadrícula de miniaturas en la pestaña Cámara bajo «Origen del video», sólo con veadotube. Pruebas UI. | ✔ |
| V3.3 | Perfiles con fuente y expresión preferida (aplicar un perfil cambia de fuente en caliente y pone la expresión si existe) y submenú «Fuente» en la bandeja. Pruebas UI y de migración de perfiles. | ✔ |

**Resultado de V3.1** (16-10-2026): `veadotube_client.rs` (descrito en
ARCHITECTURE, «Cliente de veadotube»), todavía sin conectar a los comandos.
Verificado el mismo día: veadotube mini sigue en 2.2 y `tungstenite` 0.30.0
sigue siendo la última (MIT o Apache-2.0); se usa sólo con `handshake`, sin
TLS. La espera usa `poll` y `eventfd` de `nix` 0.30, ya en el árbol por
`maski-linux`. Detalle en
[validation/2026-10-16-veadotube-client.md](validation/2026-10-16-veadotube-client.md).

- Con veadotube mini 2.2 real (ignorada, instancia aislada en
  `HOME=/tmp/maski-v2/home`, recreada porque `/tmp` se había vaciado):
  estados y miniaturas (128×129 y 139×126, como en V0) 222–247 ms después de
  arrancar el cliente; `set` → aviso del `peek` 93,5–100,0 ms en 24 cambios,
  igual que un cliente Python que manda `set` y espera su `peek`
  (91,7–100,0 ms). Al reiniciar veadotube se reconecta sola a la instancia
  nueva: 2,3 y 2,1 s desde el relanzamiento hasta tener estados y
  miniaturas.
- Con un servidor WebSocket falso que imita a mini 2.2 y unitarias (8
  pruebas):
  miniaturas de tamaños raros, PNG roto, demasiado grande o sin `thumbHash`
  sin repetir la petición, un mensaje mayor que el máximo que corta la
  conexión sólo una vez, `set` desde Maski y desde veadotube, otro avatar
  avisado sólo con un `peek`, reconexión a la instancia más reciente (una
  `veado` con otro id de nodo) y tras un corte, servidor remoto rechazado y
  mensajes reales, inválidos y fuera de límites.

Dos hallazgos: (1) la primera versión esperaba en el socket con un plazo de
lectura de 20 ms y añadía 22–37 ms al `set` (122–137 ms); con el socket no
bloqueante y `poll` desaparece, sin despertar el hilo cada pocos
milisegundos. (2) Al arrancar, veadotube escribe su archivo de instancia sin
`server` y lo añade 0,5 s después: el cliente pasa por «sin servidor» antes
de conectar, y V3.2 no debe presentarlo como un error. No toca el bucle de la
cámara: sin soak.

**Resultado de V3.2** (16-10-2026): comandos `get_veadotube_expressions` y
`set_veadotube_expression`, evento `veadotube-expressions-changed` y
cuadrícula «Expresión» (`ExpressionGrid`) bajo «Origen del video», descritos
en ARCHITECTURE («Cliente de veadotube» y «Estado y comunicación con
React»). El cliente vive mientras la fuente elegida es veadotube, también con
el motor detenido, para poder elegir la expresión antes de iniciar; con la
cámara se suelta. Una instancia sin `server` cuenta como «conectando» 2 s
antes de pasar a «sin servidor»: se comprobó en la instancia aislada que con
`websocket: false` en `data.yaml` el archivo de instancia nunca lo lleva, y
entonces la interfaz pide activar el servidor WebSocket de veadotube.

- Con veadotube mini 2.2 real (ignorada, en
  [validation/2026-10-16-veadotube-expressions](validation/2026-10-16-veadotube-expressions/)):
  la carga del evento lleva las dos miniaturas como `data:image/png` (55,6 KB
  en total) y ningún mensaje; `set` → aviso 93,2–99,9 ms. Al reiniciar
  veadotube el cliente pasa de «no encontrado» a «conectando» y a
  «conectado», sin mostrar «sin servidor».
- UI (33 pruebas, dos nuevas, con el mock ampliado): la cuadrícula sólo
  aparece con veadotube, también con el motor detenido; la expresión activa
  queda marcada al confirmarla veadotube, la activa no se reenvía, un fallo
  se explica y un cambio hecho desde veadotube llega; los mensajes de cada
  estado sin conexión, varios nodos de veadotube completo agrupados por
  nombre (sin los vacíos) y la ventana sin desbordes. La captura
  `cuadricula-mock.png` muestra la cuadrícula con miniaturas de 128×129 y
  139×126, un nombre largo recortado y un estado sin miniatura.
- Rust: mensajes de cada estado y miniaturas como URL `data:`; «conectando»
  y después «sin servidor» con un servidor remoto (9 pruebas del cliente,
  más la ignorada).

El cliente avisa ahora también de su primera instantánea (antes se callaba
si coincidía con la inicial, «no encontrado») y `useEngine` descarta la
respuesta de `get_veadotube_expressions` si llegó un aviso mientras tanto,
para no pisar un estado más nuevo. No toca el bucle de la cámara: sin soak.

**Resultado de V3.3** (16-10-2026): los perfiles (versión 7) guardan
`source` y `expression` (`group`, el id del nodo, y `expression`, el del
estado); al leerlos, los anteriores quedan con la cámara y sin expresión
(`#[serde(default)]`). Aplicar un perfil llama a `apply_profile_source`, que
cambia de fuente como `set_source` y deja la expresión pendiente en el
cliente (`prefer_state`) hasta la primera lista de estados de su nodo. La
bandeja tiene el submenú «Fuente» (Cámara · veadotube, marcada la actual),
que vuelve a la cámara con la cámara y el modelo de `last_active` y guarda la
elección en ese perfil; su «Iniciar» aplica también la fuente y la expresión
del perfil. Todo descrito en ARCHITECTURE («Cliente de veadotube» y «Estado y
comunicación con React»). Detalle en
[validation/2026-10-16-veadotube-profiles](validation/2026-10-16-veadotube-profiles/).

- Con veadotube mini 2.2 real (ignorada, instancia aislada): un cliente
  nuevo con la expresión pendiente desde antes de conectar la pone 192–197 ms
  después de arrancar (cuatro ejecuciones); una inexistente da el aviso
  «La expresión «…» del perfil no está en este avatar de veadotube.» sin
  cambiar la actual; `set` → aviso 66,4–100,2 ms (las dos últimas
  ejecuciones en `cliente-real.txt`). Reiniciado con SIGTERM
  desde «aaAAA! 2», mini vuelve a «aaAAA!», su primer estado, y lo mantiene
  (16 lecturas en 12 s y 36 en 3 min, dos reinicios).
- Rust: con el servidor falso, la pendiente espera sin veadotube y la
  sustituye otra; se pone una sola vez con la primera lista; no se reenvía si
  ya es la actual; sin ese estado o sin ese nodo se avisa; un `set` desde
  Maski quita el aviso; con otra instancia el aviso se borra y no se repone,
  y `None` olvida la pendiente. Migración (9 pruebas de `preferences`): un
  perfil de la versión 4 sale con la cámara y sin expresión; fuente y
  expresión van y vuelven; una fuente desconocida se rechaza, igual que una
  expresión vacía o de más de 256 bytes. Bandeja: el perfil que usa (el
  último guardado o, si no existe, el primero) y la cámara y el modelo con
  que vuelve a la cámara.
- UI (35 pruebas, dos nuevas; el mock carga un store de la versión 4 y
  admite perfiles con fuente y expresión): el perfil de la versión 4 se
  autoguarda con la cámara y sin expresión; elegir un perfil con veadotube
  cambia en caliente (sin detener ni reiniciar el motor) y manda su
  expresión; la elegida en la cuadrícula se autoguarda y un cambio hecho
  desde veadotube no; volver al otro perfil vuelve a la cámara sin
  expresión. Al abrir Maski se aplica la fuente del perfil, el aviso de una
  expresión inexistente aparece junto a la cuadrícula y el perfil la
  conserva, «Actualizar todo» no vuelve a aplicarla, y el selector y un
  cambio de la bandeja (llega como `engine-status-changed`) guardan la
  fuente. La captura `aviso-mock.png` muestra el aviso bajo la cuadrícula.

Tres errores encontrados al probar: (1) el perfil de la versión 4 del mock
llegaba a `apply_profile_source` sin fuente ni expresión (en Tauri Rust los
rellena al leer): se aplica ya normalizado por `createProcessingOptions`.
(2) Al aplicar dos perfiles seguidos, la ventana adoptaba la fuente del
primero al terminar su cambio y podía guardarla en el segundo; ahora sólo
adopta un cambio de `EngineStatus.source` cuando no queda ninguno pendiente y
nunca si el cambio falló. (3) El aviso de una expresión inexistente seguía al
pasar directamente a otra instancia (dos abiertas), porque la sesión nueva
conectaba en la misma vuelta; ahora se borra al soltar la sesión, y la
prueba falla sin la corrección. El submenú de la bandeja no se probó en el
escritorio (no se abre la GUI de Maski en el del usuario). No toca el bucle
de la cámara: sin soak.

### V4 por puntos

Decisiones del usuario del 16-10-2026: Maski no abre veadotube en V4 (sólo
lo detecta); con la fuente veadotube se puede iniciar sin webcam, pero los
perfiles siguen ligados a una cámara; y la instancia aislada de veadotube se
cierra entre pruebas. Su micrófono caía al predeterminado del usuario aunque
`micName` no exista (comprobado el mismo día): mientras corre, se enlaza a
una fuente virtual silenciosa que se quita al terminar.

| Punto | Contenido | Estado |
| --- | --- | --- |
| V4.1 | Iniciar con la fuente veadotube sin webcam conectada. Pruebas UI. | ✔ |
| V4.2 | Soak de 30 min con veadotube real (instancia aislada): 720p30 en un lector de la cámara virtual, sin descriptor de la webcam ni hilo de inferencia, RSS y CPU estables y latencias por etapa. | ✔ |
| V4.3 | Latencia voz → frame de extremo a extremo (ráfaga en una fuente virtual → lector de `/dev/video10`), sin sonido por los altavoces. | ✔ |
| V4.4 | Fuente cámara frente a `dbd20b4`: soaks ABBA de 40 s en las variantes de V1. | ✔ |
| V4.5 | Documentación: README, ARCHITECTURE, TEST_PLAN (todas las pruebas ignoradas con sus variables) y DEPENDENCIES; criterios de aceptación cerrados. | ✔ |

**Resultado de V4.1** (16-10-2026): con la fuente veadotube, «Iniciar cámara»
ya no exige una webcam; Rust no la valida con esa fuente (ya era así) y
publica `selectedCamera: null` en lugar de una ruta vacía. Sin webcam no hay
perfil que guardar: la fuente se elige en cada sesión. Volver a la cámara
sin webcam (con el motor en marcha) responde «No hay ninguna webcam
conectada: conecta una o usa la fuente veadotube» en lugar de una ruta vacía
que no existe. Pruebas: UI (36, una nueva: sin cámaras, el botón sólo se
activa con veadotube, arranca con `cameraPath` vacío y no guarda ningún
perfil) y Rust (el mensaje sin webcam). Con la fuente veadotube no se abre
la webcam ni se carga ningún modelo, así que no toca el bucle de la cámara:
sin soak.

**Resultado de V4.2** (17-10-2026): prueba ignorada
`sustains_the_veadotube_avatar_for_thirty_minutes` en `service.rs`
(`MASKI_SOAK_SECONDS`, 1800 por defecto; `MASKI_VEADOTUBE_INSTANCES`;
`MASKI_SOAK_BACKGROUND` y `MASKI_SOAK_PREVIEW`, como en el soak de la cámara,
que ahora comparte con ella el fondo; `MASKI_SOAK_MIN_FPS`, 27). Arranca el
servicio con la fuente veadotube a 1280×720/30 y desenfoque (con el avatar,
el fondo de espera); un FFmpeg lee la cámara virtual todo el soak y cada 30 s
se anotan FPS, señal, RSS y CPU y se comprueba que no hay descriptor hacia
la webcam ni hilo `maski-inference` y que FFmpeg sigue leyendo. veadotube
mini sigue en 2.2; corrió en la instancia aislada con el envoltorio que le da
un micrófono virtual silencioso y la cierra al terminar. Salidas en
[validation/2026-10-17-veadotube-soak](validation/2026-10-17-veadotube-soak/):

- 1800 s: 30/30,0/30 FPS y señal en las 60 muestras; el lector recibe
  `yuyv422 1280x720`, 54 295 frames a 30,0 FPS. Ningún descriptor de la
  webcam ni hilo de inferencia en ninguna muestra.
- CPU del proceso 49 % (47–51 % en cada muestra): `maski-veadotube` 5,8 %,
  `maski-consumer` 4,8 % (recorre los descriptores de `/proc` cada 500 ms
  para detectar al consumidor), `maski-output` 3,3 % y los 12 hilos de rayon
  2,7–3,1 % cada uno (composición y conversión). GPU en P5 o P8, con un uso
  de toda la GPU del 25–47 %.
- RSS +2,7 MiB (167 028 → 169 756 KiB), casi todo en los primeros 15 min
  (+2,3 MiB, con escalones de 0,3 y 0,9 MiB) y +156 KiB en los últimos 10. En
  los últimos 8 min la memoria anónima sube 12 KiB y la de archivos no
  cambia: se estabiliza, sin crecimiento sostenido.
- Latencias por etapa (p50/p95): captura (intervalo entre frames) 33,3/33,5,
  decodificación (espera, importación y lectura) 2,0/4,0, composición
  1,6/2,2, conversión 0,4/0,9 y escritura 0,2/0,4 ms.

La primera pasada de 30 min (16-10-2026, en `descartadas/`) no vale: a los
~1330 s, durante una llamada, el usuario usó por error la ventana de la
instancia aislada y la cerró. Hasta entonces dio lo mismo (30 FPS en todas
las muestras, CPU ~50 %, lector a 30,0 FPS) y después Maski mostró el fondo
de espera a 30 FPS con «veadotube no está abierto». Desde entonces la ventana
de la aislada se titula «veadotube de PRUEBA de Maski (no usar)». No toca el
bucle de la cámara (el soak de la cámara sólo comparte el fondo): sin soak.

**Resultado de V4.3** (17-10-2026): prueba ignorada
`measures_voice_to_virtual_camera_latency` en `service.rs`
(`MASKI_VOICE_SOURCE`, `MASKI_VOICE_SECONDS`, `MASKI_VOICE_QUANTUM` y
`MASKI_VEADOTUBE_INSTANCES`): ráfagas en la fuente virtual que oye veadotube
→ primer cambio de imagen en un lector V4L2 de `/dev/video10`, con las
ráfagas y la captura de V0. Detalle en
[validation/2026-10-17-veadotube-voice.md](validation/2026-10-17-veadotube-voice.md).

- Cuanto 256 (como en V0), 4 ejecuciones: p50 56,5 ms, p95 71,5 ms,
  42,2–74,3 ms (64 ráfagas). Con el habitual de 1024, 3 ejecuciones: p50
  63,2 ms, p95 84,9 ms, 40,1–90,5 ms (44 ráfagas).
- Frente a V0 hasta PipeWire (p50 57 ms, 39–71) lo que añade Maski no se
  distingue: publica cada frame de veadotube al llegar y sus etapas suman
  ~4 ms, menos que la dispersión entre ejecuciones (p50 de 52,0 a 59,4 ms),
  que viene de la fase con los frames de veadotube y de su captura por SDL en
  bloques de 1024 muestras a 44,1 kHz.
- Ningún sonido por los altavoces: tres pasadas en silencio antes de las
  audibles y, en cada ejecución, `pw-play` enlazado sólo a la entrada del
  loopback (`pw-link -l` guardado durante la reproducción).

Hallazgo: sin un driver propio, la cadena de audio virtual seguía al nodo de
video de veadotube cuando Maski lo leía, que avanza 1024 muestras por frame
(30 720 muestras/s, el 64 % del tiempo real): el WAV de 47,9 s duraba ~75 s.
El loopback de las pruebas va ahora en el grupo del Dummy-Driver
(`pw-loopback -g pipewire.dummy`) y la prueba falla si la fuente no va a
48 kHz (±2 %); se comprobó que salta sin el grupo. No afecta al uso normal:
un micrófono real es su propio driver. No toca el bucle de la cámara: sin
soak.

**Resultado de V4.4** (17-10-2026): la fuente cámara de `eb40557` frente a
`dbd20b4` (worktree en `/tmp` con el `target` en disco, porque `/tmp` es
tmpfs), soaks de 40 s en orden ABBA en las tres variantes de V1, entre las
02:49 y las 02:58, con poca luz y sin otras cargas (ningún `cargo` ni
`rustc` ajeno, las dos cámaras libres antes de cada ejecución). Salidas en
[validation/2026-10-17-camera-vs-dbd20b4](validation/2026-10-17-camera-vs-dbd20b4/):

- Sin Fluidez: 15/15,0/15 FPS y 15,0–15,1 máscaras/s en los dos árboles (la
  exposición automática alarga la captura a 68 ms con poca luz; la prueba
  falla su umbral de 27 FPS en ambos y la CPU por hilo no vale). Inferencia
  p50 12,1–12,4 ms antes y 12,1–12,8 después; composición 3,3–3,4 y 3,3 ms.
- Con Fluidez: 30/30,0/30 FPS y 30,0–30,1 máscaras/s en todas. CPU del
  proceso 147 y 147 % antes y 144 y 143 % después; hilo de inferencia
  42,8–42,9 % frente a 41,6–42,7 %; bucle de salida 7,9–8,0 % frente a
  7,7–7,8 %. Inferencia p50 11,2–11,3 frente a 10,8–11,1 ms; composición
  p50/p95 3,4/3,9 frente a 3,4/3,8–3,9 ms.
- Con Fluidez, fondo de video y vista previa: 30 FPS y 29,9–30,1 máscaras/s;
  CPU 115 y 115 % frente a 111 y 111 %; composición p50 2,2–2,3 frente a
  2,1 ms (p95 2,5–3,3 frente a 2,4; la de 3,3 coincide con la conversión p95
  más alta, 0,8 ms, carga del sistema).
- RSS: variación de +64 a +80 KiB en todas. GPU en P5 o P8 en 18–21 de cada
  20–21 muestras en los dos árboles.

Sin regresiones medibles de la fuente cámara frente a `dbd20b4`; con Fluidez
la CPU del proceso sale 3–4 puntos más baja en el árbol nuevo, en las dos
rondas.

**Resultado de V4.5** (17-10-2026): documentación al día. README: sección
«Avatar con veadotube» (qué configurar en veadotube, origen del video,
expresiones, perfiles con fuente y expresión, submenú «Fuente» de la
bandeja, iniciar sin webcam y lo que no se aplica al avatar) y el camino del
avatar en la arquitectura. ARCHITECTURE: ritmo, coste y latencia de la fuente
veadotube. TEST_PLAN: las 15 pruebas ignoradas con sus requisitos y
variables, el procedimiento de la instancia aislada (con el micrófono virtual
y su reloj), el audio de prueba sin altavoces, la comparación ABBA y lo que
queda manual (el submenú de la bandeja no se probó en el escritorio).
DEPENDENCIES: veadotube mini como aplicación externa y las versiones
verificadas el mismo día (`pipewire` 0.10.1, `tungstenite` 0.30.0,
`libloading` 0.9.0 y `v4l` 0.14.0 siguen siendo las últimas; veadotube mini
sigue en 2.2 y la guía de veadotube confirma la opción «PipeWire server»).
ROADMAP: el hito 6 al día, con la versión completa pendiente. No toca
código: sin soak.

### V5 por puntos (cierre)

Decisiones del usuario del 17-10-2026, al revisar Maski con su veadotube: los
extras de V3 se quedan; menos pruebas (unitarias y comprobaciones cortas, sin
soaks ni mediciones largas salvo que se pidan); la salida no pasa de los FPS
elegidos aunque veadotube vaya más rápido; el selector «Cámara» de abajo pasa
a ser «Origen» (las webcams y veadotube) y la pestaña «Cámara» se llama
«Origen» y sólo muestra las opciones del origen elegido; y al terminar se
fusiona en `main` y se sube.

| Punto | Contenido | Estado |
| --- | --- | --- |
| V5.1 | Salida limitada a los FPS elegidos con la fuente veadotube. | ✔ |
| V5.2 | Selector «Origen» abajo y pestaña «Origen» con sólo las opciones del origen elegido. | ✔ |
| V5.3 | Fusionar `veadotube` (que incluye `mejoras/plan`) en `main` y subirlo. | ✔ |

**Resultado de V5.1** (17-10-2026): en la captura del usuario el pie marcaba
60 FPS: su veadotube va en «sincronizado» (`frameRate: -1`) y el servicio
publicaba cada frame al llegar, 60 por segundo en una cámara virtual de 30.
Ahora `VeadotubeSource` recibe los FPS de salida y `FrameGate` decide qué
frames se leen (descrito en ARCHITECTURE, «Fuente veadotube»); los demás se
liberan sin leerlos de la GPU y cuentan como recibidos, así que el aviso de
menos de 25 FPS y «sin señal» no cambian. Pruebas unitarias: a 60, 75 y
144 Hz salen 299–301 frames en 10 s y nunca dos a menos de 25 ms; tras 2 s sin
frames vuelven 30 por segundo sin ráfaga; a 30 FPS con ±3 ms de jitter y a
20 FPS entran todos (en simulación aguanta hasta ±6 ms). El productor
sintético (30 FPS) sigue pasando su prueba ignorada. No toca el bucle de la
cámara: sin soak.

**Resultado de V5.2** (17-10-2026): el selector «Cámara» de abajo es ahora
«Origen» y lista las webcams y «veadotube»: elegir uno fija la fuente y la
webcam a la vez. En marcha sólo cambia entre la webcam en uso y veadotube (en
caliente, como antes); cambiar de webcam sigue pidiendo detener. Elegir una
webcam la usa como fuente aunque su perfil guardara veadotube: `changeCamera`
sustituye la fuente al aplicar el perfil, que la autoguarda. La pestaña
«Cámara» se llama «Origen» (`SourceTab`) y sólo muestra las opciones del
origen elegido: con veadotube, la ayuda, el estado, las expresiones y
«Espejar avatar»; con la webcam, sus ajustes de imagen y Fluidez (antes
salían desactivados con veadotube). Con veadotube, bajo el selector se lee
que resolución y FPS son los de la salida, y la vista previa ya no añade el
formato de píxel de la webcam. Desaparece el selector «Origen del video».
Pruebas UI: 37, una nueva (con dos webcams, elegir la que tenía un perfil con
veadotube la usa como cámara y lo guarda; en marcha la otra webcam queda
desactivada y veadotube no) y las demás adaptadas. Capturas con el mock
revisadas, fuera del repositorio. Sin cambios en Rust.

**Resultado de V5.3** (17-10-2026): `veadotube`, que contiene `mejoras/plan`,
se fusiona en `main` sin commit de fusión (`main` era su ancestro y el
historial no tiene fusiones) y se sube a `origin`. Antes: ningún archivo de
más de 500 KB ni secretos en lo que se sube, y `origin/main` sin cambios
desde el 22-07-2026.

## 6. Criterios de aceptación

Revisados el 17-10-2026 (V4.5):

- ✔ Con fuente veadotube: 720p30 sostenido (30 min en V4.2), ningún
  descriptor hacia la webcam ni sesión ONNX (V2.4, V2.5 y cada 30 s del soak
  de V4.2), bordes sin halo (prueba golden de V2.1 y los 6 563 píxeles
  semitransparentes de V2.5) y expresión cambiada desde Maski (V3.1–V3.3,
  `set` → aviso en ~100 ms).
- ✔ Cambio Cámara ↔ veadotube sin que la llamada pierda la cámara: el mismo
  descriptor de salida y FFmpeg leyendo durante todo el recorrido (V2.4 y
  V2.5).
- ✔ veadotube cerrado o reiniciado: fondo de espera con «veadotube no está
  abierto» y reconexión sola 2,1 s después de relanzarlo (V2.5); las
  expresiones, en 2,1–2,3 s (V3.1).
- ✔ Fuente cámara sin regresiones medibles frente a `dbd20b4` (V1 y, con
  todo V2–V4, V4.4).
- Abierto: la versión completa de veadotube sigue en acceso anticipado
  (17-10-2026) y no se ha podido probar. Lo que ya la cubre: la fuente acepta
  cualquier nodo cuyo `node.name` empiece por `veadotube` y las instancias
  `veado-…`; el cliente pide `list` y usa los `stateEvents` que haya sin
  fijar el id `mini` (probado con un servidor falso y una instancia `veado`
  con otro id de nodo, V3.1), y la cuadrícula agrupa varios nodos por nombre
  (V3.2).

## 7. Avatar de prueba

Imágenes propias del usuario, fuera del repositorio (no se copian a Maski,
que es MPL-2.0): `/home/brandonhc/proyectos/brandonhc-avatar-2d/veadotube/`.
