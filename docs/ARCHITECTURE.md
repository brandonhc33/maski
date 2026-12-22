# Arquitectura de Maski

## Principio principal

La WebView de Tauri no participa en el procesamiento de cada frame. React es el
panel de control. Todo el video se procesa en Rust para evitar copias entre
JavaScript y el backend, pausas del recolector de basura y consumo excesivo.

## Módulos

### `maski-core`

No depende de Linux ni de Tauri. Contiene:

- `Mask`: canal alfa del sujeto en bytes.
- `SegmentationQuality`: calidad del perfil (Automática, Rendimiento, Detalle).
- `SegmentationEngine`: contrato común de los modelos. `configure` elige el
  tamaño de entrada para la calidad y la captura (y descarta el estado
  temporal si cambia), `segment` recibe RGB planar NCHW en 0..1 y devuelve un
  `AlphaMap` crudo con las dimensiones reales de la salida, y `reset` limpia
  la memoria recurrente. Umbral, bordes y suavizado temporal son comunes y se
  aplican después en el pipeline.
- `NoopSegmenter`: implementación sin modelo para pruebas.

### `maski-linux`

Capa específica de Linux:

- Enumeración de `/sys/class/video4linux` con QUERYCAP y avisos inotify de `/dev`.
- Identificación de cámaras físicas y virtuales.
- `DeviceOpenWatcher`: avisos inotify `IN_OPEN | IN_CLOSE` sobre un nodo, para
  la detección de consumidores de la cámara virtual.
- Detección de `v4l2loopback`: la salida es el nodo cuyo nombre es exactamente
  `Maski Virtual Camera` (o `MASKI_VIRTUAL_CAMERA_LABEL`); otros loopback no se
  usan. `exclusive_caps` se comprueba por QUERYCAP abriendo en sólo escritura:
  con el valor 1 nunca se anuncian captura y salida a la vez. El detector de
  consumidores no cuenta esa consulta como lector.
- Detección de NVIDIA y bibliotecas CUDA cacheada por proceso en `OnceLock`.
- `dmabuf::GpuImporter`: importación de DMA-BUF por EGL/GLES para la fuente
  veadotube. Carga `libEGL.so.1` y `libGLESv2.so.2` con `dlopen` al crearse,
  así que no son dependencias de enlace. Usa una pantalla de plataforma
  dispositivo y un contexto GLES 3 sin superficie, activo en el hilo que la
  crea; importa cada buffer una vez (`EGLImage`, textura y FBO por clave) y
  encaja el lienzo completo centrado en el tamaño de salida antes de leerlo
  con `glReadPixels`. Omite los modificadores *external only*, que no admiten
  un FBO.
- `syncobj`: syncobj timeline de DRM (importar el descriptor del emisor,
  esperar el punto de adquisición con plazo y señalar el de liberación) con
  ioctls del núcleo DRM, comunes a todos los drivers.

### `src-tauri`

Orquestador de escritorio:

- Estado compartido de la sesión.
- Comandos invocables desde React.
- Inicio, detención y métricas del pipeline nativo.
- Carga e intercambio en vivo de modelos.
- Bandeja, cámara virtual en reposo (`idle_output`) y abrir al iniciar sesión
  (`autostart`).
- Empaquetado y configuración de permisos.

Los comandos de inicio, detención, cambio de modelo, biblioteca y diagnóstico
del sistema son asíncronos y ejecutan el trabajo bloqueante con
`tauri::async_runtime::spawn_blocking`. Cada worker posee un `AppHandle` y
obtiene el estado allí; no cruza un préstamo de `State` ni un guard de mutex
por un `await`. `AppState::engine_operation` serializa el ciclo de vida,
incluida la bandeja. Los mutex de estado y servicio se usan brevemente;
ONNX y `ServiceHandle::stop` nunca retienen esos bloqueos. Consultas y
ajustes pueden continuar durante una transición. La bandeja decide su acción
y publica los errores dentro de la misma operación para evitar estado tardío.

### Frontend

La ventana usa un grid `auto 1fr auto` con cabecera, espacio de trabajo y estado.
Sólo el panel de ajustes y la biblioteca permiten scroll; la vista previa se
adapta con `object-fit: contain`.

La ventana nativa es opaca, con fondo `#090b10`. La ruta transparente pierde
contenido durante repintados parciales en el entorno KDE/Wayland con WebKitGTK
validado, aunque el DOM conserve sus estilos y dimensiones. La comparación
con ventana opaca corrige tanto desarrollo como producción sin forzar
repintados ni cambiar los efectos de React. Las esquinas exteriores no dejan
ver el escritorio. El diagnóstico y sus límites están en
`validation/2026-10-08-window-rendering.md`.

- `useEngine`: dispositivos, modelos, comandos de motor y suscripciones a eventos.
- `useProfiles`: captura, efectos y persistencia por cámara; utiliza un único
  constructor `createProcessingOptions` para cargar y normalizar los ajustes,
  también la fuente y la expresión de veadotube de cada perfil.
- `useBackgrounds`: importación, selección y eliminación de fondos.
- `App.tsx`: distribución y navegación entre Fondo / Recorte / Cámara (Avatar
  con veadotube), y el diálogo «Configuración» (`SettingsDialog`).
- `StageBar`: el estado en palabras y el botón principal
  (Encender / Pausar / Volver). `QuickBar`: origen, espejo de composición y
  salud (`HealthDetails`, con las medidas y el diagnóstico).
- `useTheme`: tema oscuro, claro o del sistema. Es de la ventana, no del
  perfil: se guarda en `localStorage`.
- Figtree va incluida en la aplicación (`@fontsource-variable/figtree`, OFL):
  la CSP no permite fuentes remotas. Ningún texto baja de 13 px.

El frontend se limita a:

- Seleccionar cámara, resolución y FPS.
- Elegir efecto de fondo.
- Cambiar parámetros del modelo.
- Mostrar estado, FPS, latencia y errores.
- Guardar presets.

## Pipeline recomendado

```text
maski-output (servicio: reloj, compositor, /dev/video10, vista previa)
  └─ fuente activa, una a la vez e intercambiable en caliente
      ├─ CameraSource
      │   ├─ captura V4L2 ── canal bounded(2) ──▶ maski-output
      │   └─ maski-inference ◀── canal bounded(1) ── maski-output
      │        └─ última máscara compartida ──▶ maski-output
      └─ VeadotubeSource
          └─ maski-veadotube (PipeWire, EGL) ── canal bounded(1) ──▶ maski-output
```

El servicio de salida (`service.rs`) es dueño de la cámara virtual, la
detección de consumidores, el compositor, la vista previa, el reloj de la
espera y las métricas publicadas. La fuente sólo entrega el primer plano:
`CameraSource` (`camera_source.rs`) posee la captura, la inferencia RVM y los
controles de exposición y brillo de la webcam, y entrega el frame con la
última máscara; `VeadotubeSource` entrega el avatar con alfa premultiplicado
(ver «Fuente veadotube»). Soltar la cámara restaura esos controles, detiene
la captura y espera a la inferencia, que posee la sesión ONNX.

**Fuentes intercambiables**: `ActiveSource` envuelve la fuente activa y
`SourceConfig` describe la siguiente. `ServiceHandle::set_source` la manda al
bucle de salida, que arranca la nueva antes de soltar la anterior: si no
arranca, sigue la actual y el servicio responde con el error. La cámara
virtual nunca se cierra (con `exclusive_caps=1`, cerrarla haría desaparecer
la cámara de la llamada). Mientras arranca una y se suelta la otra el bucle
no publica y quien lee conserva el último frame: unos 360 ms al pasar a la
cámara (exposición y primer frame de la captura) y 130 ms al volver a
veadotube (detener la captura y unir la inferencia), medidos en la prueba
ignorada `switches_sources_without_closing_the_virtual_camera`. Tras el
cambio se vacían las métricas y el estado queda «sin señal» hasta el primer
frame. Con veadotube no se abre la webcam ni se crea ninguna sesión ONNX: ni
al iniciar ni al cambiar de modelo, que sólo se marca como activo y se carga
al volver a la cámara. Por eso se puede iniciar sin webcam conectada (sin
ella no hay perfil que guardar: los perfiles son por cámara). Los hilos que CUDA crea en la primera inferencia
heredan el nombre `maski-inference` y siguen vivos tras soltar la cámara;
son del controlador, no de una sesión.

Las colas deben ser acotadas. Cuando el motor no alcance el FPS de entrada,
Maski debe descartar frames viejos y procesar siempre el más reciente. Para una
cámara virtual importa más la latencia que conservar cada frame.

## Formatos

1. Captura preferida: MJPEG o YUYV desde V4L2.
2. Conversión interna: RGB o RGBA.
3. Entrada ONNX: tensor NCHW `f32`/`f16` normalizado.
4. Composición: RGBA.
5. Salida: RGB24 o YUYV según lo aceptado por `v4l2loopback`.

## Integración ONNX

Backend implementado: crate `ort` con ONNX Runtime.

Execution providers:

1. CUDA para NVIDIA.
2. CPU como fallback obligatorio.
3. TensorRT como optimización posterior, no para el MVP.

El adaptador RVM mantiene cuatro estados recurrentes entre frames y los reinicia
al cambiar de modelo. Después de threshold y feather, un EMA configurable filtra
el canal alfa entre frames; su historial también se reinicia al cambiar de modelo.
El modelo nuevo se carga antes de sustituir al anterior.

Las sesiones CPU, CUDA y de respaldo CPU se crean con
`intra_threads = min(4, ceil(available_parallelism / 2))`
(uno si no se puede consultar)
y `GraphOptimizationLevel::Level3`. En `ort` 2.0.0-rc.12 ese nivel es layout;
el default de ONNX Runtime 1.24.2 era `All`, que también incluye el nivel 4
para tipos no soportados. No se cambian ejecución secuencial, spinning,
arena ni opciones del provider CUDA.

`RecurrentState` contiene `RecurrentTensors<f32>` o `RecurrentTensors<f16>`:
cuatro tensores cero iniciales y el último conjunto de cuatro salidas
propietarias. `SessionOutputs::remove` comparte el `OrtValue` mediante `Arc`,
incluida la vida útil de su sesión; el siguiente `run` toma vistas prestadas
sin copiar datos ni dimensiones. Sólo se sustituye el conjunto después de
validar todas las salidas. Un error conserva el estado anterior y `reset`
suelta las salidas para volver a los ceros sin asignaciones.

En el backend CUDA real, `RecurrentTensors` también conserva un `CudaBinding`.
Los cuatro ceros se transfieren una vez al cargar con `Tensor::to(CUDA, 0)`,
la operación síncrona de rc.12. `bind_input` toma los estados residentes en
GPU y transfiere la fuente desde CPU. `bind_output_to_device` solicita
`r1o..r4o` en CUDA y `pha` en CPU; `fgr`, que no usa el compositor, no se
solicita. Se sincronizan entradas antes de `run_binding` y salidas antes de
extraer el alfa. Nunca se extraen los estados GPU como slices CPU; sólo se
inspecciona su tipo y `MemoryInfo` para verificar el dispositivo real.

El binding se limpia después de cada llamada, incluso ante error, para que
ORT asigne las siguientes salidas sin sobrescribir los estados anteriores.
Los cuatro outputs propietarios sobreviven a esa limpieza y se prestan al
frame siguiente sin copiar datos/dimensiones en Rust. Si una llamada falla,
se intenta sincronizar el trabajo pendiente antes de limpiar y se conserva
el conjunto anterior. `MemoryInfo` no implementa `Send` en rc.12: sus dos
descriptores se crean localmente en cada llamada; `IoBinding` sí implementa
`Send`, permitiendo la carga fuera del bucle y el intercambio por el canal.

CPU y el respaldo conservan `Session::run` y estados en CPU. La preparación
del binding y de los ceros CUDA forma parte del intento de carga CUDA; si
falla, se usa el mismo respaldo CPU existente. No se alteran los ajustes de
sesión ni provider; tamaño de `src` y ratio vienen de `RvmInput`. Las sincronizaciones explícitas del
provider CUDA 1.24.2 llaman a `cudaDeviceSynchronize`; su coste se incluye
en la medición de inferencia y puede depender de otra actividad de la GPU.

## Captura y salida

La captura lee V4L2 por mmap con el crate `v4l` y decodifica MJPEG con
`zune-jpeg` o YUYV con `yuvutils-rs`; FFmpeg queda como respaldo para formatos
que no soportamos o si falla el inicio de la captura directa. Es opcional:
`start` no comprueba su presencia; sólo el lanzamiento del respaldo devuelve
un error específico si falta el ejecutable. La salida compuesta se convierte
a YUYV BT.601 de rango limitado con `yuvutils-rs` y se escribe en `/dev/video10` con `write()`, que en
v4l2loopback publica cada frame en el acto. Rust mantiene colas acotadas,
inferencia ONNX y composición paralela.

La captura conserva seis buffers RGBA en `FramePool` para la cola de dos
frames, el frame del bucle principal y los dos de inferencia (cola y trabajo),
más el frame en decodificación. Composición conserva tres: dos pueden estar
en vista previa (cola de capacidad uno y codificación) y uno en escritura.
`Arc::get_mut` permite reutilizar únicamente slots sin lectores externos; si
no hay uno libre se descarta el frame, sin bloquear ni hacer crecer el pool.
La vista previa sigue recibiendo uno de cada dos frames por `try_send`.

El compositor escribe en un destino prestado, conserva un scratch de tono y
recalcula la LUT sólo al cambiar brillo o contraste. La caché de fondos
uniformes guarda un único color RGBA al tamaño fijo del compositor, incluido
el negro del modo transparente. Al perder la máscara, sobrescribe el destino
completo con el fondo. El decodificador JPEG y el escalado aún usan memoria
temporal propia del algoritmo.

El desenfoque y la vista previa usan `fast_image_resize` con convolución
bilineal (el filtro Triangle anterior), fuentes RGBA prestadas y escaladores
persistentes con scratch reutilizable. El fondo reducido del desenfoque se
actualiza cada tres frames; sólo se modifica su `Arc` exclusivo una vez
terminada la composición anterior. La ampliación bilineal de ese fondo sigue
integrada en el compositor. La vista previa conserva buffers de RGBA reducido,
RGB y JPEG, el límite de 640 px, calidad 72 y las dimensiones originales en
el evento; base64 y el codificador JPEG todavía pueden asignar.

Los fondos de imagen usan Lanczos3 y recorte proporcional cover centrado al
tamaño de salida.
Su escalado SIMD usa F32 para evitar recortar los lóbulos negativos entre
pasadas, como hacía `image::resize`; el scratch flotante se libera después de
actualizar la caché. Los canales se filtran por separado, sin premultiplicar
alfa. La caché identifica la fuente mediante `Weak`, sin retener sus píxeles ni
confundir una dirección reutilizada por el asignador.

`RvmInput` fija el tamaño de `src` y `downsample_ratio`: `RvmInput::BASE`
(256×144, ratio 1,0) o `RvmInput::REFINED` (640×360, ratio 0,4). La red base
trabaja a `src × ratio` (256×144 en ambos) y los estados recurrentes tienen
la misma forma; el refinador devuelve `pha` al tamaño de `src`.
`RvmInputPolicy::Automatic` elige REFINED sólo si el modelo corre realmente en
CUDA y la captura mide al menos 640×360; en CPU el margen del hilo de
inferencia es insuficiente y ampliar capturas menores no añade detalle.
`RvmInputPolicy::Fixed` corresponde a las calidades Rendimiento y Detalle
del perfil (`segmentationQuality`). La política forma parte de
`NativeEffectSettings` y el hilo de inferencia la resuelve en cada frame con
el backend real; si la entrada cambia, recrea el preprocesador y reinicia
estados recurrentes, historial temporal y métricas del modelo.

`InferencePreprocessor` pertenece al hilo de inferencia y reduce el frame
prestado al tamaño de `src` mediante convolución bilineal, con filtrado al
reducir para evitar aliasing. Conserva su escalador y un buffer RGBA reducido
entre frames. Después separa RGB en un tensor NCHW normalizado a 0..1,
ignorando alfa. El `Vec<f32>` del tensor todavía se asigna por frame y se
entrega a ONNX; FP16 todavía convierte la fuente a otro `Vec<f16>`. El alfa se
copia/convierte a `Vec<f32>` junto con las dimensiones leídas de la forma de
`pha`; nunca se suponen. La reutilización de los estados ONNX se describe en
Integración ONNX; no implica cero asignaciones en inferencia.

`process_alpha` usa esas dimensiones. Umbral y transición actúan sobre el
valor alfa; los radios de morfología y feather se escalan por `ancho / 256`
para cubrir la misma fracción del frame con cualquier entrada. Ambas pasadas
son O(n): van Herk/Gil-Werman para máximo/mínimo y suma deslizante para el
desenfoque de caja, con bordes replicados. El suavizado temporal reinicia su
historial si cambia el tamaño. El compositor deriva sus mapas de
interpolación del tamaño de la máscara recibida; sin máscara usa una máscara
transparente de 1×1 y publica sólo el fondo.

«Brillo de la webcam» usa el control V4L2 `brightness` con su propio
descriptor (`CameraBrightness`). En modo manual fija un porcentaje del rango
anunciado; en automático el hilo de inferencia mide la luminancia de la
persona ponderada por el alfa sobre el frame reducido que vio el modelo, y
el bucle principal corrige una vez por segundo hacia un objetivo con zona
muerta. Soltar el control restaura el valor original: al volver a Sin
cambios, al desconectar la webcam y al detener. «Brillo/Contraste de
imagen», en cambio, sólo modifican la señal publicada.

La salida virtual permanece abierta mientras Maski está abierto, también con el
motor detenido (ver abajo). Si la captura física termina, el
pipeline conserva la salida y vuelve a abrir la webcam cada segundo; la busca
primero por su identidad canónica en sysfs, porque el número `/dev/videoN` puede
cambiar al reconectarla. Al regresar la señal se reinician la máscara temporal y
los cuatro estados recurrentes de RVM.

**Cámara virtual en reposo** (`idle_output.rs`). Con `exclusive_caps=1`,
v4l2loopback sólo anuncia `/dev/video10` como cámara mientras alguien escribe
en él, y empezar o dejar de escribir no genera eventos udev: Chrome la ve en
caliente (con `devicechange`) y Firefox sólo en una pestaña nueva. Por eso
Maski la mantiene abierta con el motor detenido: al abrirse
(`open_at_launch`, en `setup` tras la migración de fondos y fuera del hilo
principal; aplica los ajustes del último perfil si la ventana aún no envió los
suyos), al detener y si falla un inicio (`resume`). El hilo `maski-reposo`
publica la vista de espera del último perfil a los FPS de la salida, con el
formato de ese perfil (1280×720 a 30 FPS sin perfiles).
`OutputCompositor::in_standby` empieza sin fundido y `compose_standby_into` no
prepara el fondo habitual: un video habitual ni arranca su decodificador.
`StandbyFrames` sólo recompone y convierte a YUYV si cambia lo que se ve (el
fondo de espera, su espejo o el de composición), si hay un frame nuevo del
video de espera porque alguien mira (como en Pausa) o hasta que el fondo está
listo; si no, reescribe el último frame convertido (0,5 % de CPU a 1280×720 y
30 FPS con una imagen). Sin primer plano a la vista, el compositor copia el
fondo en lugar de mezclarlo píxel a píxel (`copy_background`), también en
pausa. En reposo el video usa la menor de sus resoluciones que cubre la salida,
aunque el perfil prefiera otra mayor, y tras 10 s sin nadie mirando se cierra
FFmpeg y queda la última imagen (`VIDEO_RELEASE_DELAY`). Sin `exclusive_caps=1` no hay reposo: los navegadores no la listan
igualmente y tenerla abierta impediría recargar el módulo como propone la
ventana; con ella abierta, recargarlo exige salir de Maski. Sin «Maski Virtual
Camera» se reintenta cuando `device_watch` avisa de cambios en `/dev`, por
ejemplo al cargar el módulo.

**Entrega del descriptor.** Iniciar no cierra la salida: `check_start`
comprueba el formato antes de cargar el modelo y `claim`, justo antes de
`service::start`, detiene el reposo y pasa la salida en `OutputConfig.device`,
para que la imagen de espera se congele lo menos posible. Las reglas comparan
ancho, alto y FPS (`OutputFormat`): con el mismo formato el servicio recibe el
descriptor; con otro y sin lector, la salida se cierra y el servicio la abre
con el suyo; con otro y una llamada leyendo, el inicio se rechaza («Una llamada
está usando la cámara virtual a 1280×720 a 30 FPS. Ciérrala o usa un perfil
con ese formato…»), porque cambiarlo la cortaría. `has_readers` responde que
sí ante la duda. El hilo `maski-output` devuelve la salida al terminar
(`ServiceHandle::stop`) o en un inicio fallido (`StartError`), salvo si falló
una escritura, y vuelve al reposo. Sólo «Salir» (`quit_impl`) la cierra; en
`RunEvent::Exit` no se une el hilo del reposo, que podría estar esperando al
principal para actualizar la bandeja. `EngineStatus.idle_output` lo indica y,
detenido, el mensaje es «Motor detenido · la cámara virtual muestra la imagen
de espera» o «… · una llamada ve la imagen de espera».

**Consumidores.** El hilo `maski-consumer`, del servicio o del reposo,
inspecciona en `/proc` los descriptores de lectura del nodo, excluyendo el
propio del productor (abierto con `O_RDWR`), y `ConsumerTracker` confirma cada
cambio con dos observaciones. Cada barrido cuesta ~17 ms de CPU: el hilo barre
cuando `DeviceOpenWatcher` avisa de que alguien abrió o cerró el nodo, cada
500 ms mientras confirma un cambio y cada 5 s como respaldo, porque los
descriptores heredados o pasados entre procesos no avisan; sin inotify, cada
500 ms. Con 1280×720 a 30 FPS pasó de 3,2–3,4 % a 0,9–1,3 % de CPU; cualquier
apertura despierta un barrido, también la de quien sólo consulta el nodo (en el
escritorio de prueba, otro proceso lo abría cuatro veces cada 3 s mientras se
anunciaba).

## Fuente veadotube

`VeadotubeSource` (`veadotube_source.rs`) recibe el avatar de veadotube por
PipeWire en el hilo `maski-veadotube`, que posee el bucle de PipeWire, el
importador EGL y los syncobj. Nunca abre la webcam ni carga modelos.

- **Instancia y nodo**: cada 250 ms lee `~/.veadotube/instances`
  (`veadotube.rs`: JSON válido, `time` de hace menos de 10 s y el PID del id)
  y elige la instancia de arranque más reciente. Conecta con el nodo
  `Stream/Output/Video` cuyo `node.name` empieza por `veadotube` y cuyo
  cliente tiene ese PID (`pipewire.sec.pid`); varias instancias comparten
  `node.name`. Sin archivos de instancia usa el nodo más nuevo. El stream
  apunta al `object.serial` con `node.dont-fallback` y `node.dont-reconnect`:
  la propia fuente reconecta cuando cambia el nodo o el stream falla, con un
  reintento por segundo como máximo.
- **Negociación**: ofrece primero DMA-BUF con los modificadores que EGL lee y
  después memoria compartida (el emisor sintético de las pruebas). Con
  DMA-BUF pide la meta `SyncTimeline` y admite también la sincronización
  implícita de otros emisores.
- **Por frame**: sólo lee el buffer más reciente. Espera el punto de
  adquisición (100 ms como mucho), importa el buffer una vez, encaja el
  lienzo completo en la GPU al tamaño de salida, lo lee a un slot de
  `FramePool` y lo entrega por un canal de capacidad uno. Siempre borra
  `UNSCHEDULED_RELEASE` y señala el punto de liberación, también en los
  buffers descartados. La memoria compartida se reordena a RGBA y se encaja
  en CPU con `RgbaResizer`.
- **Estado**: no encontrado, sin salida PipeWire (la instancia más reciente
  no publica video), conectando, recibiendo, nodo en error (sólo se recupera
  reiniciando veadotube) o no disponible (PipeWire o la GPU). Sin nodo al
  que conectar, el motivo se revisa en cada vuelta: al cerrarse, veadotube
  quita primero su nodo y después borra su archivo de instancia. Informa FPS
  recibidos, medidos desde el primer frame de la racha actual (tras 1 s o
  más sin frames) para no avisar de FPS bajos al reconectar, y si el video
  llega opaco (fondo «coloreado» en veadotube), midiendo el alfa sólo dentro
  del lienzo encajado.
- **Sin señal**: `poll` espera 15 ms como mucho; tras 1 s sin frames
  (contado desde su llegada, no desde su entrega) devuelve `NoSignal` y el
  servicio publica la vista de espera con el reloj y el fundido de la pausa.
  Sin señal, `poll` no espera más allá del siguiente frame de espera, para
  sostener los FPS de salida.
- **Métricas**: «captura» es el intervalo entre frames recibidos y
  «decodificación», la espera de adquisición, la importación y la lectura.
- **Ritmo y coste**: veadotube marca el ritmo hasta los FPS de salida. Si va
  más rápido («sincronizado» sigue la frecuencia del monitor), `FrameGate`
  sólo deja leer los frames que tocan: el plazo avanza un intervalo por frame
  leído, con un margen de un cuarto de intervalo para el jitter y sin quedar
  más de ⅛ por detrás del último (sin ráfagas tras una pausa); a 60, 75 o
  144 Hz salen 30 FPS. Los demás se liberan sin leerlos de la GPU y cuentan
  como recibidos («captura» mide el intervalo entre todos los recibidos). El
  servicio compone y publica cada frame leído al llegar; su reloj de FPS sólo
  cuenta sin señal o en pausa. A
  1280×720/30 con veadotube mini 2.2 (prueba ignorada
  `sustains_the_veadotube_avatar_for_thirty_minutes`, 30 min): 30 FPS, el
  49 % de un núcleo (12 hilos de rayon con ~3 % cada uno en composición y
  conversión, `maski-veadotube` 5,8 % y `maski-output` 3,3 %) y el RSS
  estable; p50 de decodificación 2,0, composición 1,6, conversión 0,4 y
  escritura 0,2 ms.
- **Latencia**: de la voz al frame en la cámara virtual, p50 56,5 ms con
  cuanto 256 y 63,2 ms con el habitual de 1024 (prueba ignorada
  `measures_voice_to_virtual_camera_latency`). Casi todo es de veadotube (su
  captura por SDL en bloques de 23 ms y su frame a 30 FPS): los ~4 ms de
  Maski no se distinguen de los 57 ms que tarda el frame en llegar a
  PipeWire.

## Cliente de veadotube

`VeadotubeClient` (`veadotube_client.rs`) sigue y cambia los estados del
avatar (las expresiones) por la API WebSocket de veadotube en el hilo
`maski-veadotube-api`. Vive en `AppState::veadotube` mientras la fuente
elegida es veadotube, con o sin el motor en marcha (las expresiones se pueden
elegir antes de iniciar), y se suelta al volver a la cámara.

- **Instancia**: la misma regla que la fuente de video (la de arranque más
  reciente, cada 250 ms), así que video y expresiones salen siempre de la
  misma instancia. Sólo conecta si el `server` del archivo de instancia es
  `127.0.0.1` o `::1` con puerto (la API no tiene autenticación); sin
  resolver nombres. Al arrancar, veadotube escribe el archivo sin `server` y
  lo añade 0,5 s después; con su servidor WebSocket desactivado
  (`websocket: false` en `data.yaml`) no lo añade nunca. Por eso una
  instancia sin servidor cuenta como «conectando» durante 2 s y sólo después
  como «sin servidor».
- **Conexión**: `ws://<server>/?n=Maski` con tungstenite (veadotube rechaza a
  los clientes sin nombre). Cambia de instancia al momento y, si se corta o
  falla, reintenta la misma cada segundo. No usa la API GET: `thumb` sólo
  existe por WebSocket y la cabecera `Veadotube-Command` llega invertida en
  mini 2.2.
- **Protocolo**: cada mensaje lleva delante su canal (`nodes:{…}`); el saludo
  `instance:{…}` y los canales desconocidos se ignoran. Pide la lista de
  nodos y hace `listen` en cada `stateEvents` (responde `list` y `peek` y
  después avisa de los cambios), sin suponer el id `mini`. Cada 5 s vuelve a
  pedir nodos, `list` y `peek`, porque veadotube no documenta si avisa de los
  cambios de la lista; un `peek` de un estado desconocido (otro avatar) pide
  la lista al momento. `set` no tiene respuesta: el cambio llega como `peek`.
- **Miniaturas**: una petición `thumb` a la vez, sólo para los `thumbHash`
  que faltan, y caché por `thumbHash` que sobrevive a las reconexiones y
  olvida los hashes que ya no usa ningún estado. Se valida cada PNG
  decodificándolo, sin suponer 128×128: hasta 512 KiB, 512 px de lado y
  16 MiB de caché. Las inválidas, los estados inexistentes y una miniatura
  que no cabe en un mensaje (máximo 1 MiB; corta la conexión) se recuerdan y
  no se vuelven a pedir mientras sigan en la lista.
- **Validación**: JSON con tipos estrictos; como mucho 16 nodos, 256 estados
  por nodo e ids, nombres y hashes de 256 bytes. Sin nombre se usa el id.
- **Espera**: el socket no bloquea; el hilo espera con `poll` a los datos, a
  un `eventfd` que despierta `set_state` o a la búsqueda siguiente. Un `set`
  sale al momento: `set` → `peek` mide ~100 ms, lo que tarda veadotube
  (atiende la API una vez por frame).
- **Estado**: no encontrado, sin servidor, conectando, conectado o
  desconectado con el motivo. `snapshot` devuelve estado, instancia y nodos
  con sus estados, miniaturas y estado actual; `on_change` recibe cada
  instantánea distinta (también la primera) desde el hilo del cliente, justo
  después de guardarla, así el último aviso siempre es la actual. `set_state`
  sólo acepta un estado de la lista actual.
- **Expresión del perfil**: `prefer_state(nodo, estado)` la deja pendiente,
  también sin conexión, hasta que llega la primera lista de estados de ese
  nodo. Entonces manda `set` si existe y no es la actual; si no existe (o no
  hay ese nodo), la instantánea lo indica y la pestaña Origen avisa de que no
  está en el avatar. Un `set` posterior o otra preferencia la sustituyen y
  `None` la olvida. Se resuelve una sola vez: al reiniciar veadotube (mini 2.2
  vuelve a su primer estado) no se repone, y el aviso se borra al perder la
  conexión.

## Estado y comunicación con React

React llama comandos de baja frecuencia:

- `list_video_devices`
- `get_system_status`
- `start_engine`
- `stop_engine`
- `set_source`: elige la fuente (Cámara o veadotube). Con el motor en marcha
  cambia en caliente y responde cuando la nueva sustituye a la anterior; si
  falla, la elección no cambia. Sin motor se usa al iniciar. Al volver a la
  cámara valida la webcam y carga el modelo fuera del servicio, como al
  cambiar de modelo. La elección vive en `AppState::source` y arranca o
  suelta el cliente de la API de veadotube.
- `apply_profile_source`: lo mismo al aplicar un perfil, y deja su expresión
  pendiente en el cliente (ver «Cliente de veadotube»); sin expresión olvida
  la de otro perfil.
- `get_veadotube_expressions` y `set_veadotube_expression`: expresiones de
  veadotube (ver «Cliente de veadotube») y cambio de una de ellas; el cambio
  llega por evento cuando veadotube lo confirma (~100 ms).
- `set_processing_options`
- `save_preset`
- `get_autostart` y `set_autostart`: abrir Maski al iniciar sesión (ver más
  abajo).

`EngineStatus.source` indica la fuente activa y `camera_connected` significa
que la fuente tiene señal (la webcam entrega frames o llega video de
veadotube); el pie muestra «Webcam» o «veadotube» según la fuente. Con
veadotube, el servicio traduce cada segundo el estado de la fuente a un
mensaje con la causa y qué hacer: no abierto (fondo de espera), sin servidor
PipeWire, conectando, nodo en error (reiniciar veadotube), no disponible,
sin señal (fondo de espera), fondo «coloreado» en lugar de «transparente» y
menos de 25 FPS (elegir «limitado a 30»). Con señal y sin esos problemas
muestra el de la conexión: «Avatar publicado en … · esperando consumidor» o
«Cámara virtual en uso».

**Origen**: el selector de la pestaña «Cámara» (`SourceTab`) lista las webcams y
«veadotube» y fija a la vez la fuente y la webcam. Con el motor en marcha
sólo cambia entre la webcam en uso y veadotube (en caliente); cambiar de
webcam sigue pidiendo detener. Elegir una webcam la usa como fuente aunque su
perfil guardara veadotube (`changeCamera` sustituye la fuente del perfil al
aplicarlo). La pestaña, que con veadotube se llama «Avatar», sólo muestra las opciones del
origen elegido: con la webcam, espejo, brillo de la webcam, brillo y
contraste de imagen y «Mantener los FPS con poca luz»; con veadotube, el mensaje de estado, la
cuadrícula de expresiones y el espejo del avatar. Con veadotube, resolución y
FPS son los de la salida, y la vista previa no muestra
el formato de píxel de la webcam. Tampoco aparecen la pestaña «Recorte» (no
hay webcam ni modelo; si estaba abierta, se pasa a «Avatar») ni el aviso de
modelo ausente.

**Orden**: el de `profiles` en `profiles.json`, común a la cabecera, el modo mini
y la bandeja. `useChipOrder` lo cambia con eventos de puntero, porque Tauri
reserva el arrastre nativo para los archivos, y `reorder_profiles` recibe sólo
los de la webcam en uso: los de otras conservan su puesto.

**Perfil de inicio**: `startupProfileId` en `profiles.json`. Al arrancar, antes
de la bandeja y la ventana, `select_startup` lo deja como último usado y el
resto lo sigue sin saberlo. Se cambia al guardar **Editar perfil**
(`save_profile` con `startup`; el autoguardado no lo envía) y `delete` rechaza
eliminarlo.

**Perfiles**: cada perfil guarda su fuente (`source`, Cámara en los
anteriores a la versión 7) y su expresión preferida (`expression`: `group`,
el id del nodo, y `expression`, el del estado; ninguna en los anteriores).
La preferida es la última elegida en la cuadrícula de Maski, autoguardada
como el resto de ajustes; los cambios hechos desde veadotube no la cambian.
La fuente se guarda al cambiarla en «Origen» o en la bandeja: el perfil
adopta cada cambio de `EngineStatus.source`, salvo mientras se aplica la de
un perfil o si el cambio falló, que conserva la suya. Aplicar un perfil (al
elegirlo, al cambiar de cámara, al borrar el activo y al abrir Maski, pero
no con «Actualizar todo») llama a `apply_profile_source` con su fuente y su
expresión; con el motor en marcha cambia en caliente.

**Guardado automático**: 450 ms después del último cambio, y al momento si se
elige otro perfil o cámara antes. No desactiva ni cambia ningún control, porque
ocurre tras cada clic y se vería como un parpadeo. `inOrder` hace los guardados
de uno en uno y `selections` evita que uno que termina tarde vuelva a marcar el
perfil anterior. Por lo mismo, los botones que sí se bloquean un instante, como
al pausar, sólo se atenúan y dicen «Espera…» si pasan 200 ms (`useLasting`).

**Bandeja**: Abrir Maski · Encender · Pausar · Apagar · Perfil · Origen ·
Salir. «Apagar» apaga la webcam y el modelo y deja la cámara virtual en
reposo; sólo «Salir» la cierra. «Encender» aplica el perfil activo entero
(`preferences::last_active`, el último elegido o guardado): sus efectos, su
fuente y su expresión.

- **Perfil**: un `CheckMenuItem` por cada perfil de la cámara del último
  perfil (la misma lista que el selector de la ventana), con id `profile:<id>`
  y el nombre con `&` escapado (el menú nativo lo usa para los atajos); sin
  perfiles, «Sin perfiles guardados» desactivado. Elegir uno
  (`select_tray_profile_impl`, bajo `engine_operation`) guarda `lastProfileId`
  y `activeProfileIds` sin reescribir el perfil (`preferences::select`),
  aplica ajustes y fondos, la fuente con `set_source_locked` y la expresión, y
  emite `profile-selected` con el `PreferencesStore`. Queda elegido aunque
  falle un fondo o la fuente, como en la ventana, y el fallo abre la ventana.
  En marcha cambia en caliente sin cerrar la cámara virtual; modelo,
  resolución y FPS cuentan al siguiente Iniciar. Detenido, actualiza la imagen
  en reposo. La ventana lo sigue con `followTrayProfile`, como al abrirse pero
  sin `apply_profile_source`, y un autoguardado que termina después de la
  elección ya no vuelve a marcar el perfil anterior.
- `save_profile` y `delete_profile` releen los perfiles en otro hilo (en el
  principal se bloquearían con `sync_tray`) y el submenú sólo se rehace si
  cambian la lista o los nombres. La marca, y el desactivado de los dos
  submenús durante un inicio o una detención, los pone `sync_tray`.
- **Origen** (antes «Fuente»): marca la fuente actual y sólo la cambia, con la
  lógica de `set_source`: para volver a la cámara usa la cámara y el modelo
  del perfil activo y guarda la elección en ese perfil.
- La bandeja guarda desde otro hilo que la ventana: `profiles.json` tiene un
  candado de proceso (`preferences::lock_store`) para que cada lectura y cada
  cambio completo se hagan sin que otro se cuele.
- El tooltip dice si la cámara está activa, en espera o detenida y, detenida,
  si una llamada ve la imagen de espera.

**Abrir al iniciar sesión** (`autostart.rs`): el diálogo «Configuración»
(engranaje junto a «Actualizar todo») tiene la casilla «Abrir Maski al iniciar
sesión, en la bandeja», desactivada por defecto. `set_autostart` escribe o
borra `$XDG_CONFIG_HOME/autostart/maski.desktop` (por defecto
`~/.config/autostart`), que es el estado, sin una preferencia aparte. Lo
escribe por un temporal en la misma carpeta con el ejecutable en uso
(`$APPIMAGE` dentro de un AppImage, no su copia montada) y `--bandeja`, con
`Exec` entre comillas según la especificación. `get_autostart` lo lee: con
`Hidden=true` o `X-GNOME-Autostart-enabled=false` (cómo lo desactivan KDE y
GNOME) cuenta como desactivado, y si abre otro ejecutable (por ejemplo, el de
`tauri dev`), el diálogo lo indica y volver a activarla lo cambia. Las
funciones reciben la carpeta y el ejecutable; sólo `environment` lee el
entorno. La ventana se crea oculta (`visible: false`) y `setup` la muestra
salvo con `--bandeja`, que la deja oculta con la vista previa desactivada: el
icono en la bandeja y la cámara virtual en reposo. Abrir Maski otra vez la
muestra (instancia única).

Con la fuente veadotube, la pestaña «Avatar» muestra la cuadrícula
«Expresión» (`ExpressionGrid`) con la miniatura y el nombre de cada estado del
avatar; un clic llama a `set_veadotube_expression` y la expresión queda
marcada cuando llega el aviso. Si veadotube completo expone varios nodos
`stateEvents`, cada uno es un grupo con su nombre. Un grupo sin ninguna
miniatura son botones de texto: veadotube completo 1.0 respondió a `thumb` con
`thumbHash` y `png` vacíos en las seis expresiones de una escena (22-12-2026). Sin conexión muestra la
causa y qué hacer: no abierto, servidor WebSocket desactivado, conectando,
conexión perdida (reintenta cada segundo) o avatar sin expresiones; con
conexión, la expresión del perfil que no está en el avatar. Rust
publica `veadotube-expressions-changed` con cada instantánea del cliente
(miniaturas como URL `data:` de PNG, ~56 KB con las dos de la prueba) y con el
estado vacío al soltar el cliente; `useEngine` descarta la respuesta de
`get_veadotube_expressions` de `refresh` si llegó un aviso mientras tanto.

Rust emite métricas agregadas mediante `engine-status-changed`. La vista previa
pide cada JPEG con `next_preview_frame` cuando ya mostró el anterior (`preview.rs`):
llega como bytes, sin base64 ni JSON, los frames no se acumulan y, sin
petición, no se reduce ni se codifica nada. Con la ventana oculta o minimizada
no se pide ninguno. Wayland no avisa de que una ventana está minimizada, así
que el botón pasa por `minimize_window`; la vista vuelve al recuperar el foco.
La ventana se actualiza directamente el elemento de imagen para evitar un
render de React por frame.

## Reposo sin espectadores

Alguien mira si un proceso lee la cámara virtual o la ventana está a la vista.
Sin nadie durante 3 s (`RestClock`, `service.rs`), `EngineStatus.resting` pasa
a `true` y se publica un frame cada 500 ms (`REST_INTERVAL`): la captura sigue
leyendo la webcam, pero descarta el resto antes de decodificarlo, y con ello
desaparecen también su inferencia, composición y conversión. En pausa la
captura también descarta, aunque la salida conserva sus FPS si alguien mira.
Con el motor detenido, la imagen de espera se reescribe al mismo ritmo mínimo.

El primer lector que ve la detección por inotify despierta el motor, sin
esperar a la confirmación que usa el estado publicado. En reposo, y en el
primer frame al despertar, la cámara espera la máscara de ese mismo frame: la
anterior es de medio segundo antes y podría destapar la habitación.

Con veadotube el servicio publica menos, pero el hilo de PipeWire sigue
recibiendo cada frame.

## Perfil según la app

`video_device_reader` (`maski-linux`) da el proceso que lee la cámara virtual y
`application_of`, su app: por el ejecutable de `/proc/<pid>/exe` o, con el
Electron del sistema, por sus argumentos. PipeWire no se cuenta como app porque
lee en nombre de otra: por esa vía no se reconoce. El id es el nombre en minúsculas.

El hilo de `spawn_consumer_detection`, el mismo que confirma el espectador,
publica el nombre en `EngineStatus.consumer_app` y llama a `follow_application`.
Si un perfil de la webcam en uso tiene esa app en `CameraProfile.apps`, se aplica
como si se eligiera en la bandeja. Se atiende una vez por apertura
(`AppState.followed_app`): reiniciar el motor no deshace una elección manual. Al
guardar, cada app queda en un solo perfil por webcam.

## Gestos del navegador

`preventBrowserGestures` anula el menú del clic derecho y el arrastre de
imágenes, y `styles.css` quita la selección de texto en toda la ventana. Quedan
fuera el campo de texto (seleccionar, cortar, copiar y pegar) y lo que conviene
copiar: comandos, rutas y el último error.

## Nombres de los fondos

El id de un fondo es el nombre de su archivo y no cambia: lo usan los perfiles y
los fijados. `rename_background_image` guarda el nombre puesto a mano en el
`names.json` de su biblioteca, `list` lo aplica y `delete` lo retira. Bajo la
miniatura, `SlidingName` lo desliza al pasar el ratón sólo si no cabe: es CSS,
el desplazamiento sale de `100cqw - 100%`. Con el movimiento reducido no se
mueve y lo enseña el globo del sistema.

## Modo mini y guía de primer uso

`set_mini_window` guarda el tamaño, encoge la ventana y pide «siempre encima».
React conserva el mismo árbol (`.is-mini`), así que la vista previa no se corta.
`ProfileSelect` cambia de perfil por el mismo camino que la cabecera completa.
`MiniBackgrounds` muestra primero los fondos fijados (`useBackgrounds.pinned`,
hasta cuatro, en `localStorage` como el tema) y rellena los puestos libres.
Con veadotube, `ExpressionGrid` aparece también en mini y la ventana pasa de 460
a 550 de alto, salvo que la persona le haya cambiado el tamaño.
La guía (`SetupGuide`) cubre la ventana sin desmontarla cuando falta la cámara
virtual o el modelo; `maski-setup-done` en `localStorage` recuerda que ya pasó.
Consulta el sistema cada 2 s sólo mientras espera la cámara virtual; el comando
con `sudo` se copia y lo ejecuta la persona.

## Errores y diagnóstico

El respaldo FFmpeg drena stderr en un hilo y conserva 8 KiB; al finalizar
recolecta el proceso y une el lector. El historial del proceso conserva 32
errores (hasta 2048 caracteres finales), agrupa repetidos consecutivos y
alimenta el último error del desplegable y el JSON de diagnóstico. El comando
asíncrono de exportación escribe un archivo nuevo en Descargas y devuelve su
ruta. El informe contiene sistema/kernel, estado y latencias; no frames.

Las descargas usan `ureq` en `spawn_blocking`, HTTPS, timeouts y buffers de
64 KiB. Comprueban tamaño/SHA-256 antes de renombrar el temporal, emiten
`model-download-progress` y serializan las descargas por separado del ciclo
de vida. inotify emite `video-devices-changed` tras agrupar eventos de videoN;
la ventana escucha el catálogo y conserva la consulta manual asíncrona.

## Fondos de imagen

La caché LRU en AppState conserva 16 fuentes decodificadas / 128 MiB por ruta
(cada biblioteca tiene sus ids) y presta el mismo Arc para ajustes sucesivos.
La eliminación invalida la entrada sin modificar lectores activos. La preparación de efectos se ejecuta en un
worker; una revisión impide que una carga antigua sobrescriba ajustes nuevos.
El compositor prepara una vez por fuente un recorte centrado cover con
Lanczos3 F32; el scratch se libera después. Su coste inicial sigue en el hilo
de composición. La memoria de lectores/scratch no pertenece al límite LRU.

Hay dos bibliotecas con la misma estructura: `backgrounds/habitual/` para el
fondo habitual y `backgrounds/espera/` para el de espera, cada una con sus
originales y sus miniaturas PNG 320×180 en `thumbnails/`. Listar, guardar,
importar video y borrar reciben `library` (`background` o `standby`; la
importación de imágenes la lleva en la cabecera `x-maski-library`) y sólo
tocan esa carpeta. `backgroundId` se busca sólo en la habitual y
`standbyBackgroundId` sólo en la de espera: un id de la otra da el mismo error
que uno inexistente. Importar el mismo archivo en las dos guarda dos copias
independientes. Importación, listado y eliminación se serializan
en otro mutex fuera de la WebView. La importación usa cuerpo IPC binario
(`Uint8Array` / `Request::Raw`), nombre UTF-8 escapado en una cabecera,
límite de 12 MiB y validación del decoder antes de persistir. Un fallo al
publicar la miniatura revierte el nuevo original. Los fondos anteriores
generan miniatura al primer listado sin cambiar sus ids. El id conserva letras
y números Unicode del nombre (también diacríticos combinantes NFD), hasta 80
caracteres y 160 bytes para respetar NAME_MAX; el resto pasa a `_`.

La biblioteca única anterior (originales en la raíz de `backgrounds/` y
miniaturas en `backgrounds/thumbnails`) se reparte en `setup`, antes de
atender comandos (`background_migration.rs`). Según `profiles.json`, un id de
`backgroundId` va a la habitual aunque el perfil no esté en modo Imagen, uno
de `standbyBackgroundId` a la de espera y los que no usa nadie a la habitual;
los ids no cambian y los perfiles no se tocan. Con un destino, el fondo y su
miniatura se mueven con `rename`; con dos, se enlazan en duro en la habitual
(una carpeta `.video` se completa en `<id>.migrando` y se publica con un
`rename`) y se mueven a la de espera. Nunca copia ni borra un fondo, ni
reemplaza uno que ya esté en la biblioteca. El `rename` desde la raíz es el
último paso de cada fondo: si algo falla, se queda en la raíz y el siguiente
arranque repite sólo lo que falta. Si `profiles.json` no se puede leer, no
reparte nada; si no existe, cuenta como sin perfiles. Cada acción, los errores
y un resumen («Fin: N fondos movidos, M enlazados y K en la raíz por
errores») se añaden con fecha UTC a `backgrounds/migracion.log`, y los errores
también al diagnóstico; sin fondos en la raíz no escribe nada. La carpeta
`thumbnails/` antigua se retira si queda vacía. Una versión anterior de Maski
no ve los fondos migrados: habría que devolverlos a mano a la raíz.

El listado devuelve rutas de miniaturas y, en los videos, las dimensiones de
cada variante para rotular la calidad; React usa `convertFileSrc`, carga
diferida y `crossOrigin="anonymous"`. El panel Fondo no reproduce originales
ni videos: sólo muestra miniaturas. WebKitGTK exige la petición CORS explícita
para cargar `asset://` desde el origen HTTP de Vite; Tauri ya devuelve
`Access-Control-Allow-Origin` para el origen de la ventana. La comprobación está
en `validation/2026-10-08-thumbnail-loading.md`.
React guarda una lista por biblioteca (`useBackgrounds`) y cada grupo de
Fondo muestra, importa y borra sólo en la suya. Borrar sólo cambia la
selección de ese grupo: en «En vivo» pasa al primer fondo que quede (o a
Desenfoque si no queda ninguno) y en «Cuando pausas», a «Fondo oscuro». La primera
consulta de las dos bibliotecas se lanza junto al refresco inicial, pero
cámaras, modelos y perfiles no la esperan: generar muchas miniaturas sólo
mantiene la biblioteca en «Cargando» e impide importar hasta terminar. Sin
perfil, el primer fondo habitual se elige al recibir el listado. El protocolo
de assets sólo expone `backgrounds/habitual/thumbnails` y
`backgrounds/espera/thumbnails`, no los originales ni las variantes de video. La CSP de producción
permite recursos locales, IPC e imágenes asset/data/blob, sin scripts inline
ni eval; desarrollo tiene una política separada para Vite/HMR. En escritorio
la WebView carga Vite directamente y Tauri no puede inyectar `devCsp` (sólo
hace de proxy en móvil), por lo que `vite.config.ts` la envía como cabecera
leyendo `tauri.conf.json`. La vista previa conserva sus JPEG por evento.

## Fondos de video

Un video de una biblioteca es una carpeta `<id>.video` (en `habitual/` o
`espera/`) con `video.json` (FPS, duración y variantes por resolución) y sus
archivos normalizados.
`BackgroundSource::Video` comparte un `VideoSource` por valor: los ajustes se
reconstruyen con cada slider sin reiniciar el reproductor. `videoResolution`
por perfil (`auto`, `720`, `1080`, `original`; predeterminado `auto` en perfiles
anteriores) rellena `preferred_height`; el fondo de espera tiene su propio
`standbyVideoResolution`, predeterminado `original`. En automático el
compositor elige la variante más pequeña que cubre la altura de salida; la
elección explícita selecciona la caja máxima correspondiente (`720.mp4` /
`1080.mp4`), aunque la altura real sea menor por la proporción del original.
`original` (Máxima en la UI) y una caja inexistente recurren a la mayor
disponible. El compositor lanza `VideoPlayer`; su hilo arranca FFmpeg en
bucle (`-stream_loop -1`), sin audio, con escalado Lanczos y recorte *cover*
al tamaño de salida y RGBA por stdout. Un hilo lee cada frame en un pool de tres slots, lo publica
como último frame y marca el ritmo del video; el pipe acotado frena a FFmpeg.
Hasta 1080p decodifica por CPU: con GPU el frame vuelve igualmente a RAM y se
ahorra poco (`decoders_for`; con un video de 24 FPS y salida de 720p, 13 % de un
núcleo en ambos casos con la variante de 720p y 30 % por 26 % con la de 1080p, a
cambio de 115 MiB de RAM y 210 MiB de memoria de la GPU). Con más resolución
prueba NVDEC (`cuda`) cuando existe `/dev/nvidia0`, después VAAPI con cada
`/dev/dri/renderD*` y finalmente CPU. Los filtros de hardware descargan NV12
a RAM antes de escalar y convertir a RGBA; si falla un dispositivo o un driver,
el mismo hilo recoge el proceso y prueba el siguiente, sin bloquear composición. El compositor sólo consulta el
último frame, nunca espera: hasta el primero, la salida conserva la imagen
anterior (al arrancar, el color neutro `#171923`). Si fallan todos los
decodificadores, el error queda en el diagnóstico y se conserva el último
frame decodificado. Cambiar de modo o detener el motor mata
FFmpeg y recoge el proceso. Todos los FFmpeg/ffprobe de captura e importación
se ejecutan sin heredar descriptores nativos: `close_range(CLOEXEC)` en el
hijo, con respaldo `fcntl` para kernels antiguos. Esto evita que el descriptor
V4L2 del productor haga aparecer al decodificador como un consumidor falso.
Los errores definitivos se registran al fallar,
sin esperar a cambiar de fondo.

Con `consumer_connected == false` y vista previa oculta, el lector deja de
avanzar tras el primer frame. Una variable de condición lo duerme y el pipe
frena también a FFmpeg; el último frame se conserva. Un consumidor o abrir
la vista previa reanuda el mismo proceso y reinicia el reloj, sin recuperar
el tiempo en pausa. Detener despierta tanto la pausa como la espera del
siguiente frame y mata FFmpeg para desbloquear cualquier lectura pendiente.

La importación de MP4, WebM, MOV, MKV, GIF y WebP animado se hace por cuerpos IPC binarios de
8 MiB: `begin_video_upload` reserva un id seguro para JavaScript y elimina
`.part` de más de 24 horas; `append_video_upload` comprueba el offset exacto y
el máximo acumulado de 200 MiB antes de escribir en `backgrounds/uploads`,
común a las dos bibliotecas: una subida no tiene destino hasta importarla.
`cancel_video_upload` retira la subida si el frontend falla. Al importar se
renombra a `.processing` bajo el mutex de biblioteca, para rechazar nuevos
fragmentos y una segunda importación del mismo id.

`import_background_video` recibe la biblioteca, ejecuta `ffprobe`, valida hasta 60 s (medio segundo
de margen en los metadatos) y codifica con FFmpeg fuera del mutex: una sola
decodificación y un filtro `fps` / `split` para todas las variantes. Salida
H.264 YUV420P, CRF 18, preset veryfast, escalado Lanczos, sin audio, máximo
30 FPS y 60 s efectivos; siempre una caja de hasta 1280×720, otra de hasta
1920×1080 cuando el original supera la primera y `original.mp4` en la
resolución de origen cuando supera Full HD. Conserva la proporción, sin
ampliar ni recortar, y redondea a dimensiones pares para H.264. Genera `video.json` y la miniatura
320×180 con el primer frame en la biblioteca elegida; sólo el renombrado
`<id>.video.tmp` → `<id>.video` se publica bajo el mutex. Un error retira variantes temporales, miniatura y
subida. El proceso FFmpeg drena stderr y espera su terminación natural.

`background-import-progress` lleva el id de subida, `stage: normalizing` y la
fracción de FFmpeg; la UI distingue la copia de la normalización y filtra por
id. El listado incluye carpetas `.video` con `kind`, `videoHeights` (cajas
máximas disponibles) y `durationSeconds`; reconstruye miniaturas ausentes y
la eliminación retira la carpeta completa. React conserva assets locales
para las miniaturas, muestra insignia y duración, y guarda la resolución en
el perfil. El frontend reconoce el bit de animación de VP8X y conserva WebP
estático como imagen. GIF y WebP animado se normalizan a 30 FPS, preservando
sus retrasos variables con el filtro `fps`. Si WebP no declara duración total,
se suman los tiempos de los paquetes mediante `ffprobe`, en streaming y sólo
hasta superar 60,5 s. Una versión de FFmpeg sin soporte de WebP animado pide
actualizarla, en lugar de importar sólo el primer frame.

## Espera y espejos

**Pausar** / **Volver** de la ventana (`set_standby`) y los mismos de la bandeja
cambian `AppState::standby` bajo `engine_operation`; sólo se admite con el motor
en marcha, y detenerlo o un error lo reinician a `false`. La captura física y la
cámara virtual siguen abiertas. En espera, el bucle descarta los frames de la
webcam sin usarlos y publica a los FPS de salida con su propio plazo, incluso si
la webcam deja de entregar frames. La inferencia omite los frames y no publica
máscaras: cada cambio incrementa `stream_generation`, reinicia el estado
recurrente y borra la última máscara, de modo que una máscara anterior a la
pausa no se reutiliza. La exposición por FPS y el brillo automático tampoco se
ajustan durante la pausa.

`OutputCompositor` mantiene dos `Compositor`, el habitual y el de espera, con
sus fondos precargados; cada video sólo avanza cuando su vista es la activa.
El de espera usa `standby_background`, cargado de `backgrounds/espera/` (sin
fondo elegido, el color `#171923`),
brillo y contraste neutros y nunca muestra la persona. El cambio funde 300 ms
(smoothstep) desde la última salida publicada, también si se invierte a mitad
de un fundido. La salida anterior permanece visible hasta que el destino tiene
su fondo listo y, al reanudar, hasta recibir una máscara nueva.

El avatar de veadotube llega como RGBA con alfa premultiplicado, ya encajado
al tamaño de salida. `OutputCompositor::compose_avatar_output_into` lo mezcla
como `avatar + fondo·(1−α)` con el alfa del cuarto canal; la webcam sigue
mezclándose como `cámara·α + fondo·(1−α)` con la máscara del modelo. Ambas
mezclas comparten el recorrido por filas, genérico por un parámetro `const`
para no ramificar por píxel. Con el avatar, «Desenfoque» usa el fondo de
espera (no hay habitación que desenfocar) y brillo y contraste de imagen no
se aplican; los espejos de cámara y de composición sí. Al reanudar una pausa
el avatar no espera máscara.

Los espejos se aplican al muestrear durante la composición, sin copiar el
frame ni alterar lo que recibe el modelo. `mirror_composition` invierte toda
la salida, también la de espera. Sobre ella, `mirror_camera` invierte la
cámara y su recorte (y el desenfoque, que procede de la cámara);
`mirror_background` y `mirror_standby_background` invierten la imagen o el
video de cada fondo. Los cuatro se guardan por perfil y se aplican en vivo.
