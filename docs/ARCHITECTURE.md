# Arquitectura de Maski

## Principio principal

La WebView de Tauri no participa en el procesamiento de cada frame. React es el
panel de control. Todo el video se procesa en Rust para evitar copias entre
JavaScript y el backend, pausas del recolector de basura y consumo excesivo.

## Módulos

### `maski-core`

No depende de Linux ni de Tauri. Contiene:

- `Frame`: buffer RGBA validado.
- `Mask`: canal alfa del sujeto.
- `ProcessingOptions`.
- `SegmentationEngine`: interfaz común de inferencia.
- `NoopSegmenter`: implementación de desarrollo.

### `maski-linux`

Capa específica de Linux:

- Enumeración de `/sys/class/video4linux`.
- Identificación de cámaras físicas y virtuales.
- Detección de `v4l2loopback`.
- Detección de NVIDIA y de las bibliotecas CUDA requeridas por ONNX Runtime.

### `src-tauri`

Orquestador de escritorio:

- Estado compartido de la sesión.
- Comandos invocables desde React.
- Inicio, detención y métricas del pipeline nativo.
- Carga e intercambio en vivo de modelos.
- Empaquetado y configuración de permisos.

### Frontend

La ventana usa un grid `auto 1fr auto` con cabecera, espacio de trabajo y estado.
Sólo el panel de ajustes y la biblioteca permiten scroll; la vista previa se
adapta con `object-fit: contain`.

- `useEngine`: dispositivos, modelos, comandos de motor y suscripciones a eventos.
- `useProfiles`: captura, efectos y persistencia por cámara; utiliza un único
  constructor `createProcessingOptions` para cargar y normalizar los ajustes.
- `useBackgrounds`: importación, selección y eliminación de fondos.
- `App.tsx`: distribución y navegación entre Fondo / Recorte / Cámara.

El frontend se limita a:

- Seleccionar cámara, resolución y FPS.
- Elegir efecto de fondo.
- Cambiar parámetros del modelo.
- Mostrar estado, FPS, latencia y errores.
- Guardar presets.

## Pipeline recomendado

```text
CaptureThread
  └─ canal bounded(2)
      └─ InferenceThread
          └─ canal bounded(1)
              └─ CompositeAndOutputThread
```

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

## Captura y salida

La captura lee V4L2 por mmap con el crate `v4l` y decodifica MJPEG con
`zune-jpeg` o YUYV con `yuvutils-rs`; FFmpeg queda como respaldo para formatos
que no soportamos. La salida compuesta se convierte a YUYV BT.601 de rango
limitado con `yuvutils-rs` y se escribe en `/dev/video10` con `write()`, que en
v4l2loopback publica cada frame en el acto. Rust mantiene colas acotadas,
inferencia ONNX y composición paralela.

La salida virtual permanece abierta mientras el servicio está activo. Maski
inspecciona los descriptores de lectura del nodo V4L2 para informar si existe un
consumidor, excluyendo el descriptor propio del productor (abierto con
`O_RDWR`). Si la captura física termina, el
pipeline conserva la salida y vuelve a abrir la webcam cada segundo; la busca
primero por su identidad canónica en sysfs, porque el número `/dev/videoN` puede
cambiar al reconectarla. Al regresar la señal se reinician la máscara temporal y
los cuatro estados recurrentes de RVM.

## Estado y comunicación con React

React llama comandos de baja frecuencia:

- `list_video_devices`
- `get_system_status`
- `start_engine`
- `stop_engine`
- `set_processing_options`
- `save_preset`

Rust emite métricas agregadas mediante `engine-status-changed`. La vista previa
recibe JPEG reducidos por `native-preview-frame`, sin enviar buffers RGBA
completos; se actualiza directamente el elemento de imagen para evitar un
render de React por frame.
