# Salida PipeWire de veadotube mini 2.2 (V0) — 2026-10-14

Prueba de la sección 3 de [`PLAN_VEADOTUBE.md`](../PLAN_VEADOTUBE.md). Las
salidas en bruto están en
[`2026-10-14-veadotube-pipewire/`](2026-10-14-veadotube-pipewire/):
`ejecuciones.txt` (programa de prueba), `analisis.txt` (segmentos y
latencias) y `api-websocket.txt` (API).

## Entorno

| Elemento | Versión |
| --- | --- |
| Sistema | CachyOS, kernel 7.2.9, KDE Plasma 6.7.5 en Wayland (KWin 6.7.5) |
| PipeWire | 1.6.9 (servidor y bibliotecas) |
| GPU | RTX 3060 Ti, módulo abierto de NVIDIA 615.78.08, un único nodo DRM (`/dev/dri/renderD128`) |
| EGL / GL | EGL 1.5 de NVIDIA, OpenGL ES 3.2; `EGL_EXT_image_dma_buf_import_modifiers`, `EGL_EXT_platform_device` |
| Monitores | 1920×1080 a 60, 60 y 75 Hz |
| veadotube mini | 2.2, zip de itch.io (`veadotube-mini-linux-x64.zip`, SHA-256 `247802f6…09eb0`), SDL 3.4.2, renderer `gl`, `wayland: True`; trae `lib/libfunnel.so` y `lib/libfunnel-egl.so` |

## Método

- **Programa de prueba** fuera del repositorio
  (`~/proyectos/maski-probes/veadotube-pw`): Rust con `pipewire` 0.10.1
  (función `v1_2_0`), FFI mínima a EGL/GLES y ioctls DRM de syncobj. Negocia
  como consumidor (DMA-BUF, sólo LINEAR o memoria compartida), espera la
  sincronización explícita, importa el DMA-BUF con `eglCreateImageKHR`, lo lee
  con `glReadPixels` (opcionalmente tras escalar en la GPU) y registra
  formato, intervalos, esperas, coste de lectura y un hash/cobertura de alfa
  por frame.
- **Cliente WebSocket** en Python sin dependencias para la API.
- **Instancia aislada**: para no modificar la configuración del usuario se
  abrió una segunda instancia con `HOME=/tmp/maski-v0/home` y una copia de su
  configuración con fondo transparente. Ventana manipulada con scripts de
  KWin sólo sobre esa instancia. Micrófono de esa instancia conectado a una
  fuente virtual temporal (`module-null-sink`, `Audio/Source/Virtual`) con
  `pw-metadata`; eliminada al terminar.
- Para reproducir audio de prueba hay que usar `pw-play --target 0` y enlazar
  con `pw-link`: `--target` hacia una *fuente* virtual no enlaza y WirePlumber
  cae al altavoz predeterminado.

## 1. Nodo, formato y ritmo

| Propiedad | Valor medido |
| --- | --- |
| `node.name` | `veadotube-mini` (igual en todas las instancias; distinguir por `object.serial` o por el cliente con `application.process.id`) |
| `media.class` / `media.name` | `Stream/Output/Video` / `veadotube mini` |
| Driver | `node.driver = true`, `priority.driver = 1`, `node.supports-request = 1`: modo `FUNNEL_ASYNC` de libfunnel. veadotube marca el ritmo; el consumidor no lo regula. |
| Formatos | `BGRA`, `ABGR`, `RGBA`, `ARGB` (en ese orden); se negocia `BGRA` |
| Tamaño | El área cliente de la ventana: 1920×1057 maximizada, 960×540 y 1280×720 en ventana. No es el avatar cuadrado. |
| FPS anunciados | `0/1` (variable) |
| FPS reales | Los de la app: con «sincronizado» (`frameRate: -1`) el refresco del monitor (60,0 o 75,1 FPS medidos); con «limitado a 30» (`frameRate: 30`), 30,0 FPS con intervalos p50 33,33 ms y p99 33,5 ms |
| Redimensionar | Renegocia el formato en ~3 ms; se pierde un frame (intervalo máx. 66,8 ms a 30 FPS) |

## 2. Memoria

| Prueba | Resultado |
| --- | --- |
| Modificadores ofrecidos | Sólo NVIDIA *block-linear*: `0x300000000606010…15` (sin compresión) y `0x300000000e08010…15` (`c=1`, comprimidos). Ni `LINEAR` ni `DRM_FORMAT_MOD_INVALID`. |
| Modificador negociado | `0x300000000e08014` (bloque de 16 GOB, comprimido); 1 plano, stride 7680 en 1920 px |
| Consumidor sólo `LINEAR` | `Error("no more input formats")` |
| Consumidor sólo memoria compartida (`MemFd`/`MemPtr`) | `Error("no more input formats")` |
| Causa | libfunnel sólo reserva `SPA_DATA_DmaBuf` y descarta los modificadores marcados *external only*; el EGL de NVIDIA marca `LINEAR` así (`0x0[ext]` en `eglQueryDmaBufModifiersEXT`). |
| Sincronización | Explícita obligatoria: 3 datos por buffer (DMA-BUF + 2 `SyncObj`) y meta `SyncTimeline`. Sin anunciar esa meta: `Error("error alloc buffers: Invalid argument")`. `DRM_CAP_SYNCOBJ` y `DRM_CAP_SYNCOBJ_TIMELINE` = 1. |
| `mmap` del DMA-BUF | Funciona (8 847 360 bytes) pero entrega el diseño *block-linear* comprimido, no píxeles lineales, y lee a 83 MB/s (106 ms por frame). No sirve. |
| Importación EGL en la misma GPU | Funciona: `eglCreateImageKHR` 0,27–0,31 ms por buffer (una vez por buffer; veadotube usa 6). Sin el problema entre GPUs que advierte libfunnel: sólo hay una. |
| Espera del punto de adquisición (CPU, `DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT`) | p50 0,006–0,41 ms, p95 0,46–1,4 ms, máx. 5,5 ms |
| Lectura a RAM, 960×540 | p50 0,66–0,81 ms, p95 1,1–2,1 ms |
| Lectura a RAM, 1920×1057 | p50 1,9–2,9 ms, p95 3,4–4,3 ms, máx. 9,3 ms (28,5 ms en la primera ejecución, junto a la prueba de `mmap`) |
| Escalado en GPU 1920×1057 → 1280×720 y lectura | p50 0,9–2,1 ms, p95 2,7–3,2 ms |
| Orden de filas | `glReadPixels` sobre el FBO de la imagen importada devuelve la fila superior primero: no hace falta invertir. |

Las variaciones entre ejecuciones coinciden con otras aplicaciones usando la
GPU (videollamada abierta durante las pruebas).

## 3. Alfa

- Con el fondo de veadotube en «coloreado» (configuración del usuario,
  verde 0,255,0) el video llega **opaco** con el fondo pintado. Hace falta
  «transparente» en las opciones de visualización.
- Con fondo transparente: transparentes con RGB = 0 en todos los casos y
  **ningún** píxel semitransparente con `max(r,g,b) > a`. Con el avatar de
  ciervo por defecto los 1 113 píxeles de borde son negros y no discriminan;
  con el león (139 242 píxeles semitransparentes, colores claros) la razón
  `max(r,g,b)/a` llega exactamente a 1,00. Con alfa recto habría superado 1.
  **El alfa llega premultiplicado**, como documenta libfunnel.
- El interior del león llega con alfa 252–253, no 255; el ciervo llega
  con 255. El origen de ese 1 % no se ha determinado (ajustes del estado o
  imagen fuente) y no afecta al formato.

## 4. Ventana

Medido con la instancia aislada; segmentos de 3,8–6,3 s.

| Estado | «sincronizado» (60 Hz) | «limitado a 30» |
| --- | --- | --- |
| Normal | 59,95 FPS | 29,8–30,3 FPS |
| Minimizada | **19,6 FPS** (intervalos de 51,7 ms) | **30,0 FPS** (p50 33,32 ms, máx. 36,4 ms) |
| En otro escritorio | **19,1 FPS** | no medido |
| Tapada por otra ventana | 59,9 FPS | no medido |

Con «sincronizado», ocultar la ventana baja a ~20 FPS. Con «limitado a 30»
mantiene los 30 FPS de la cámara virtual también minimizada.

## 5. Servidor PipeWire entre sesiones

- Se guarda en `~/.veadotube/data/mini/data.yaml` como `frameServer: true` y
  queda activo al reabrir (comprobado en cuatro arranques).
- No se puede activar por la API: el canal `nodes` sólo expone
  `stateEvents mini` y `boolean mini`, y `instance` sólo devuelve `info`.
- Arranque: archivo de instancia a +1,16 s y nodo PipeWire a +1,28 s del
  lanzamiento. El puerto de la API cambia en cada arranque (`42811`,
  `38163`, `36745`, `34099`…). Al cerrar, el archivo de instancia se borra.
- Al cerrar veadotube, el consumidor recibe `Paused` y luego
  `Error("defined target not found")` en ~6 ms.
- **Bloqueo observado una vez**: tras una secuencia de pruebas (consumidores
  rechazados por LINEAR, memoria compartida y falta de `SyncTimeline`,
  maximizar y reconectar), las conexiones nuevas recibieron
  `Error("Buffer allocation failed")` y después el nodo quedó en
  `error changing node state: Input/output error`. veadotube no registró
  nada; sólo se recuperó al reiniciarlo. No se reprodujo en instancias
  nuevas: la misma secuencia y 30 reconexiones seguidas de 1 s funcionaron.

## 6. API

| Punto | Resultado |
| --- | --- |
| GET | `/?cmd0=nodes&cmd1=stateEvents&cmd2=mini&cmd3=set&cmd4=<estado>` (argumento URL-codificado). Cuerpo en texto de la CLI: `list` y `peek` devuelven nombres por línea; `set` devuelve cuerpo vacío. |
| Cabecera | **Invertida en 2.2**: `Veadotube-Command: Error` en los éxitos y `Success` en los errores (`unknown node type+id`, `missing command`). No sirve para detectar errores. |
| `thumb` por GET/CLI | `missing command`: sólo por WebSocket. |
| WebSocket sin nombre | Marco de cierre `88 00` sin handshake HTTP. |
| WebSocket con `?n=Maski` | `101` y enseguida un mensaje no pedido `instance:{…,"event":"info"}`. |
| `list` | `{"event":"list","states":[{"id","name","thumbHash"}]}`; en 2.2 `id` = `name` (`aaAAA!`, `aaAAA! 2`) |
| `peek` | `{"event":"peek","state":"<id>"}` |
| `thumb` | PNG en base64, **no siempre 128×128**: 128×129 y 139×126 (6,8 y 34,7 KB; mensaje de hasta 46 KB). Estado inexistente: `png` vacío y 0×0. |
| `listen` | Responde con `list` y después `peek` del estado actual. Un `set` desde otro cliente llega como `peek` a los 98,6–100,0 ms. |
| `set` | No responde al emisor; un estado inexistente se ignora sin error. |
| Tiempo de respuesta | 33,3 o 66,5 ms con la app limitada a 30: se atiende una vez por frame. |
| `set` → frame en PipeWire | p50 100,2 ms, máx. 103,4 ms (12 cambios, limitado a 30) |

## 7. Latencia voz → frame

Ráfagas de 350 ms de onda cuadrada de 220 Hz (amplitud 0,8) en la fuente
virtual; el programa capta la misma fuente (`node.latency` 256/48000) y
compara la hora del inicio con el primer frame que cambia.

- **Voz → frame en PipeWire, limitado a 30: p50 57 ms, mín. 39, máx. 71 ms**
  (8 ráfagas). Tras cada ráfaga la imagen cambia en cada frame durante
  690–1 290 ms (boca y animación del estado).
- Falta sumar la composición y la escritura de Maski en `/dev/video10` y el
  consumidor de la cámara. Se mide extremo a extremo en V4. El cuanto del
  grafo bajó a 256 durante la prueba; con el habitual de 1024 (21 ms) la
  captura de veadotube puede tardar algo más.

## 8. Ejecutable

- Instalación: zip de itch.io descomprimido (aquí `~/Downloads/
  veadotube-mini-linux-x64/`), sin la app de itch. El ejecutable
  `veadotube-mini` está en la raíz junto a `lib/`; el registro deduce
  `lib folder` y `app folder` de su ruta, así que no depende del directorio
  de trabajo.
- Argumentos documentados: sólo `-i` (CLI hacia una instancia abierta). Se
  lanza sin argumentos (`args: (none)` en el registro). `lib/input.sh`
  usa internamente `--toolset LinuxInput`; no hay opción documentada para
  abrir un avatar ni arrancar minimizado.
- Datos: `~/.veadotube` (o `$HOME/.veadotube`: con otro `HOME` se crea otra
  carpeta independiente).

## Consecuencias para el plan

- **Fuente de video**: no hay memoria compartida ni `LINEAR`; hay que
  importar el DMA-BUF en la GPU y leerlo a RAM (decisión pendiente, ver
  abajo), con sincronización explícita.
- **Encuadre**: el video es el lienzo de la ventana con el avatar dentro,
  no un cuadrado. El recorte o escalado de Maski parte de ese lienzo; el
  tamaño cambia si se redimensiona la ventana.
- **Configuración recomendada de veadotube**: fondo transparente y
  frecuencia «limitado a 30». Maski no puede fijarlas por la API: debe
  detectarlas (alfa siempre 255, FPS < 25) y explicarlas.
- **Descubrimiento**: varias instancias comparten `node.name`; enlazar por
  `object.serial` del nodo cuyo cliente tiene el PID de la instancia
  (el id del archivo de instancia acaba en el PID en hexadecimal).
- **Reconexión**: detectar el nodo desaparecido (`defined target not
  found`) y el nodo en `error`; en ese caso pedir reiniciar veadotube.
- **Cliente API**: usar WebSocket para `list`, `thumb` y `listen`; no
  confiar en `Veadotube-Command`; acotar mensajes y miniaturas sin suponer
  128×128; tolerar el mensaje inicial `instance`.
