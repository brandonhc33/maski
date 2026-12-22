# Maski

**Eliminación de fondo con IA y cámara virtual nativa para Linux.**

Maski es una aplicación de escritorio construida con **Tauri 2**, **Rust** y
**React/Vite**. La captura, inferencia ONNX y composición se ejecutan localmente
en el backend nativo, que publica el resultado mediante `v4l2loopback`.

> Estado: el pipeline nativo captura por V4L2 directo, segmenta con ONNX Runtime,
> compone los fondos y escribe el resultado procesado en la cámara virtual.
> En lugar de la webcam también puede publicar el avatar de veadotube.

## Lo que contiene este proyecto

- Aplicación Tauri 2 con interfaz compacta, tema oscuro o claro y pestañas
  Fondo / Recorte / Cámara (Avatar con veadotube).
- Espejo independiente de la composición completa, de la cámara y su recorte
  (**Cámara → Voltear sólo mi imagen**), del fondo habitual y del fondo de espera.
  Los cuatro ajustes se guardan por perfil y se aplican en vivo; el espejo de
  composición también invierte la salida en espera.
- Modo de espera con un segundo fondo o video en bucle por perfil. Configúralo
  en **Fondo → Cuando pausas**, con espejo independiente del fondo habitual,
  y usa **Pausar** / **Volver**
  en la ventana, o **Pausar** / **Volver** en el menú de la bandeja. Los dos
  fondos se precargan y el cambio usa un fundido de 300 ms; al continuar espera
  también al recorte antes de mostrar la cámara. Cada grupo
  tiene selección de fondo y calidad de video independiente (Automática, 720p,
  1080p o Máxima). La cámara virtual
  permanece abierta y publica sólo el fondo de espera, incluso si la webcam
  deja de entregar cuadros; la segmentación queda en pausa. La captura física
  sigue abierta para poder volver de inmediato.
- Cámara virtual disponible desde que se abre Maski: con la cámara detenida,
  «Maski Virtual Camera» sigue abierta y publica la imagen de espera del
  último perfil, así que los navegadores la ven sin cerrarlos: Chrome en la
  misma página o al recargar; Firefox y Zen, en una pestaña nueva (Discord y
  Zoom, sin comprobar). **Apagar** apaga la webcam y el modelo, pero Maski sigue en las
  llamadas con la imagen de espera; al **Encender** la llamada pasa a tu
  cámara sin cortarse. Sólo **Salir** cierra la cámara virtual. Si una llamada
  la está leyendo, un perfil con otra resolución o FPS no se puede iniciar
  hasta cerrarla. El estado de la ventana y el tooltip de la bandeja dicen si
  una llamada ve la imagen de espera.
- Reposo automático: si ninguna app usa la cámara y la ventana está oculta o
  minimizada, a los 3 s el motor baja a unos 2 cuadros por segundo. La webcam
  sigue abierta y el ritmo normal vuelve en cuanto alguien la abre.
- Bandeja: Abrir Maski · Encender · Pausar · Apagar · **Perfil** · **Origen** ·
  Salir. **Perfil** elige el perfil activo, también con la cámara en marcha y
  sin cortarla (modelo, resolución y FPS cuentan al siguiente Encender); con la
  cámara detenida queda elegido para Encender. **Origen** cambia entre la
  webcam y veadotube.
- Abrir Maski al iniciar sesión, oculto en la bandeja: en **Configuración**
  (el engranaje de la cabecera), desactivado por defecto (ver
  [Instalar y actualizar](#instalar-y-actualizar-en-este-equipo)).
- Fuente alternativa a la webcam: el avatar de veadotube mini por PipeWire,
  con sus expresiones elegibles desde Maski, guardado por perfil y
  intercambiable en vivo (ver [Avatar con veadotube](#avatar-con-veadotube)).
- Workspace Rust separado por responsabilidades.
- Detección real de dispositivos `/dev/video*`.
- Filtrado de nodos V4L2 de metadatos y actualización automática de cámaras.
- Orden de los perfiles: se arrastran en la cabecera, o Alt+← y Alt+→ con uno
  enfocado. El modo mini y la bandeja siguen el mismo orden.
- Perfil de inicio: en **Editar perfil** se marca con cuál se abre siempre Maski.
  Sólo puede haber uno, y no se elimina mientras lo sea. Sin marcar, se abre con
  el último usado.
- Perfil según la app: en **Editar perfil** se marcan las apps (Chrome, Firefox,
  Zen, Discord, Zoom, OBS o la que use la cámara) que lo activan al abrirla.
  Meet o Teams en el navegador cuentan como el navegador. Al cerrarla, el perfil
  se queda puesto, y sólo cambia entre perfiles de la misma webcam.
- Modelos en Recorte: Longpipe Large (MIT) es el predeterminado; también hay
  Longpipe Medium y XL, RVM (GPL-3.0) y MediaPipe Selfie (Apache-2.0). Comparación en `docs/MODELS.md`.
- Modo mini: una ventana de 380×460 con la vista previa, la pausa, el
  selector de perfil, el desenfoque y cuatro fondos, que se eligen con la chincheta
  de cada uno en Fondo; con veadotube, también las expresiones
  (380×550). Pide quedar siempre encima; en Wayland lo decide el escritorio.
- Guía de primer uso: crear la cámara virtual, descargar el modelo y elegir el
  desenfoque. Sólo aparece si falta algo, y una vez.
- Ventana sin scroll desde 960×640, con perfiles en la cabecera y vista previa
  adaptable; en Fondo los controles quedan visibles y sólo la biblioteca se
  desplaza. Los demás ajustes se desplazan dentro del panel lateral.
- Validación de conexión, resolución y FPS.
- Segmentación local RVM/ONNX nativa y efectos de recorte, desenfoque, color e imagen.
- Escalado SIMD con `fast_image_resize` para desenfoque, fondos, vista previa JPEG
  y preproceso de inferencia con bilineal filtrado: 640×360 con el refinador
  RVM en CUDA, 256×144 en CPU o con capturas menores. La calidad del recorte
  (Automática, Rendimiento o Detalle) se elige por perfil y cambia en vivo.
- Salida procesada real hacia `/dev/video10` mediante V4L2 directo y `v4l2loopback`.
- Cambio de modelo en vivo con fallback CUDA → CPU.
- Ajustes en vivo de intensidad de desenfoque, sensibilidad de persona y
  suavizado del borde.
- Brillo de la webcam por perfil: sin cambios, manual o automático según la
  persona; se restaura al detener.
- Biblioteca de imágenes, videos, GIF y WebP animados, con copia persistente
  en los datos de Maski: una para el fondo habitual y otra para el de espera,
  y lo que se importa en una pestaña sólo aparece en ella. Al abrir, Maski
  reparte la biblioteca única de versiones anteriores sin copiar ni borrar
  nada (registro en `backgrounds/migracion.log`). Videos H.264 sin audio,
  hasta 60 s/200 MiB, variantes 720/1080 y resolución de origen para videos
  mayores, con compresión CRF 18 y escalado Lanczos; calidad independiente por
  fondo y por perfil, decodificación por CPU hasta 1080p y NVDEC/VAAPI por
  encima, y pausa cuando no hay consumidor ni vista previa. Cada fondo se puede
  renombrar.
- Detección de NVIDIA/CUDA mediante `nvidia-smi`.
- Detección de `v4l2loopback` y cámara virtual Maski.
- Contrato `SegmentationEngine` para intercambiar modelos.
- `NoopSegmenter` con pruebas unitarias para desarrollar sin modelo.
- Scripts para CachyOS/Arch y Ubuntu/Debian.
- Descarga opcional y explícita de Robust Video Matting.
- Documentación de arquitectura, roadmap, seguridad y modelos.
- CI con TypeScript, ESLint, pruebas de interfaz y el workspace Rust completo.

## Arquitectura objetivo

```text
Webcam V4L2
   ↓
Capture worker (Rust)
   ↓
Preprocesamiento RGB + resize
   ↓
ONNX Runtime: CPU / CUDA
   ↓
Suavizado temporal + feather
   ↓
Compositor: blur / color / imagen / transparencia
   ↓
Conversión RGB24 o YUYV
   ↓
/dev/video10 · Maski Virtual Camera
   ↓
Meet / Discord / Zoom / navegador / grabador
```

Con la fuente veadotube no hay captura, inferencia ni suavizado: el avatar
llega por PipeWire con alfa (DMA-BUF importado por EGL/GLES y encajado en la
GPU) y entra directamente en el compositor.

## Inicio rápido en CachyOS

La preparación completa puede ejecutarse con un solo script. La opción
`--accept-rvm-gpl` confirma explícitamente que aceptas la licencia GPL-3.0 de
los pesos de Robust Video Matting. Usa `fp32` para CPU o máxima compatibilidad;
las variantes `fp16` requieren CUDA, cuBLAS y cuDNN:

```bash
cd maski
chmod +x scripts/*.sh
./scripts/bootstrap-cachyos.sh --accept-rvm-gpl fp32
sudo ./scripts/load-virtual-camera.sh
npm run tauri:dev
```

`fp32` es también el valor predeterminado. Si todavía no quieres aceptar o
descargar RVM, ejecuta `./scripts/bootstrap-cachyos.sh` sin opciones; el resto
del entorno se instalará de todas maneras.

El flujo manual equivalente es:

```bash
./scripts/setup-cachyos.sh
mise install
npm install
MASKI_ACCEPT_RVM_GPL=1 ./scripts/download-rvm-model.sh fp32
sudo ./scripts/load-virtual-camera.sh
npm run tauri:dev
```

También puedes usar las tareas de mise:

```bash
mise run dev
```

## Modelo de prueba

Maski no distribuye los pesos de IA dentro del paquete fuente. Para descargar
RVM MobileNetV3 FP32 desde su publicación oficial debes aceptar explícitamente
su licencia GPL-3.0:

```bash
MASKI_ACCEPT_RVM_GPL=1 ./scripts/download-rvm-model.sh fp32
```

La variante FP16 se habilita únicamente cuando ONNX Runtime detecta CUDA,
cuBLAS y cuDNN; de lo contrario la interfaz ofrece las variantes FP32:

```bash
MASKI_ACCEPT_RVM_GPL=1 ./scripts/download-rvm-model.sh fp16
```

Revisa primero [`docs/MODELS.md`](docs/MODELS.md). Para una distribución
comercial conviene elegir o entrenar un modelo con términos compatibles con la
licencia final del producto.

> **Estado actual:** descargar el modelo activa la segmentación RVM tanto en la
> vista previa como en `/dev/video10`.

El backend carga el modelo fuera del bucle de video y puede intercambiarlo en
vivo sin detener la cámara. La máscara se calcula a resolución reducida,
conserva los tensores recurrentes propietarios de RVM sin copiarlos en Rust
entre frames y se compone sobre cada frame capturado. Cada sesión ONNX usa
como máximo cuatro hilos intra-op y optimización de grafo `Level3`. Al reconectar
o cambiar de modelo se reinician los estados y el historial de máscara.
Con CUDA, `IoBinding` mantiene los cuatro estados recurrentes en GPU entre
frames, tanto en FP32 como en FP16; sólo devuelve el alfa a CPU. La ruta CPU
y el respaldo conservan `Session::run`.

Los buffers RGBA de captura y composición se reutilizan en conjuntos acotados.
Un frame permanece intacto mientras inferencia o vista previa conserve su `Arc`;
el tono usa un buffer persistente y los fondos uniformes se cachean por tamaño
y color. Sin máscara, el compositor publica únicamente el fondo elegido.

FFmpeg es opcional para iniciar: la captura MJPEG/YUYV y la salida usan V4L2
directamente. Si la cámara necesita el respaldo, Maski avisa cuando FFmpeg no
está instalado o no está en `PATH`.

## Avatar con veadotube

Maski puede publicar en la cámara virtual el avatar de
[veadotube mini](https://olmewe.itch.io/veadotube-mini) 2.2 o posterior en
lugar de la webcam. veadotube no viene con Maski y Maski no lo abre:
instálalo aparte y ábrelo cuando quieras, que Maski lo detecta. Maski sólo es
compatible con veadotube y no está asociado a sus autores.

En veadotube:

1. En los ajustes del programa activa **PipeWire server** (necesita
   PipeWire 1.2 o posterior) y su servidor WebSocket, que Maski usa para las
   expresiones.
2. En la visualización elige el fondo «transparente»: con un fondo de color,
   Maski lo avisa.
3. Elige la frecuencia «limitado a 30». Con «sincronizado» veadotube dibuja a
   la frecuencia del monitor (Maski sigue publicando los FPS elegidos) y baja
   a unos 20 FPS si la ventana se minimiza.
4. Encuadra allí el avatar. Maski encaja el lienzo completo de la ventana de
   veadotube, centrado, en la salida.

En Maski:

- **Origen** (en la pestaña Cámara, sobre los ajustes): elige tu webcam o
  «veadotube». Con la cámara en marcha cambia en vivo entre la webcam en uso y
  veadotube, sin cortar la cámara virtual de la llamada. Con veadotube no se
  abre la webcam ni se carga el modelo, se puede iniciar sin webcam conectada
  y resolución y FPS son los de la salida.
- **Pestaña Cámara o Avatar**: muestra sólo las opciones del origen elegido. Con
  veadotube, su estado, las miniaturas de las expresiones del avatar (un clic
  la cambia en veadotube en unos 100 ms) y el espejo del avatar; con la
  webcam, sus ajustes de imagen y «Mantener los FPS con poca luz». La pestaña **Recorte** sólo
  aparece con la webcam: el avatar no usa el modelo.
- **Perfiles**: cada perfil guarda su fuente y la última expresión elegida en
  la cuadrícula. Al aplicarlo cambia de fuente y pone esa expresión si existe
  en el avatar; si no existe lo avisa y el perfil la conserva. Los perfiles
  siguen ligados a una webcam: sin ninguna conectada, la fuente se elige en
  cada sesión.
- **Bandeja**: el submenú **Origen** (Cámara · veadotube) cambia de fuente y
  guarda la elección en el perfil activo; **Perfil** aplica un perfil entero,
  con su fuente y su expresión.
- Con veadotube cerrado se publica el fondo de espera con «veadotube no está
  abierto», y al volver a abrirlo Maski se reconecta solo. Con varias
  instancias abiertas usa la más reciente.
- Al avatar no se le aplican el brillo de la webcam, el brillo y contraste de
  imagen ni «Mantener los FPS con poca luz», y «Desenfoque» usa el fondo de espera. Los espejos sí se
  aplican.

Medido con veadotube mini 2.2: 1280×720 a 30 FPS durante 30 minutos con
cerca de medio núcleo de CPU, y unos 57–63 ms desde la voz hasta el frame en
la cámara virtual, casi todo de veadotube.

## Comandos útiles

```bash
# Instalar dependencias del frontend
npm install

# Diagnóstico del sistema
./scripts/check-system.sh

# Cargar cámara virtual
sudo ./scripts/load-virtual-camera.sh
# Si otro programa cargó v4l2loopback sin «Maski Virtual Camera» o sin
# exclusive_caps=1 (elimina también sus otras cámaras virtuales)
sudo ./scripts/load-virtual-camera.sh --reload

# Descargar la cámara virtual. Maski la mantiene abierta incluso detenido:
# para recargar o descargar el módulo, primero «Salir» en la bandeja.
sudo ./scripts/unload-virtual-camera.sh

# Descargar modelo
MASKI_ACCEPT_RVM_GPL=1 ./scripts/download-rvm-model.sh fp32

# Ver, descargar, activar y verificar variantes
./scripts/manage-models.sh list
MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh download rvm-resnet50-fp32
MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh activate rvm-resnet50-fp32
./scripts/manage-models.sh verify

# Ejecutar Maski en desarrollo (dependencias de imagen optimizadas)
npm run tauri:dev

# Comprobar TypeScript y las reglas de hooks de React
npm run check

# Compilar solamente el frontend
npm run build

# Preparar Chromium y comprobar la interfaz en las tres dimensiones
npx playwright install chromium
npm run test:ui

# Comprobar todo el workspace Rust
cargo check --workspace

# Formatear Rust y verificar el formato
cargo fmt --all
cargo fmt --all -- --check

# Lint estricto de Rust
cargo clippy --workspace --all-targets -- -D warnings

# Ejecutar todas las pruebas Rust
cargo test --workspace

# Probar componentes individuales
cargo test -p maski-core
cargo test -p maski-linux
cargo test -p maski-app --lib

# Limpiar todos los artefactos de Cargo en target/
cargo clean

# Limpiar solamente los artefactos del paquete Tauri
cargo clean -p maski-app

# Compilación final
npm run tauri:build
```

## Instalar y actualizar en este equipo

Maski puede compilarse e instalarse dentro de tu usuario para este equipo, sin
copiar los modelos dentro del ejecutable:

```bash
sudo ./scripts/install-virtual-camera-autoload.sh  # sólo la primera vez
npm run install:local
```

La aplicación queda disponible en el menú del escritorio y mediante el comando
`maski`. Cuando hagas cambios en el código, ejecuta nuevamente
`npm run install:local`; el ejecutable se reemplaza, pero los perfiles, fondos y
modelos descargados permanecen en el directorio de datos de la aplicación.

En sesiones Wayland con el controlador NVIDIA, Maski desactiva automáticamente
el renderizador DMABUF de WebKitGTK para evitar el error de protocolo que puede
cerrar la aplicación al iniciar. Un valor definido manualmente en
`WEBKIT_DISABLE_DMABUF_RENDERER` siempre tiene prioridad.

Para que Maski se abra al iniciar sesión, oculto en la bandeja y con la cámara
virtual ya disponible, activa en **Configuración** (el engranaje junto a
«Actualizar todo») la casilla **Abrir Maski al iniciar sesión, en la
bandeja**. Escribe `~/.config/autostart/maski.desktop` (o el de
`$XDG_CONFIG_HOME`) con el ejecutable en uso: actívala desde la versión
instalada, no desde `npm run tauri:dev`. En un AppImage apunta al propio
`.AppImage`; si lo mueves, desactívala y vuelve a activarla. Si el archivo abre
otro ejecutable, el diálogo lo indica. Abrir Maski otra vez muestra la ventana.

Para desinstalar la aplicación local sin borrar esos datos:

```bash
npm run uninstall:local
```

También borra el autoarranque si abre esa instalación. Usa
`npm run uninstall:local -- --purge` únicamente si también quieres borrar
perfiles, fondos, preferencias y modelos. La configuración de la cámara virtual
se administra por separado con
`sudo ./scripts/uninstall-virtual-camera-autoload.sh`.

Si falta un modelo, Maski ofrece un botón de descarga en la pestaña **Recorte**.
Antes de descargar muestra la licencia del modelo y, al terminar, valida
el tamaño y SHA-256 del archivo. Por eso no necesitas volver a descargar los
modelos con cada actualización.

`cargo clean` puede liberar bastante espacio, pero la siguiente compilación será
completa y tardará más. No elimina el código fuente, los modelos descargados,
los fondos ni los perfiles guardados por Maski.

## Estructura

```text
maski/
├── src/                    # React + TypeScript
├── src-tauri/              # Aplicación Tauri y comandos Rust
├── crates/
│   ├── maski-core/         # Frames, máscaras y trait de segmentación
│   └── maski-linux/        # V4L2, CUDA, loopback e importación DMA-BUF
├── models/                 # Pesos locales ignorados por Git
├── scripts/                # Setup, diagnóstico y cámara virtual
├── docs/                   # Arquitectura y decisiones técnicas
└── .github/workflows/      # Validación automática
```

## Próximo paso de desarrollo

Consulta [`docs/PLAN_MEJORAS.md`](docs/PLAN_MEJORAS.md) para las fases en curso,
[`docs/PLAN_VEADOTUBE.md`](docs/PLAN_VEADOTUBE.md) para la fuente veadotube y
[`docs/ROADMAP.md`](docs/ROADMAP.md) para el estado del producto.

## Licencia

El código fuente de Maski se distribuye bajo la Mozilla Public License 2.0
([MPL-2.0](LICENSE)). Los modelos de segmentación se descargan por separado y
conservan la licencia indicada en su registro.
