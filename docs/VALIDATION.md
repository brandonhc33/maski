# Validación realizada al generar el proyecto

## Correcto

- `npm install` completado y `package-lock.json` generado.
- Auditoría npm: 0 vulnerabilidades reportadas.
- `npm run check` completado.
- `npm run build` completado con Vite.
- Todos los JSON fueron parseados.
- Todos los TOML fueron parseados.
- Todos los scripts Bash pasaron `bash -n`.
- Tauri CLI reconoció la configuración, React, Vite, `devUrl` y `frontendDist`.

## Limitación del entorno de generación

El contenedor usado para crear el ZIP no tenía `rustc`, Cargo, WebKitGTK 4.1 ni
librsvg instalados. Por esa razón no fue posible ejecutar `cargo check` ni una
compilación nativa completa de Tauri dentro de este entorno.

En CachyOS, ejecuta:

```fish
./scripts/setup-cachyos.sh
mise install
npm install
cargo test -p maski-core
cargo check -p maski-linux
npm run tauri:dev
```

## Validación de la Fase 2 (07-10-2026)

El entorno de desarrollo actual sí dispone de Rust y WebKitGTK. Se completaron
`npm run check` (TypeScript + ESLint), `npm run build`, `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y `cargo test --workspace`
(33 pruebas aprobadas y tres de hardware ignoradas).

Las cinco pruebas de `npm run test:ui` pasan en Chromium. Cubren 1280×720,
1366×768 y 960×640, biblioteca de 30 fondos, inicio/detención con IPC simulado,
coherencia de ajustes guardados, vista previa y pestañas por teclado. Véanse las
medidas antes/después y el alcance de esta validación en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#resultados-de-la-fase-2-07-10-2026).

La auditoría npm actual informa tres avisos en dependencias de desarrollo
preexistentes de Vite (`postcss`, `nanoid` y `source-map-js`); el resultado de
cero avisos indicado arriba corresponde sólo a la generación inicial.

## Revisión manual nativa en desarrollo (07-10-2026)

El usuario informó 10–12 FPS a baja resolución y 2–3 FPS a 1280×720 sobre
`63c209a` en `target/debug/maski-app`. La captura de diagnóstico a 1280×720,
20 FPS solicitados, Fluidez y RVM FP16/CUDA muestra 290,0 ms p50 de
decodificación y 67,4 ms p50 de conversión, frente a 4,1 ms de composición y
16,3 ms de inferencia. La tabla completa y las condiciones están en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#revisión-manual-nativa-y-corrección-de-desarrollo-07-10-2026).

Se corrige la configuración de desarrollo para optimizar `zune-jpeg`,
`zune-core`, `yuvutils-rs` e `image`, que antes quedaban sin optimizar aunque
`maski-app` tuviera `opt-level = 2`. Tras recompilar con `0ed58f4`, el usuario
confirma **30 FPS** en una captura nativa a 1280×720: decodificación
3,8/4,6 ms p50/p95, conversión 0,6/1,1 ms e inferencia 8,6/12,0 ms. El
formato visible indica ahora 30 FPS solicitados, frente a los 20 FPS de la
muestra anterior; no es una comparación controlada ni una prueba sostenida.

No se repitieron las pruebas de la sesión anterior ni se ejecutaron nuevas
pruebas de hardware. La recuperación de FPS está confirmada manualmente; la
revisión visual nativa completa y la salida con un consumidor real continúan
pendientes.

El usuario también detectó el aspecto incorrecto del diálogo de nuevo perfil
en WebKitGTK. Se sustituye `window.prompt` por un diálogo modal con el tema de
Maski, navegación por teclado y errores de guardado visibles. El usuario da
conformidad general a la revisión manual tras la corrección («las pruebas las
veo bien»). No se detallaron comprobaciones individuales de teclado,
dimensiones, persistencia ni salida con consumidor. TypeScript/ESLint y build
posteriores a `dad3eb2` siguen pendientes; no se ejecutaron nuevas pruebas
automáticas durante esta revisión.

## Comprobaciones pendientes del diálogo (continuación, 07-10-2026)

`npm run check` (TypeScript y ESLint) y `npm run build` pasan sobre `dad3eb2`.
Se añaden dos pruebas del diálogo: selección inicial, Escape, cancelación sin
crear y restauración de foco; error de guardado, conservación del nombre y
reintento con Enter. `npm run test:ui` pasa las siete pruebas con el Chromium
local indicado en el plan. Son pruebas de navegador con IPC simulado; no
acreditan persistencia real ni comportamiento en WebKitGTK o hardware.

## Buffers reutilizables, Fase 1.4 (07-10-2026)

Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: 37 pruebas aprobadas y tres de hardware ignoradas.
Las cuatro pruebas nuevas cubren frames retenidos en cola/trabajo, respaldo
con cola llena, reutilización del destino al perder máscara y actualización
del tono y de la caché uniforme por color/tamaño.

Se ejecuta la prueba release de 40 s antes y después con la misma LifeCam,
CUDA, 1280×720/30 y Fluidez. Ambas pasan y reportan 30/30,0/30 FPS;
composición 3,7/10,6 → 3,1/6,0 ms p50/p95 y RSS final +16,8 MiB entre
ejecuciones, estable dentro de cada muestra (+72 KiB). La tabla completa,
condiciones y límites están en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#resultados-de-14--buffers-reutilizables-07-10-2026).
Se comprobó que Maski estaba cerrado y `/dev/video0` y `/dev/video10` libres
antes de cada ejecución. No se ejecuta una revisión manual nueva ni una
prueba con vista previa nativa o consumidor real. El criterio de diez minutos
en CPU permanece pendiente.

## Escalado SIMD, avance de Fase 1.5 (07-10-2026)

Pasan `npm run check`, `npm run build`, `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: **42 pruebas aprobadas**, tres de hardware
ignoradas en la suite normal. No se repite Chromium porque no hay cambios de
interfaz.

Las cinco pruebas nuevas comparan Triangle/bilineal y Lanczos3 con la
implementación anterior al reducir y ampliar un patrón con alfa variable
(tolerancia de dos niveles por canal), rechazan buffers inválidos y verifican
reutilización/cadencia del desenfoque, identidad y geometría de la caché de
fondos y decodificación del JPEG de vista previa con dimensiones y contenido
actualizado. La diferencia inicial en Lanczos3 U8 se corrigió usando F32 antes
de completar la validación. El evento Tauri, WebKitGTK y el aspecto nativo de
la vista previa no se validan mediante estas pruebas.

Comparación release de 40 s antes (`259e019`) y después, con la misma
LifeCam, CUDA, 1280×720/30, Fluidez y desenfoque 48: ambas pasan con
30/30,0/30 FPS. Composición 3,7/7,1 → 3,0/3,6 ms p50/p95; RSS final
impreso 1 187 612 → 1 177 972 KiB, variación reportada +64 KiB en cada
ejecución. Se repitió la muestra posterior sin compilaciones concurrentes y
se comprobó Maski cerrado y nodos libres antes de cada ejecución. Las tablas,
condiciones y límites están en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#avance-de-15--escalado-simd-07-10-2026).
No se mide el rendimiento de fondos importados/JPEG ni se prueba vista previa
nativa o salida con consumidor. Es una comparación corta, sin conclusión
estadística ni atribución de cambios de inferencia al escalado.

En `061afa4` el preproceso seguía usando vecino más cercano y 1.5 quedó abierta
hasta la decisión del usuario sobre bilineal filtrado, registrada debajo.
Tampoco se completó el criterio de diez minutos en CPU ni se cambió el
requisito de FFmpeg.

## Preproceso bilineal filtrado, cierre de Fase 1.5 (07-10-2026)

El usuario autoriza reemplazar vecino más cercano por convolución bilineal
con filtrado al reducir a 256×144. Se conserva el tensor RGB planar NCHW
normalizado a 0..1 y se reutilizan escalador y destino RGBA reducido en el
hilo de inferencia. ONNX sigue consumiendo un `Vec<f32>` asignado por frame.

Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: **44 pruebas aprobadas**, tres de hardware
ignoradas. Las dos nuevas prueban el valor medio y estabilidad de un patrón
de alta frecuencia desplazado un píxel, normalización y canales, alfa
ignorado, reutilización del destino, fuente retenida sin modificaciones y
recuperación después de rechazar buffers inválidos. No demuestran una mejora
visual de cabello o bordes reales. No se repiten las comprobaciones frontend
de `061afa4` porque no hay cambios de interfaz.

La comparación release de 40 s antes (`061afa4`) y después usa la misma
LifeCam, RVM FP32/CUDA, MJPG 1280×720/30, Fluidez y los mismos efectos, sin
vista previa ni consumidor y sin compilaciones concurrentes. Ambas pasan
con 30/30,0/30 FPS. Preproceso 0,2/0,2 → 0,5/0,8 ms p50/p95; RSS final
impreso 1 169 616 → 1 176 528 KiB, con variación reportada de +68/+72 KiB
dentro de cada ejecución. Se comprobó Maski cerrado y nodos libres antes de
cada prueba y después del cierre. Véanse condiciones, tablas completas y
límites en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#cierre-de-15--preproceso-bilineal-filtrado-07-10-2026).

La Fase 1.5 queda completada. Esta muestra corta con CUDA no demuestra el
criterio de diez minutos en CPU ni una mejora visual sobre una persona real.
No se realizó una revisión manual nueva, ni una prueba de vista previa
nativa o salida con consumidor. El requisito de FFmpeg y los puntos 1.6–1.8
se mantienen pendientes.

## Ajustes de ONNX Runtime, Fase 1.6 (07-10-2026)

Se configura `intra_threads = min(4, ceil(available_parallelism / 2))` y
`GraphOptimizationLevel::Level3` en todas las rutas de sesión. Se verificó
`ort` 2.0.0-rc.12 y el runtime enlazado 1.24.2: el default era `All`, que
incluye también el nivel 4; `Level3` corresponde a layout. Los estados FP32
y FP16 se conservan como tensores propietarios y se prestan al frame
siguiente, sin copias Rust de sus datos/dimensiones. CUDA aún los transfiere
a CPU mediante `Session::run`; no se implementa `IoBinding`.

Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: **45 aprobadas y cuatro ignoradas**. Se repiten
las comprobaciones Rust después de ajustar el límite inicial de dos a cuatro
hilos. La prueba FP32/CPU con pesos disponibles compara varios frames contra
las copias anteriores bajo los mismos ajustes de sesión, recupera después
de una entrada inválida, verifica reinicio y conserva forma, contenido y
dirección de los estados retenidos después de soltar el modelo. La prueba
nueva sin pesos verifica ceros persistentes FP32/FP16. La prueba ignorada
FP16/CUDA se ejecuta explícitamente y pasa el mismo ciclo, exigiendo CUDA.

Comparaciones release de 40 s antes/después, mismas condiciones por par,
sin compilaciones concurrentes: FP32/CPU, FP32/CUDA y FP16/CUDA sostienen
30/30,0/30 FPS. Inferencia p50/p95: CPU 19,9/25,7 → 21,0/26,2 ms;
FP32/CUDA 5,3/11,6 → 9,4/13,3 ms; FP16/CUDA 7,2/15,5 → 7,1/10,4 ms.
No hay una mejora uniforme de latencia. Se descartó el límite de dos hilos
por el p95 CPU de 35,7 ms y se repitió una muestra FP16 que había usado
respaldo CPU al mover el binario fuera del directorio de providers.

Dos soaks adicionales de 40 s pasan los cambios en vivo FP32→FP16 y
FP16→FP32 en CUDA, ambos con 30 FPS. El reinicio por reconexión se cubre por
el método probado y su ruta existente; no se simula una desconexión física.
Se identificaron dispositivos, se comprobaron Maski cerrado y nodos libres
antes de ocuparlos, y libres al terminar. Tablas completas, RSS, condiciones
y límites en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#comparación-final-de-16--cuatro-hilos-07-10-2026).

Los percentiles son las ventanas móviles finales de 300 muestras, no todos
los frames. Las muestras cortas no establecen significación estadística,
causalidad por una optimización aislada, mejora visual ni el criterio de diez
minutos en CPU. No se prueba vista previa nativa ni consumidor real; no se
repite revisión manual ni frontend porque sólo cambian Rust y documentación.
FFmpeg sigue siendo obligatorio, y 1.7–1.8 quedan pendientes.

## FFmpeg opcional al iniciar (07-10-2026)

El usuario autoriza quitar el requisito global de FFmpeg. `start` inicia sin
buscar ese ejecutable; si la captura necesita el respaldo y éste falta, se
muestra un error con la cámara y la instrucción de instalarlo. Se actualizan
README, arquitectura, dependencias, distribución y el comprobador del sistema.

Pasan `cargo fmt --all --check`, clippy estricto, `cargo test --workspace`
(**46 aprobadas, cuatro ignoradas**) y `bash -n scripts/check-system.sh`.
La prueba nueva aísla el PATH del comando hijo, comprueba el error por falta
de FFmpeg y no abre nodos V4L2 ni modifica el entorno global.

La prueba release de 40 s pasa con un PATH que sólo contiene `udevadm` y
`v4l2-ctl`, comprobando que no resuelve FFmpeg: LifeCam MJPG 1280×720/30,
FP32/CPU, Fluidez y salida `/dev/video10`, sin vista previa ni consumidor.
Publica 30/30,0/30 FPS; inferencia 21,5/26,6 ms p50/p95, RSS final
185 388 KiB y delta reportado +32 KiB. Cambia al mismo modelo a los 2 s.
Se comprobó Maski cerrado y nodos libres antes y después, sin compilaciones
concurrentes. Condiciones y alcance en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#ffmpeg-opcional--decisión-autorizada-07-10-2026).

FFmpeg sigue instalado en el sistema; se excluyó del PATH del proceso de
prueba. No se afirma mejora de rendimiento ni se prueban YUYV/H264 en
hardware, vista previa nativa o consumidor real. No hay cambios frontend y
no se repiten sus comprobaciones ni la revisión manual. El usuario aplaza
explícitamente la prueba de diez minutos en CPU: el criterio sigue pendiente
y se continuará con 1.7, CUDA IoBinding. La decisión sobre FFmpeg queda resuelta.

## CUDA IoBinding, Fase 1.7 (07-10-2026)

Se comprueba la API instalada de `ort` 2.0.0-rc.12 y la implementación del
runtime 1.24.2. En CUDA real, `r1..r4` permanecen en GPU entre frames; los
ceros persistentes se transfieren al cargar con `Tensor::to` síncrono.
`IoBinding` transfiere la fuente desde CPU y entrega sólo el alfa en CPU,
después de sincronizar. CPU y respaldo conservan `Session::run`. Los bindings
se limpian por llamada para evitar sobrescribir estados usados como entrada;
un error conserva el conjunto anterior y el reinicio vuelve a los ceros.

Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: **46 aprobadas y cinco ignoradas**. La prueba
FP32/CPU usa los pesos disponibles. Se ejecutan explícitamente en release
las pruebas FP32/CUDA y FP16/CUDA, de forma secuencial: ambas pasan y exigen
el backend CUDA. Comparan varios frames contra `Session::run` con copias
CPU (tolerancia de alfa 1e-5), verifican residencia, rechazo de extracción
CPU de memoria GPU, ceros persistentes, outputs retenidos sin sobrescribir,
reinicio, recuperación tras entrada inválida y error de rank dentro del
binding, limpieza y propiedad después de soltar el modelo. Las comprobaciones
de datos GPU transfieren primero a CPU mediante `Tensor::to`.

Se conservan las rutas de reinicio de estados/historial temporal por
reconexión y cambio de modelo. No se simula desconexión física ni un fallo
real del driver CUDA; el respaldo CPU existente se conserva por construcción,
incluyendo errores al preparar el binding. No cambian frontend ni controles
del usuario; no se repiten Chromium ni revisión manual.

Las comparaciones release de 40 s antes (`83aa0a4`) y después usan la misma
LifeCam, MJPG 1280×720/30, Fluidez, efectos y backend CUDA confirmado,
sin vista previa ni consumidor y sin compilaciones concurrentes. Las cuatro
muestras pasan con 30/30,0/30 FPS. Inferencia p50/p95: FP32/CUDA
8,0/10,2 → 5,0/11,1 ms; FP16/CUDA 4,8/8,4 → 5,3/9,1 ms.
**No hay mejora uniforme de latencia.** La sincronización explícita, los
bindings y la salida `fgr` no solicitada acompañan la permanencia de estados
en GPU; las muestras no separan sus efectos ni la carga de otras aplicaciones.
El RSS final observado aumenta ≈19,2 MiB en FP32 y baja ≈3,7 MiB en FP16;
no se atribuyen esas diferencias completas al cambio ni se mide VRAM.

También pasan dos soaks de 40 s con cambios en vivo FP32→FP16 y FP16→FP32,
backend final CUDA, mensaje de modelo cambiado y 30 FPS. Inferencia final
5,2/8,9 y 5,4/12,7 ms; RSS final 1 707 256 y 1 705 300 KiB, con delta
reportado +20 y +64 KiB. Se identificaron los dispositivos y se comprobó
Maski cerrado y los nodos libres antes de ocuparlos.

Los FPS resumen muestras a 32 y 40 s; las latencias son las ventanas móviles
finales de 300 muestras, no percentiles de toda la ejecución. Las consultas
de RSS impresas son posteriores a las usadas para calcular el delta. Estas
muestras cortas no establecen significación estadística ni prueban mejora
visual, vista previa nativa o consumidor real. Condiciones y tablas completas
en [`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#comparación-de-17--estados-residentes-en-gpu-07-10-2026).

La muestra adicional FP32/CPU dura **40 s** y pasa con 30/30,0/30 FPS,
inferencia 20,8/25,0 ms p50/p95, RSS final 186 956 KiB y delta +76 KiB.
No se presenta como comparación de rendimiento. Se confirmó Maski detenido
y ambos nodos libres al finalizar. **1.7 queda completada**; la prueba de
diez minutos en CPU sigue aplazada por el usuario y el criterio de Fase 1
permanece pendiente. No se implementan 1.8 ni otras fases. FFmpeg continúa
opcional al iniciar.

## Refinador RVM, evaluación de Fase 1.8 (07-10-2026)

Con los dos modelos instalados, en FP32/CPU, FP32/CUDA y FP16/CUDA, `src`
640×360 con ratio 0,4 produce `pha` de **640×360**; con 256×144 y 1,0, de
256×144. Los cuatro estados recurrentes tienen la misma forma en ambas. Se
implementa el candidato `RvmInput::REFINED` sin cambiar el predeterminado
(`RvmInput::BASE`): dimensiones de máscara tomadas de `pha`, radios del
posproceso escalados por ancho, mapas del compositor por tamaño de máscara
y morfología/desenfoque O(n). El contrato ONNX de 1.6–1.7 se conserva.

Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: **50 aprobadas y seis ignoradas**. Las pruebas
release FP32/CUDA y FP16/CUDA de ciclo recurrente, ahora con ambas
entradas, pasan ejecutadas explícitamente y en secuencia. No hay cambios
frontend; no se repiten check, build ni Chromium.

Los soaks release de 40 s comparan BASE y REFINED con el mismo binario y
condiciones (LifeCam MJPG 1280×720/30, Fluidez, efectos por defecto, sin
vista previa ni consumidor, sin compilaciones concurrentes). Los seis pasan
con 30/30,0/30 FPS y 29,8–30,1 máscaras nuevas por segundo. El candidato
añade ≈1 ms de preproceso, ≈1,2 ms de posproceso e inferencia +0,7 (CPU),
+0,6 (FP32/CUDA) y +2,6 ms p50 (FP16/CUDA). En CPU el p95 sumado del hilo de
inferencia queda en 32,7 ms, cerca del presupuesto de 33,3 ms. Los cambios
en vivo FP32↔FP16 con el candidato pasan con CUDA y 30 FPS. Una serie previa
detectó un posproceso de 4,5–5,4 ms con los filtros O(n·r) y se corrigió
antes de esta medición. Tablas en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#evaluación-de-18--refinador-rvm-07-10-2026).
Se comprobó Maski detenido y nodos libres antes y después.

No hay evidencia visual: no se atribuye mejora de bordes a pruebas
sintéticas ni a latencias, y no se capturaron imágenes de la cámara. La
prueba ignorada `exports_refiner_comparison` permite generarla. **1.8 sigue
abierta** hasta esa revisión y la decisión del usuario. La prueba de diez
minutos en CPU sigue aplazada y el criterio de Fase 1, pendiente.

## Refinador automático, cierre de Fase 1.8 (07-10-2026)

El usuario revisa la comparación de su webcam y confirma bordes mejores a
640×360. Decide adoptarlo con CUDA y mantener 256×144 en CPU y con capturas
menores que 640×360. `RvmInputPolicy::Automatic` resuelve la entrada con el
backend real y el tamaño de captura, también al cambiar de modelo en vivo.

Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace`: **51 aprobadas y seis ignoradas**. Las pruebas
release FP32/CUDA y FP16/CUDA pasan explícitamente. Cinco soaks de 40 s con
la política automática (FP32/CUDA, FP16/CUDA, CPU, CUDA→CPU y CPU→FP16/CUDA)
pasan con 30 FPS, 30,0–30,1 máscaras/s y la entrada esperada en cada caso.
Tabla en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#adopción-de-18--refinador-automático-07-10-2026).
Se comprobó Maski detenido y nodos libres antes y después.

La captura del usuario muestra además poca luz, la silla y fondo oscuro como
primer plano; se registra como punto 1.9 sin atribuirlo a la resolución. La
prueba de diez minutos en CPU sigue aplazada y el criterio de Fase 1,
pendiente. No hay cambios frontend.

## Selector de calidad del recorte (07-10-2026)

El usuario autoriza elegir la calidad en la pestaña Recorte: Automática,
Rendimiento (256×144) o Detalle (640×360). Se guarda por perfil, los perfiles
anteriores reciben Automática y el cambio se aplica en vivo.

Pasan `npm run check`, `npm run build`, `npm run test:ui` (siete pruebas
Chromium con IPC simulado), `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` y
`cargo test --workspace` (**53 aprobadas y seis ignoradas**). Dos soaks
release de 40 s cambian la calidad en vivo: FP32/CUDA Automática →
Rendimiento termina en 256×144 y FP32/CPU Automática → Detalle en 640×360,
ambos con 30 FPS y 29,9–30,1 máscaras/s. Tabla en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#selector-de-calidad-del-recorte-07-10-2026).
No se valida el selector en WebKitGTK ni con revisión manual.

## Brillo de la webcam, Fase 1.9 (07-10-2026)

El usuario pide brillo automático medido sobre la persona y un ajuste manual
de la webcam. Se implementan como «Brillo de la webcam» por perfil (Sin
cambios por defecto, Manual o Automático), restaurando el valor original al
detener, al volver a Sin cambios y al desconectar. Los deslizadores de tono
por software pasan a llamarse «Brillo/Contraste de imagen».

Una medición previa de la LifeCam muestra que `brightness` actúa sobre todo
como desplazamiento (los negros suben casi tanto como la media) y que no
altera los FPS. Pasan `npm run check`, `npm run build`, las siete pruebas
Chromium con IPC simulado, `cargo fmt --all --check`, clippy estricto y
`cargo test --workspace` (**57 aprobadas y seis ignoradas**). Tres soaks
release de 40 s en FP32/CUDA (Automático, Manual 80 % y Sin cambios) pasan
con 30 FPS y 30 máscaras/s, y la prueba comprueba que el brillo vuelve a 140
al detener. Detalle en
[`PLAN_MEJORAS.md`](PLAN_MEJORAS.md#implementación-de-19--brillo-de-la-webcam-07-10-2026).

No se comprobó que mejore el recorte con poca luz: la escena estaba bien
iluminada durante las pruebas. Tampoco se validan WebKitGTK ni una
desconexión física con el control abierto. 1.9 queda abierta hasta la
revisión del usuario.
