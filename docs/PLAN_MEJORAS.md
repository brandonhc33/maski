# Plan de mejoras

Revisión del 07-10-2026 sobre `f515234`. Ordena todo lo pendiente por fases;
cada fase cierra con un criterio verificable. El estado del producto sigue en
[`ROADMAP.md`](ROADMAP.md).

| Fase | Tema | Prioridad |
| --- | --- | --- |
| 0 | Arreglos críticos, métricas y CI | Inmediata (corta) |
| 1 | Pipeline nativo con crates | Inmediata |
| 2 | Interfaz compacta sin scroll | Alta (paralelizable con 1) |
| 3 | Estabilidad y respuesta | Alta |
| 4 | Biblioteca de fondos | Media |
| 5 | Cámara virtual (v4l2loopback + PipeWire) | Media |
| 6 | Modelos | Media |
| 7 | Fondo de video | Al final |

## Crates nuevos

| Crate | Versión | Uso | Reemplaza |
| --- | --- | --- | --- |
| `v4l` | 0.14 | Captura mmap y salida a v4l2loopback (`Output` + `write()`) | Los dos procesos FFmpeg |
| `zune-jpeg` | 0.5 | Decodificar MJPG (ya llega como dependencia de `image`) | Decodificación en FFmpeg |
| `yuvutils-rs` | 0.8 | YUYV ↔ RGBA con SIMD | `format=` de FFmpeg/swscale |
| `fast_image_resize` | 6.1 | Escalado SIMD: blur, fondos, vista previa, preproceso | `image::imageops::resize` |
| `ort` | 2.0.0-rc.12 (actual) | `IoBinding`, hilos y nivel de optimización | — |
| `pipewire` | 0.10 | Nodo de cámara virtual PipeWire (fase 5) | — |

FFmpeg es opcional al iniciar: queda como respaldo si falla la captura directa
o para formatos poco comunes (H264). La importación de videos que lo use
corresponde a la fase 7.

---

## Fase 0 — Arreglos críticos, métricas y CI

- [x] **Privacidad:** no publicar la cámara sin máscara. Con `mask == None` el
  compositor devolvía el frame original al iniciar y tras
  cada reconexión. Publicar el fondo elegido a pantalla completa hasta la primera
  máscara.
- [x] **Métricas por etapa:** captura (intervalo entre frames), preproceso,
  inferencia, posproceso, composición y escritura (p50/p95). La conversión a
  YUYV ocurre dentro de FFmpeg y queda incluida en escritura hasta la fase 1.
- [x] **CI completo:** `check.yml` solo prueba `maski-core`. Agregar
  `cargo test --workspace` y `cargo clippy --workspace --all-targets` con las
  dependencias de WebKit que ya instala `release.yml`.

Criterio: ningún frame sin efecto llega a `/dev/video10`; CI corre los 22 tests.

### Línea base (07-10-2026)

`--release`, 1280×720/30, RVM MobileNetV3 FP32 en CUDA, LifeCam HD-3000 (MJPG),
40 s: **23–25 FPS**, RSS estable.

| Etapa | p50 ms | p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 2,7 | 127,4 |
| Preproceso | 0,3 | 0,7 |
| Inferencia | 7,8 | 14,5 |
| Posproceso | 0,5 | 0,9 |
| Composición | 5,0 | 10,4 |
| Escritura | 1,6 | 3,6 |

Con CUDA el procesamiento cabe de sobra en 33 ms. **El límite es la entrega de
frames.** Confirmado en la fase 1: es la cámara. Con exposición automática
(`auto_exposure` = Aperture Priority) y poca luz, la LifeCam baja a 7,5 FPS
tanto con FFmpeg como con `v4l` o `v4l2-ctl`. Con exposición manual de 15,6 ms
entrega 30 FPS y el pipeline los sostiene. Falta repetir la medición en CPU.

### Captura FFmpeg frente a `v4l` (exposición manual, 30 s)

| | FPS | Captura p50/p95 | Decodificación | Composición | Procesos FFmpeg |
| --- | --- | --- | --- | --- | --- |
| FFmpeg (`fa8f428`) | 30/30/30 | 30,6 / 40,7 ms | dentro de FFmpeg | 4,2 ms | 2 |
| `v4l` directo | 30/30/30 | 32,0 / 36,0 ms | 3,2 ms | 3,8 ms | 1 (salida) |

El intervalo de captura con `v4l` sale del timestamp del driver y casi no tiene
variación; con FFmpeg medía cuándo llegaba cada frame por el pipe.

### Salida FFmpeg frente a `v4l` (exposición manual, 40 s, CUDA)

| | FPS | Composición | Conversión YUYV | Escritura | Procesos FFmpeg |
| --- | --- | --- | --- | --- | --- |
| FFmpeg (`dd6cd3b`) | 30/30/30 | 3,5 / 6,1 ms | en otro proceso | 1,3 / 1,7 ms (pipe) | 1 |
| `v4l` directo | 30/30/30 | 3,5 / 6,1 ms | 0,3 / 0,5 ms | 0,2 / 0,2 ms | 0 |

Conversión y escritura juntas (0,5 ms p50) cuestan menos que sólo escribir al
pipe de FFmpeg, que además convertía en su propio proceso. RSS estable en ambos
(+68 y +72 KiB). Un consumidor FFmpeg sobre `/dev/video10` recibe la imagen
correcta.

## Fase 1 — Pipeline nativo con crates

Objetivo pendiente del Hito 1: 720p/30 sostenido. La línea base apunta a la
captura, así que se empieza por ahí.

1. [x] **Captura directa con `v4l`** (`capture.rs`): mmap con 4 buffers, MJPG
   con `zune-jpeg` y YUYV con `yuvutils-rs`. Inserta las tablas Huffman
   estándar cuando la cámara las omite (LifeCam) y vuelve a FFmpeg si los
   primeros frames no se pueden decodificar o el formato no se soporta.
2. [x] **Exposición ("Fluidez" por perfil):** exposición manual en la escala
   `máximo / 2^n`, empezando por el peldaño que ocupa ≤ 90 % de un frame. Si
   la cadencia medida no llega, baja un peldaño y reinicia sólo la captura
   (hasta 3 veces); si no alcanza, restaura y avisa. La LifeCam sólo respeta
   esos valores exactos (156 → 30 FPS; 150 o 160 → 7,5 FPS) y sólo adopta la
   exposición al iniciar el stream. Con poca luz: 7,5 → 30 FPS. Al detener se
   restauran los valores originales; el brillo se compensa a mano.
   Al desactivar Fluidez se selecciona exposición automática entre los modos
   que anuncia la webcam (prioridad de apertura o automático completo), también
   con restauración al detener. El cambio en vivo reinicia sólo la captura.
3. [x] **Salida directa con `v4l`** (`output.rs`): RGBA → YUV 4:2:2 planar →
   YUYV con `yuvutils-rs` (no trae RGBA → YUYV directo), BT.601 de rango
   limitado como `format=yuyv422`, en buffers reutilizados. Se escribe con
   `write()` y no con el `OutputStream` mmap: éste encola cada buffer recién al
   pedir el siguiente y retrasaría un frame cada publicación (y el primero,
   hasta después de confirmar el inicio). En v4l2loopback `write()` copia al
   siguiente buffer del anillo y publica sin bloquear; cuesta una copia de
   1,8 MB (0,2 ms). La detección de consumidores ignora el descriptor propio
   (`O_RDWR`), no todo el proceso. Elimina el FFmpeg de salida, su stderr sin
   leer y el zombie de `output.kill()` sin `wait()`.
4. [x] **Buffers reutilizables:** buffers RGBA de captura directa y respaldo
   FFmpeg en un pool de seis slots; composición en tres slots para salida y
   vista previa. Sólo se escribe en un `Arc` exclusivo, sin copias al retenerlo
   otro hilo. Tono en scratch persistente y LUT cacheada por brillo/contraste;
   fondos de color/transparente cacheados por tamaño y color. La salida ya
   reutilizaba sus buffers. No elimina las asignaciones internas de zune-jpeg,
   ni las de escalado/desenfoque (1.5) o inferencia (1.6–1.7).
5. [x] **`fast_image_resize`:** desenfoque, fondos, vista previa JPEG y
   preproceso de inferencia migrados. El preproceso usa bilineal filtrado a
   256×144, autorizado por el usuario, con escalador y destino RGBA reutilizados.
6. [x] **ONNX Runtime:** sesiones con hasta cuatro hilos intra-op, acotados a
   la mitad de los procesadores disponibles, y `GraphOptimizationLevel::Level3`;
   conservar tensores recurrentes propietarios y prestarlos al siguiente frame.
7. [x] **CUDA `IoBinding`:** mantener `r1..r4` en la GPU entre frames,
   FP32/FP16, con alfa sincronizado en CPU y estados anteriores intactos ante errores.
8. [x] **Refinador RVM:** `src` 640×360 con `downsample_ratio` 0,4 frente al
   256×144 con 1,0. El usuario confirma bordes mejores en su webcam; se adopta
   automáticamente con CUDA y capturas de al menos 640×360. CPU y capturas
   menores conservan 256×144; se reevalúa al cambiar de modelo en vivo. El
   perfil permite elegir Automática, Rendimiento (256×144) o Detalle (640×360).
9. [ ] **Brillo con poca luz:** a 30 FPS la LifeCam no admite más exposición
   que 15,6 ms y no tiene ganancia; RVM recibe el frame sin el tono de Maski.
   Implementado, a petición del usuario, «Brillo de la webcam» por perfil:
   Sin cambios (predeterminado), Manual o Automático (mide a la persona con la
   máscara). Se restaura al detener. **Falta comprobar con poca luz** que
   mejore el recorte.

Criterio: 1280×720/30 sostenido 10 min en CPU (`sustains_processed_frames_for_ten_minutes`)
y sin procesos FFmpeg en el camino normal.

### Resultados de 1.4 — Buffers reutilizables (07-10-2026)

`FramePool` reserva seis slots RGBA para captura y tres para composición.
El pool mantiene cada `Arc<Vec<u8>>`; `Arc::get_mut` comprueba la exclusividad
antes de decodificar o componer. No usa `Arc::make_mut`, no crece ni bloquea
esperando un lector. La vista previa conserva el canal de capacidad uno y un
envío cada dos frames. El respaldo FFmpeg reutiliza los mismos buffers y un
scratch para drenar frames descartados. El análisis de cabeceras Huffman usa
un iterador sin el `Vec` anterior y conserva la inserción para la LifeCam.

`compose_into` escribe todo el destino prestado. El tono reutiliza su scratch
y cachea la LUT por brillo/contraste; la caché uniforme guarda sólo el último
color RGBA al tamaño fijo del compositor, incluido transparente. La salida
V4L2 conserva `write()`, buffers reutilizados y BT.601 de rango limitado.
Las pruebas verifican lectores retenidos, reutilización de la misma memoria,
cola llena en el respaldo, actualización del tono/caché y que al perder la
máscara no quede la persona del frame anterior en el destino.

Comparación release antes (`8badc25`, código de pipeline idéntico a `4af65ac`)
y después de 1.4 en esta continuación. Misma LifeCam `/dev/video0`, salida
`/dev/video10`, RVM MobileNetV3 FP32/CUDA, MJPG 1280×720/30, Fluidez,
desenfoque 48, brillo/contraste 100, sensibilidad 65, bordes 42, temporal 65,
sin espejos, sin vista previa ni consumidor. Ambas ejecuciones duran 40 s y
cambian el modelo a los 2 s como hace la prueba existente. Antes de cada una
se comprobó que Maski estaba cerrado y ambos nodos libres. Comando idéntico:

```bash
MASKI_SOAK_SECONDS=40 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
```

Las latencias son el resumen final de las ventanas móviles de 300 muestras
por etapa; no percentiles calculados sobre todos los frames de los 40 s.

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 2,8 / 4,9 | 2,8 / 3,0 |
| Preproceso | 0,1 / 0,4 | 0,1 / 0,2 |
| Inferencia | 10,0 / 16,6 | 7,9 / 12,5 |
| Posproceso | 0,4 / 0,8 | 0,4 / 0,7 |
| Composición | 3,7 / 10,6 | 3,1 / 6,0 |
| Conversión | 0,3 / 0,8 | 0,4 / 0,6 |
| Escritura | 0,2 / 0,3 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max (muestras a 32 y 40 s) | 30 / 30,0 / 30 | 30 / 30,0 / 30 |
| RSS a 32 / 40 s | 1 165 072 / 1 165 080 KiB | 1 182 296 / 1 182 304 KiB |
| Variación RSS entre esas muestras | +72 KiB | +72 KiB |

La reserva de memoria aumenta el RSS final observado en 17 224 KiB
(≈16,8 MiB) a cambio de evitar asignar los buffers RGBA por frame. Estas dos
muestras cortas mantienen la cadencia y muestran menor tiempo de composición;
no establecen una ganancia estadística ni atribuyen a buffers la variación de
inferencia. No ejercitan la vista previa real ni los ajustes de tono/color en
hardware: esas rutas se verifican por pruebas de memoria y compositor. No se
afirma cero asignaciones en todo el pipeline: zune-jpeg tiene scratch interno
y el escalado/desenfoque e inferencia siguen pendientes de sus puntos.

Validación: `cargo fmt --all --check`, clippy estricto y `cargo test --workspace`
pasan (**37 pruebas aprobadas**, tres de hardware ignoradas en la suite normal).
La prueba de hardware de 40 s pasa antes y después con CUDA. TypeScript,
ESLint, build y las siete pruebas Chromium con IPC simulado se completaron
para el diálogo pendiente, sin repetirlas después de los cambios sólo Rust.
El criterio de diez minutos en CPU continúa pendiente. FFmpeg sigue siendo
obligatorio al iniciar, sin cambiar la decisión pendiente del usuario.
El siguiente punto es **1.5, escalado SIMD**.

### Avance de 1.5 — Escalado SIMD (07-10-2026)

Se integra `fast_image_resize` 6.1, también optimizado en desarrollo. El
desenfoque y la vista previa conservan Triangle mediante convolución bilineal,
con fuentes prestadas, scratch persistente y buffers de destino reutilizados.
Se conservan reducción e intensidad del desenfoque, actualización cada tres
frames y ampliación bilineal integrada en la composición. La vista previa
mantiene canal de capacidad uno, envío cada dos frames, máximo de 640 px,
JPEG de calidad 72 y dimensiones originales en el evento.

Los fondos de imagen mantienen Lanczos3 y el estiramiento actual; *cover*
continúa en Fase 4. La comparación automatizada detectó diferencias de hasta
29 niveles al ampliar un patrón de alto contraste con la ruta U8: ésta
recorta valores intermedios. Se corrige con escalado SIMD F32 y conversión a
U8 sólo al final, conservando los lóbulos negativos entre pasadas como
`image::resize`. Ese scratch se libera tras actualizar la caché. Los canales
se filtran por separado, sin premultiplicar alfa, como antes. La caché usa
`Weak` para identificar la fuente sin retener sus píxeles ni confundir una
dirección reutilizada por el asignador.

Las cinco pruebas nuevas comparan reducción, ampliación y tamaño idéntico
contra los filtros anteriores, incluido alfa no uniforme (tolerancia de dos
niveles por canal); rechazan buffers inválidos; verifican reutilización y
cadencia del desenfoque, actualización de la caché de imagen y geometría
estirada; y decodifican JPEG para comprobar dimensiones, color y actualización
del contenido reutilizado. Las pruebas existentes de privacidad y pools
siguen aplicando. No se afirma cero asignaciones: el escalador puede preparar
coeficientes, JPEG/base64 tienen asignaciones y ONNX sigue pendiente.

En `061afa4` el preproceso seguía a 256×144 con vecino más cercano. Se consultó al
usuario antes de cambiarlo a convolución bilineal para reducir aliasing:
puede cambiar los bordes de segmentación. El punto 1.5 quedó abierto hasta
resolver esa decisión; la autorización y el cierre se registran debajo.
FFmpeg mantuvo su requisito de inicio.

Validación: TypeScript/ESLint, build, formato Rust, clippy estricto y
`cargo test --workspace` pasan (**42 aprobadas**, tres de hardware ignoradas).
No se repite Chromium al no haber cambios de interfaz.

Comparación corta release: antes `259e019`, después este avance de 1.5.
Misma LifeCam `/dev/video0`, salida `/dev/video10`, RVM MobileNetV3 FP32/CUDA,
MJPG 1280×720/30, Fluidez, desenfoque 48, brillo/contraste 100, sensibilidad
65, bordes 42, temporal 65, sin espejos, vista previa ni consumidor. Ambas
ejecuciones duran 40 s y cambian de modelo a los 2 s. Se identificaron los
dispositivos y se comprobaron Maski cerrado y nodos libres antes de ejecutarlas.
Se descartó una ejecución posterior que coincidió con una compilación Rust;
la muestra de la tabla se repitió sin compilaciones concurrentes. Comando:

```bash
MASKI_SOAK_SECONDS=40 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
```

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 2,5 / 2,9 | 2,4 / 2,7 |
| Preproceso (sin cambio) | 0,2 / 0,3 | 0,2 / 0,2 |
| Inferencia | 5,3 / 11,6 | 9,8 / 14,0 |
| Posproceso | 0,4 / 0,8 | 0,4 / 0,5 |
| Composición | 3,7 / 7,1 | 3,0 / 3,6 |
| Conversión | 0,5 / 0,7 | 0,5 / 0,7 |
| Escritura | 0,2 / 0,2 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max (muestras a 32 y 40 s) | 30 / 30,0 / 30 | 30 / 30,0 / 30 |
| RSS final impreso | 1 187 612 KiB | 1 177 972 KiB |
| Variación RSS reportada por la prueba | +64 KiB | +64 KiB |

Las latencias resumen las ventanas móviles finales de 300 muestras por
etapa, no todos los frames de los 40 s. El RSS impreso se consulta después de
la muestra usada para calcular la variación. Ambas pruebas pasan y mantienen
la cadencia; se observa menor latencia de composición y ≈9,4 MiB menos de RSS
final. Una comparación corta no establece significación estadística ni
atribuye a escalado la variación de inferencia o de RSS. Sólo ejercita el
desenfoque en hardware: los fondos importados y JPEG se cubren con pruebas
automatizadas, sin medir su rendimiento ni probar vista previa nativa o
consumidor. El criterio de diez minutos en CPU continúa pendiente.

### Cierre de 1.5 — Preproceso bilineal filtrado (07-10-2026)

El usuario autoriza bilineal filtrado tras consultar su conveniencia. Se
integra `InferencePreprocessor::preprocess`: convolución bilineal SIMD con
filtrado al reducir, fuente RGBA prestada y destino fijo de 256×144. El
escalador y ese destino se conservan en el hilo de inferencia. La conversión
posterior mantiene RGB planar NCHW y normalización a 0..1; alfa no pondera RGB.
El tensor `Vec<f32>` sigue asignándose por frame y se entrega a ONNX como
antes. No se cambian sensibilidad, bordes, suavizado temporal, dimensiones
del tensor, `downsample_ratio`, estados recurrentes ni ajustes de ONNX.

Dos pruebas nuevas verifican reducción de aliasing y estabilidad ante un
desplazamiento de un píxel en un patrón sintético de alta frecuencia; orden
RGB planar, normalización, alfa ignorado, destino reutilizado sin modificar
lectores del frame y recuperación después de rechazar buffers inválidos.
Esto verifica el filtro y el contrato del preproceso; no demuestra una mejora
visual de cabello o bordes sobre una persona real.

Validación: `cargo fmt --all --check`, clippy estricto y
`cargo test --workspace` pasan (**44 pruebas aprobadas**, tres de hardware
ignoradas en la suite normal). Las pruebas existentes de ONNX, privacidad,
tono, espejos y lectores retenidos siguen pasando. TypeScript, build y
Chromium no se repiten porque no hay cambios de frontend; check y build se
completaron para `061afa4` en la continuación anterior.

Comparación release antes (`061afa4`, vecino más cercano) y después del
preproceso bilineal. Misma LifeCam `/dev/video0`, salida `/dev/video10`, RVM
MobileNetV3 FP32/CUDA, MJPG 1280×720/30, Fluidez, desenfoque 48,
brillo/contraste 100, sensibilidad 65, bordes 42, temporal 65, sin espejos,
vista previa ni consumidor. Ambas pruebas duran 40 s, cambian el modelo a
los 2 s y se ejecutan sin compilaciones concurrentes. Se identificaron los
dispositivos y se comprobaron Maski cerrado y ambos nodos libres antes de
cada una. Se confirmó que quedaron libres al terminar. Comando idéntico:

```bash
MASKI_SOAK_SECONDS=40 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
```

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 2,4 / 2,9 | 2,5 / 3,0 |
| Preproceso | 0,2 / 0,2 | 0,5 / 0,8 |
| Inferencia | 8,3 / 12,1 | 8,6 / 13,1 |
| Posproceso | 0,4 / 0,5 | 0,4 / 0,6 |
| Composición | 3,3 / 4,8 | 3,5 / 5,1 |
| Conversión | 0,4 / 0,6 | 0,5 / 1,0 |
| Escritura | 0,2 / 0,3 | 0,3 / 0,4 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max (muestras a 32 y 40 s) | 30 / 30,0 / 30 | 30 / 30,0 / 30 |
| RSS impreso a 32 / 40 s | 1 169 612 / 1 169 616 KiB | 1 176 520 / 1 176 528 KiB |
| Variación RSS reportada por la prueba | +68 KiB | +72 KiB |

Ambas pasan. El filtrado añade 0,3 ms al p50 de preproceso observado y mantiene
la cadencia en esta muestra. El RSS final es ≈6,8 MiB mayor y estable dentro
de cada ejecución; no se atribuye toda esa diferencia al buffer reducido ni
al scratch. Las latencias son las ventanas móviles finales de 300 muestras
por etapa, no percentiles de todos los frames de los 40 s. Las consultas de
RSS impresas son posteriores a las usadas para calcular la variación. La
comparación corta no demuestra significación estadística, mejora visual en
personas reales ni el criterio de diez minutos en CPU; tampoco prueba vista
previa nativa o salida con consumidor.

**1.5 completada.** El siguiente punto es **1.6, ajustes de ONNX Runtime**.
El criterio de Fase 1 en CPU y la decisión sobre FFmpeg siguen pendientes.

### Implementación de 1.6 — Ajustes de ONNX Runtime (07-10-2026)

Se revisaron `LoadedModel::load`, `RvmSegmenter::infer` y `RecurrentState`,
además del código local exacto de `ort` 2.0.0-rc.12. Su constructor llama
`CreateSessionOptions` sin fijar hilos ni optimización. El runtime enlazado
es **1.24.2**: intra-op por defecto es 0 (pool según núcleos físicos), ejecución
secuencial y optimización `All`. No era correcto dar por hecho que faltaban
optimizaciones ni confundir `Level3` con `All`: rc.12 mapea el primero a
`ORT_ENABLE_LAYOUT` (3); `All` incluye además el nivel 4 de transformaciones
para tipos no soportados. Fuentes primarias:
[opciones de sesión 1.24.2](https://github.com/microsoft/onnxruntime/blob/v1.24.2/onnxruntime/core/framework/session_options.h),
[niveles de transformación](https://github.com/microsoft/onnxruntime/blob/v1.24.2/include/onnxruntime/core/optimizer/graph_transformer_level.h),
[API de opciones](https://github.com/microsoft/onnxruntime/blob/v1.24.2/onnxruntime/core/session/abi_session_options.cc)
y [hilos](https://onnxruntime.ai/docs/performance/tune-performance/threading.html).

`rvm_session_builder` fija `intra_threads = min(4, ceil(available_parallelism / 2))`
(uno si falla la consulta) y `GraphOptimizationLevel::Level3` para CPU, CUDA
y el respaldo CPU. Es un límite conservador para competir menos con rayon,
incluido el solapamiento de sesiones al cargar otro modelo; no se presenta
como óptimo universal. No se cambian ejecución, spinning, arena, provider
CUDA, preproceso, ratio ni posproceso.

`RecurrentTensors` conserva cuatro tensores cero iniciales y las cuatro
salidas propietarias del último frame, con tipo FP32 o FP16.
`SessionOutputs::remove` comparte el `Arc` interno del `OrtValue`, incluyendo
la sesión que lo creó; el siguiente `run` toma vistas prestadas. Se eliminan
las copias Rust de datos y dimensiones tanto al extraer como al alimentar los
estados. Sólo se sustituye el conjunto si todas las salidas son válidas; un
error conserva los estados anteriores. `reset` descarta las salidas y vuelve
a los ceros persistentes. Reconexión y cambio de modelo conservan el reinicio
del historial de máscara. No se implementa `IoBinding`: `Session::run` sigue
entregando estados en CPU y CUDA mantiene las transferencias. Fuente y alfa
siguen asignándose; FP16 también convierte la fuente a un `Vec<f16>`.

La prueba CPU existente se amplía a tres frames sintéticos distintos contra
un oráculo con las copias anteriores y los mismos ajustes de sesión, seguida
de entrada inválida, recuperación y reinicio (alfa con tolerancia 1e-5). Los estados retenidos conservan forma,
contenido y dirección después de soltar el modelo. Una prueba nueva comprueba
que el reinicio FP32/FP16 reutiliza los ceros iniciales; otra, ignorada en la
suite normal, aplica el mismo ciclo real a FP16/CUDA y exige ese backend.
El soak permite `MASKI_SOAK_CPU=1`, `MASKI_SOAK_MODEL` y
`MASKI_SOAK_SWAP_MODEL` sólo en pruebas, para seleccionar backend, precisión
e intercambio en vivo sin cambiar preferencias del producto.

Pasan `cargo fmt --all --check`, clippy estricto y `cargo test --workspace`:
**45 aprobadas y cuatro ignoradas**. Los pesos FP32 estaban disponibles y la
prueba CPU se ejecutó. No hay cambios frontend: no se repiten check, build,
Chromium ni la revisión manual.

Se evaluó primero un límite de dos hilos. En muestras de 40 s mantuvo 30 FPS,
pero FP32/CPU pasó de 19,9/25,7 a 24,8/35,7 ms de inferencia p50/p95;
FP32/CUDA pasó de 5,3/11,6 a 8,1/12,8 ms. Se descartó ese límite y se
recompiló con cuatro en este Ryzen 5 5600X (6 núcleos / 12 procesadores).
La comparación final usa únicamente la configuración adoptada; no mezcla
las muestras de dos y cuatro hilos ni atribuye causalidad a un cambio aislado.

Una primera muestra prevista como FP16/CUDA se descartó: al copiar el
binario de referencia a `/tmp` quedó fuera del directorio de bibliotecas del
provider y usó respaldo CPU. Se repitió desde `target/release/deps`,
confirmando CUDA. Las líneas base finales usan el pipeline de `39f0277`
con sólo selectores de prueba para CPU/precisión, sin modificar inferencia.

### Comparación final de 1.6 — Cuatro hilos (07-10-2026)

Release antes (`39f0277`, copias recurrentes y defaults de sesión) y después
(configuración de cuatro hilos en este equipo, `Level3` y tensores retenidos).
Misma LifeCam `/dev/video0`, salida `/dev/video10`, MJPG 1280×720/30,
Fluidez, desenfoque 48, brillo/contraste 100, sensibilidad 65, bordes 42,
temporal 65, sin espejos, vista previa ni consumidor. Cada par usa los mismos
pesos y backend indicados. Ejecuciones de 40 s, con cambio al mismo modelo
a los 2 s. Se identificaron los dispositivos y se comprobaron Maski cerrado
y nodos libres antes de cada ejecución, sin compilaciones concurrentes.
Comando común y selectores añadidos, que también se aplicaron a la línea base:

```bash
MASKI_SOAK_SECONDS=40 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
# FP32/CPU: añadir MASKI_SOAK_CPU=1
# FP16/CUDA: añadir MASKI_SOAK_MODEL=rvm-mobilenetv3-fp16
```

La línea base CPU y la repetición válida FP16 se ejecutaron directamente con
el binario de pruebas compilado (mismo filtro y opciones), sin recompilar el
pipeline al añadir selectores. Se confirmó el backend real en los resultados.
Las latencias son ventanas móviles finales de 300 muestras por etapa, no
percentiles de todos los frames de los 40 segundos. Las consultas de RSS
impresas son posteriores a las que utiliza la prueba para calcular su delta.

**FP32/CPU**

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 3,5 / 5,6 | 4,3 / 6,3 |
| Preproceso | 0,7 / 1,3 | 0,8 / 1,2 |
| Inferencia | 19,9 / 25,7 | 21,0 / 26,2 |
| Posproceso | 0,5 / 0,8 | 0,6 / 0,7 |
| Composición | 5,0 / 7,7 | 5,8 / 8,0 |
| Conversión | 0,7 / 1,9 | 0,6 / 0,8 |
| Escritura | 0,3 / 0,5 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max | 30/30,0/30 | 30/30,0/30 |
| RSS impreso a 32 / 40 s, KiB | 189 592 / 189 604 | 188 432 / 188 432 |
| Variación RSS reportada | +76 KiB | +64 KiB |

**FP32/CUDA**

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 2,4 / 3,0 | 2,4 / 2,6 |
| Preproceso | 0,5 / 1,2 | 0,5 / 0,6 |
| Inferencia | 5,3 / 11,6 | 9,4 / 13,3 |
| Posproceso | 0,4 / 0,6 | 0,4 / 0,5 |
| Composición | 3,3 / 4,7 | 3,2 / 3,9 |
| Conversión | 0,4 / 1,2 | 0,4 / 0,8 |
| Escritura | 0,2 / 0,3 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max | 30/30,0/30 | 30/30,0/30 |
| RSS impreso a 32 / 40 s, KiB | 1 175 944 / 1 175 948 | 1 172 096 / 1 172 100 |
| Variación RSS reportada | +40 KiB | +68 KiB |

**FP16/CUDA**

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 3,6 / 7,0 | 2,5 / 2,9 |
| Preproceso | 0,8 / 2,3 | 0,5 / 0,8 |
| Inferencia | 7,2 / 15,5 | 7,1 / 10,4 |
| Posproceso | 0,7 / 1,2 | 0,4 / 0,5 |
| Composición | 6,9 / 20,2 | 3,3 / 4,5 |
| Conversión | 0,8 / 2,0 | 0,5 / 0,9 |
| Escritura | 0,3 / 0,5 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max | 30/30,0/30 | 30/30,0/30 |
| RSS impreso a 32 / 40 s, KiB | 1 599 060 / 1 599 060 | 1 577 288 / 1 577 308 |
| Variación RSS reportada | +0 KiB | +28 KiB |

Las seis muestras pasan y sostienen 30 FPS publicados. La inferencia CPU
observada aumenta 1,1 ms p50 y 0,5 ms p95; FP32/CUDA aumenta 4,1/1,7 ms;
FP16/CUDA baja 0,1/5,1 ms. No hay una ganancia uniforme de latencia. Se
eliminan las copias Rust de estados por construcción, pero estas muestras
no separan su efecto del límite de hilos, del nivel de grafo ni de variación
entre ejecuciones. No demuestran significación estadística ni una mejora
visual sobre una persona real. El RSS final observado baja aproximadamente
1,1 MiB en CPU, 3,8 MiB en FP32/CUDA y 21,2 MiB en FP16/CUDA, con variación
pequeña dentro de cada muestra; no se atribuye toda esa diferencia a estados.
No se prueba vista previa nativa, consumidor real ni reconexión física.
El criterio de diez minutos en CPU continúa pendiente.

La prueba FP16/CUDA de ciclo recurrente pasa ejecutada explícitamente.
También pasan dos soaks adicionales de 40 s con intercambio entre precisiones
a los 2 s, bajo las mismas condiciones de captura/efectos: FP32→FP16 y
FP16→FP32. Ambos confirman el backend CUDA final, el mensaje de modelo
cambiado y 30/30,0/30 FPS. Sus latencias finales de inferencia son 7,0/9,0 y
5,0/10,6 ms p50/p95, respectivamente; no se mezclan con los pares anteriores
porque conservan ambas precisiones en memoria durante la transición.
RSS final impreso: 1 712 788 y 1 699 340 KiB, delta reportado +68 KiB en ambos.
Se comprobó de nuevo que los nodos quedaron libres después de las pruebas.

**1.6 completada.** El siguiente punto es **1.7, CUDA IoBinding**; no se adelanta
su implementación ni la del refinador RVM. La medición de diez minutos en CPU
y la decisión sobre FFmpeg siguen pendientes. FFmpeg continúa obligatorio
al iniciar.

### FFmpeg opcional — Decisión autorizada (07-10-2026)

Tras cerrar 1.6, el usuario autoriza hacer FFmpeg opcional. `start` deja de
exigir `ffmpeg -version`: la captura directa MJPEG/YUYV y la salida V4L2
pueden iniciar sin ese ejecutable. Si se necesita el respaldo por otro
formato o por un fallo de captura directa, su lanzamiento detecta
`ErrorKind::NotFound` y devuelve un error con la cámara afectada y la
instrucción de instalar FFmpeg. Los demás errores conservan su detalle.
El flujo existente publica este error; no se modifica la interfaz.

Se actualizan README, arquitectura, dependencias y distribución. El `.deb`
continúa recomendando FFmpeg y los scripts de preparación lo instalan como
respaldo conveniente; no se convierte en dependencia obligatoria. El
comprobador del sistema lo etiqueta como opcional y marca su ausencia con
`[--]` en vez de `[X]`.

Validación: formato Rust, clippy estricto, `cargo test --workspace`
(**46 aprobadas, cuatro ignoradas**) y `bash -n scripts/check-system.sh`
pasan. Una prueba nueva lanza el respaldo con un PATH hijo vacío, sin cambiar
el entorno global ni abrir V4L2, y comprueba el error y la instrucción de
instalar FFmpeg.

Se ejecuta el binario de pruebas release durante 40 s con un `PATH` aislado
que sólo contiene `udevadm` y `v4l2-ctl`: se comprueba antes que FFmpeg no se
puede resolver. Misma LifeCam `/dev/video0`, salida `/dev/video10`, MJPG
1280×720/30, Fluidez, FP32/CPU, efectos por defecto y sin vista previa ni
consumidor. Se confirma el cambio al mismo modelo a los 2 s.
**30/30,0/30 FPS**, RSS final impreso 185 388 KiB y variación reportada
+32 KiB; inferencia p50/p95 21,5/26,6 ms. Son las ventanas móviles finales
de 300 muestras, no percentiles de todos los frames. Se comprobaron Maski
cerrado y nodos libres antes y después, sin compilaciones concurrentes.
Este resultado verifica el inicio directo sin FFmpeg en PATH; no implica
que se haya desinstalado del sistema, mejora de rendimiento, validación visual,
YUYV/H264 en hardware, consumidor real ni diez minutos en CPU. No se repiten
frontend, Chromium ni revisión manual porque no hay cambios de interfaz.

La prueba de diez minutos en CPU se aplaza explícitamente por petición del
usuario. El criterio sigue pendiente; no bloquea continuar con **1.7, CUDA
IoBinding**, que queda para la siguiente continuación. La decisión sobre
FFmpeg queda resuelta.

### Implementación de 1.7 — CUDA IoBinding (07-10-2026)

Se comprueba el código instalado de `ort` 2.0.0-rc.12: `create_binding`,
`bind_input`, `bind_output_to_device`, `run_binding`, `synchronize_inputs`,
`synchronize_outputs`, `clear` y `Tensor::to`. `MemoryInfo::new` usa dispositivo
CUDA 0 o CPU 0, `AllocatorType::Device` y `MemoryType::Default`. `to` emplea
una sesión Identity interna con copia síncrona; las variantes asíncronas no
se usan. Fuentes primarias del runtime 1.24.2:
[I/O Binding](https://onnxruntime.ai/docs/performance/tune-performance/iobinding.html),
[implementación de binding](https://github.com/microsoft/onnxruntime/blob/v1.24.2/onnxruntime/core/session/IOBinding.cc)
y [provider CUDA](https://github.com/microsoft/onnxruntime/blob/v1.24.2/onnxruntime/core/providers/cuda/cuda_execution_provider.cc).

`LoadedModel::load` prepara los ceros GPU y el binding dentro del intento
CUDA; si esa preparación falla, conserva el respaldo CPU existente. Cada
`RecurrentTensors` CUDA mantiene sus cuatro ceros persistentes en GPU y un
`CudaBinding`. `infer_rvm` enlaza los estados anteriores sin copiar datos ni
dimensiones Rust; ORT entrega `r1o..r4o` en GPU y transfiere `pha` a CPU.
`fgr`, que no consume Maski, no se solicita. Se comprueban tipo y dispositivo
de las cuatro salidas antes de sustituir el conjunto. Nunca se leen estados
GPU como slices CPU. Fuente, ratio y alfa siguen asignándose; FP16 sigue
convirtiendo la fuente a `Vec<f16>`.

Se sincronizan inputs antes de ejecutar y outputs antes de leer el alfa.
En CUDA 1.24.2 estas sincronizaciones llaman a `cudaDeviceSynchronize`, por
lo que también tienen un coste y pueden esperar otra actividad de la GPU.
Se limpia el binding en cada llamada para impedir la reutilización de una
salida que se está usando como entrada. Los outputs extraídos conservan su
`OrtValue` y la sesión mediante `Arc`, sobreviven a `clear` y se prestan al
frame siguiente. Ante errores se intenta sincronizar el trabajo pendiente,
se limpia el binding y se conserva el conjunto anterior. `MemoryInfo` no
implementa `Send` en rc.12; se crean dos descriptores locales por llamada,
sin introducir `unsafe` para enviarlos entre hilos. `IoBinding` sí es `Send`.

CPU y el respaldo conservan `Session::run`, los ceros en CPU y las salidas
propietarias. `reset` vuelve a los ceros del dispositivo sin asignaciones.
Se conservan las rutas de reinicio por reconexión y de historial temporal
al cambiar de modelo. No cambian hilos, `Level3`, provider, exposición,
captura, pools, efectos, interfaz ni el preproceso 256×144 con ratio 1,0.
FFmpeg continúa opcional y no se implementa 1.8 ni otras fases.

La prueba de ciclo recurrente FP32/CPU se amplía y se ejecuta también en
FP32/CUDA y FP16/CUDA (ignoradas en la suite normal). Compara varios frames
contra el oráculo `Session::run` con copias CPU, verifica residencia real y
rechazo de slices GPU, ceros persistentes, recuperación después de entrada
inválida y error de rank en `RunWithBinding`, limpieza de bindings, reinicio,
y vida útil después de soltar el modelo. Retiene los outputs del primer
frame y verifica que las siguientes llamadas no cambien contenido, forma
ni dirección. Las lecturas de comprobación transfieren primero a CPU con
`Tensor::to`; esas copias existen sólo en pruebas.

Pasan formato Rust, clippy estricto y `cargo test --workspace`: **46
aprobadas y cinco ignoradas**. Los pesos estaban disponibles y FP32/CPU
se ejecutó en la suite normal. Las dos pruebas CUDA de ciclo recurrente se
ejecutan explícitamente en release, sin concurrencia entre precisiones, y
pasan exigiendo CUDA. No se simula un fallo real del driver ni una
desconexión física. No hay cambios frontend ni nueva revisión manual.

### Comparación de 1.7 — Estados residentes en GPU (07-10-2026)

Release antes (`83aa0a4`, `Session::run` con estados en CPU) y después de
IoBinding. Misma LifeCam `/dev/video0`, salida `/dev/video10`, MJPG
1280×720/30, Fluidez, desenfoque 48, brillo/contraste 100, sensibilidad 65,
bordes 42, temporal 65, sin espejos, vista previa ni consumidor. Cada par usa
los mismos pesos/precisión y se confirmó el backend CUDA real. Cada ejecución dura
40 s y cambia al mismo modelo a los 2 s. Se identificaron los dispositivos y
se comprobaron Maski cerrado y nodos libres antes de ocuparlos; las muestras
no coinciden con compilaciones. Los FPS resumen las dos muestras a 32 y 40 s.
La GPU también ejecutaba el escritorio y
otras aplicaciones: no se aisló su carga. Comandos idénticos por par:

```bash
MASKI_SOAK_SECONDS=40 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
# FP16/CUDA: añadir MASKI_SOAK_MODEL=rvm-mobilenetv3-fp16
```

**FP32/CUDA**

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 2,5 / 2,7 | 2,7 / 3,3 |
| Preproceso | 0,5 / 0,7 | 0,6 / 0,9 |
| Inferencia | 8,0 / 10,2 | 5,0 / 11,1 |
| Posproceso | 0,4 / 0,5 | 0,5 / 0,8 |
| Composición | 3,2 / 3,9 | 4,2 / 6,1 |
| Conversión | 0,4 / 0,5 | 0,6 / 0,9 |
| Escritura | 0,2 / 0,2 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max | 30/30,0/30 | 30/30,0/30 |
| RSS impreso a 32 / 40 s, KiB | 1 154 576 / 1 154 328 | 1 173 936 / 1 173 944 |
| Variación RSS reportada | −232 KiB | +72 KiB |

**FP16/CUDA**

| Etapa | Antes p50/p95 ms | Después p50/p95 ms |
| --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 2,5 / 2,8 | 2,7 / 3,2 |
| Preproceso | 0,5 / 0,7 | 0,6 / 0,7 |
| Inferencia | 4,8 / 8,4 | 5,3 / 9,1 |
| Posproceso | 0,4 / 0,5 | 0,4 / 0,6 |
| Composición | 3,2 / 3,9 | 3,6 / 4,9 |
| Conversión | 0,4 / 0,7 | 0,5 / 0,8 |
| Escritura | 0,2 / 0,3 | 0,2 / 0,3 |

| Resultado | Antes | Después |
| --- | --- | --- |
| FPS min/prom/max | 30/30,0/30 | 30/30,0/30 |
| RSS impreso a 32 / 40 s, KiB | 1 571 844 / 1 571 864 | 1 568 088 / 1 568 088 |
| Variación RSS reportada | +84 KiB | +12 KiB |

Las cuatro muestras pasan y mantienen 30 FPS. En FP32 la inferencia baja
3,0 ms p50 pero sube 0,9 ms p95; en FP16 aumenta 0,5/0,7 ms. **No hay
ganancia uniforme de latencia.** Se eliminan las transferencias CPU↔GPU de
los cuatro estados entre frames por construcción, pero las muestras no
aislan su efecto de la sincronización explícita, los bindings, la salida
`fgr` no solicitada y la variación de carga. Hay dos descriptores MemoryInfo
y nuevos outputs por llamada; la copia inicial usa las sesiones Identity
cacheadas por `ort`. No se afirma cero asignaciones ni reutilización de los
buffers de salida GPU: se prioriza no sobrescribir estados retenidos ni
modificarlos ante errores.

El RSS final observado aumenta ≈19,2 MiB en FP32 y baja ≈3,7 MiB en FP16;
la variación dentro de cada muestra es pequeña. No se atribuyen esas
diferencias completas al cambio ni se mide VRAM. Las latencias son las
ventanas móviles finales de 300 muestras, no percentiles de todos los frames.
Las consultas de RSS impresas son posteriores a las usadas para calcular el
delta. Son muestras cortas, sin conclusión estadística ni validación visual,
vista previa nativa o consumidor real.

Dos soaks adicionales de 40 s comprueban el intercambio en vivo entre
precisiones en ambos sentidos a los 2 s, bajo las mismas condiciones de
captura y efectos. Pasan con backend CUDA final, mensaje de modelo cambiado
y 30/30,0/30 FPS. No se mezclan con los pares anteriores porque durante la
transición conviven las dos precisiones en memoria.

| Cambio | Inferencia final p50/p95 ms | RSS impreso a 32 / 40 s, KiB | Delta reportado |
| --- | --- | --- | --- |
| FP32→FP16 | 5,2 / 8,9 | 1 707 248 / 1 707 256 | +20 KiB |
| FP16→FP32 | 5,4 / 12,7 | 1 705 300 / 1 705 300 | +64 KiB |

Una muestra adicional FP32/CPU de **40 s** pasa con 30/30,0/30 FPS, cambio
al mismo modelo y las mismas condiciones de captura/efectos. Inferencia
20,8/25,0 ms p50/p95; RSS impreso 186 944 / 186 956 KiB a 32 / 40 s y
delta reportado +76 KiB. Verifica la ruta CPU conservada, sin compararla con
una nueva línea base CPU ni afirmar ganancia. Comando común con
`MASKI_SOAK_CPU=1`. Se confirmó de nuevo Maski detenido y ambos nodos libres
al terminar todas las pruebas.

**1.7 completada.** Se actualizan README, arquitectura, plan y validación.
La prueba de diez minutos en CPU sigue explícitamente aplazada por el usuario:
el criterio de Fase 1 permanece pendiente y no bloqueó este punto. No se
ejecuta esa prueba ni se implementa 1.8, el refinador u otras fases. FFmpeg
continúa opcional. No se realiza push.

### Evaluación de 1.8 — Refinador RVM (07-10-2026)

**Formas reales.** Se inspeccionaron los dos modelos instalados (hashes
iguales al registro) con el mismo `ort` 2.0.0-rc.12, en FP32/CPU, FP32/CUDA y
FP16/CUDA. Todas las dimensiones espaciales son simbólicas. Con `src` 256×144
y ratio 1,0, `pha` mide 144×256. Con `src` 640×360 y ratio 0,4, **`pha` mide
360×640**: el refinador devuelve el alfa al tamaño de `src`. Los estados no
cambian entre ambas (C×H×W: `r1o` 16×72×128, `r2o` 20×36×64, `r3o`
40×18×32, `r4o` 64×9×16) porque la red base trabaja a 256×144 internos.
`fgr` también sale a 640×360; CUDA no lo solicita y CPU lo descarta.

**Usos de la resolución revisados.** `INFERENCE_WIDTH/HEIGHT` se usaban en el
tensor `src`, el preproceso, `process_alpha` (morfología, feather y tamaño de
la máscara) y los mapas de interpolación del `Compositor`, además de pruebas.
El compositor construía `mask_x/mask_y` para 256×144 pero indexaba con
`mask.width`: con una máscara de 640 px no habría fallado, sino que habría
muestreado sólo su esquina superior izquierda. No se cambió la constante
globalmente; se sustituyó por `RvmInput { width, height, downsample_ratio }`:

- `RvmInput::BASE` (256×144, 1,0) es el predeterminado del producto
  (`start_engine` lo pasa en `PipelineConfig`). `RvmInput::REFINED` (640×360,
  0,4) es el candidato; sólo lo selecciona `MASKI_SOAK_REFINER=1` en pruebas.
  La entrada pertenece al pipeline y se conserva al cambiar de modelo.
- `InferencePreprocessor` reduce al tamaño de `src` con el mismo bilineal
  filtrado y RGB planar NCHW normalizado, ignorando alfa.
- `infer_rvm` construye `src` y el ratio desde la entrada. `take_rvm_outputs`
  toma las dimensiones de la forma de `pha` (exige `[1, 1, alto, ancho]`) y
  devuelve `RvmAlpha`; no supone el tamaño anterior. El resto del contrato
  ONNX de 1.6–1.7 no cambia: hilos, `Level3`, ceros y salidas propietarias,
  `Session::run` en CPU, binding CUDA con `r1o..r4o` en GPU y `pha` en CPU,
  sincronizaciones, limpieza y conservación de estados ante errores.
- `process_alpha` usa las dimensiones del alfa. Umbral y transición no son
  espaciales y no cambian; los radios de morfología y feather se escalan por
  `ancho / 256` para cubrir la misma fracción del frame (factor 1 en BASE).
- `TemporalMaskSmoother` ya reiniciaba el historial al cambiar de tamaño;
  se añade una prueba. Reconexión y cambio de modelo siguen reiniciando
  estados e historial.
- El `Compositor` reconstruye sus mapas cuando cambia el tamaño de la
  máscara; la máscara oculta pasa a ser de 1×1, totalmente transparente.

**Problema nuevo corregido.** La primera medición del candidato mostró el
posproceso en 4,5–5,4 ms p50 (0,4–0,5 en BASE): morfología y desenfoque de
caja eran O(n·r) y el candidato tiene 6,25 veces más píxeles y radios
2,5 veces mayores. En una microprueba release llegaba a 9,5–12,9 ms con
sensibilidad o bordes no predeterminados. Se reescriben en O(n): suma
deslizante y van Herk/Gil-Werman, recorriendo filas contiguas también en la
pasada vertical. La morfología da resultados idénticos a la anterior y el
desenfoque difiere como mucho 1e-5 (la implementación anterior queda como
oráculo en pruebas). Microprueba orientativa, 200 iteraciones:

| `process_alpha` | 256×144 antes → después | 640×360 antes → después |
| --- | --- | --- |
| Sensibilidad 65, bordes 42 | 0,52 → 0,23 ms | 5,07 → 1,93 ms |
| Sensibilidad 100, bordes 42 | 0,90 → 0,47 ms | 9,48 → 3,17 ms |
| Sensibilidad 30, bordes 100 | 1,03 → 0,48 ms | 12,87 → 3,23 ms |

**Pruebas.** Los preprocesos y el ciclo recurrente FP32/CPU, FP32/CUDA y
FP16/CUDA se ejecutan con ambas entradas: paridad con el oráculo de copias
(mismo tamaño y ratio, tolerancia 1e-5), dimensiones de `pha`, residencia
GPU, outputs retenidos sin modificar, error de entrada y de rank en el
binding, recuperación, reinicio y propiedad. Las pruebas nuevas cubren el
tamaño y los radios escalados del posproceso, máscaras de ambos tamaños y
su ausencia en el compositor, el reinicio temporal al cambiar de tamaño y
la equivalencia de los filtros deslizantes. El soak informa máscaras nuevas
por segundo mediante un contador interno de `PipelineHandle`: los FPS
publicados no esperan a la inferencia y no revelarían una máscara más lenta.

**Comparación.** Mismo binario release para cada par, cambiando sólo
`MASKI_SOAK_REFINER`. LifeCam `/dev/video0`, salida `/dev/video10`, MJPG
1280×720/30, Fluidez, efectos por defecto (desenfoque 48, sensibilidad 65,
bordes 42, temporal 65), sin espejos, vista previa ni consumidor; 40 s y
cambio al mismo modelo a los 2 s. Se identificaron los dispositivos y se
comprobaron Maski cerrado y nodos libres antes de cada muestra, sin
compilaciones concurrentes. La GPU también atendía el escritorio.

```bash
MASKI_SOAK_SECONDS=40 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
# candidato: añadir MASKI_SOAK_REFINER=1
# FP32/CPU: MASKI_SOAK_CPU=1 · FP16/CUDA: MASKI_SOAK_MODEL=rvm-mobilenetv3-fp16
```

| Etapa p50/p95 ms | CPU BASE | CPU REFINED | FP32/CUDA BASE | FP32/CUDA REFINED | FP16/CUDA BASE | FP16/CUDA REFINED |
| --- | --- | --- | --- | --- | --- | --- |
| Captura (intervalo) | 32,0 / 36,0 | 32,0 / 36,0 | 32,0 / 36,0 | 32,0 / 36,0 | 32,0 / 36,0 | 32,0 / 36,0 |
| Decodificación | 3,9 / 6,2 | 4,0 / 6,9 | 2,6 / 2,9 | 2,6 / 2,9 | 2,6 / 3,0 | 2,6 / 2,9 |
| Preproceso | 0,7 / 1,4 | 1,6 / 2,9 | 0,5 / 0,8 | 1,2 / 1,7 | 0,5 / 0,7 | 1,2 / 1,8 |
| Inferencia | 20,9 / 25,6 | 21,6 / 27,5 | 5,2 / 12,5 | 5,8 / 14,5 | 7,3 / 10,9 | 9,9 / 12,6 |
| Posproceso | 0,3 / 0,4 | 1,6 / 2,3 | 0,2 / 0,3 | 1,3 / 1,6 | 0,2 / 0,2 | 1,3 / 1,6 |
| Composición | 5,1 / 7,3 | 5,1 / 7,6 | 3,2 / 3,9 | 3,3 / 4,2 | 3,2 / 4,2 | 3,3 / 4,0 |
| Conversión | 0,7 / 1,1 | 0,6 / 1,1 | 0,4 / 0,7 | 0,4 / 0,7 | 0,4 / 0,6 | 0,5 / 0,7 |
| Escritura | 0,3 / 0,4 | 0,2 / 0,4 | 0,2 / 0,3 | 0,2 / 0,3 | 0,2 / 0,3 | 0,2 / 0,3 |

| Resultado | CPU BASE | CPU REFINED | FP32/CUDA BASE | FP32/CUDA REFINED | FP16/CUDA BASE | FP16/CUDA REFINED |
| --- | --- | --- | --- | --- | --- | --- |
| FPS min/prom/max | 30/30,0/30 | 30/30,0/30 | 30/30,0/30 | 30/30,0/30 | 30/30,0/30 | 30/30,0/30 |
| Máscaras/s (32→40 s) | 30,0 | 29,8 | 29,9 | 29,9 | 29,9 | 30,1 |
| RSS a 32 / 40 s, KiB | 189 012 / 189 016 | 193 704 / 193 708 | 1 170 340 / 1 170 344 | 1 180 388 / 1 180 392 | 1 573 504 / 1 572 492 | 1 582 592 / 1 582 596 |
| Variación RSS reportada | +68 KiB | +68 KiB | +68 KiB | +36 KiB | −948 KiB | +40 KiB |

Las seis muestras pasan con 30 FPS publicados y sin perder máscaras. El
candidato añade 0,6–1,1 ms p50 de preproceso y 1,1–1,3 ms de posproceso. La
inferencia sube 0,7 ms p50 en CPU, 0,6 en FP32/CUDA y 2,6 en FP16/CUDA; esta
última incluye convertir a `f16` una fuente 6,25 veces mayor. En CPU, la suma
de p95 del hilo de inferencia (2,9 + 27,5 + 2,3 = 32,7 ms) queda muy cerca de
un frame de 33,3 ms: el margen es escaso aunque la muestra mantuviera 29,8
máscaras/s. El RSS final es 4,6–9,8 MiB mayor con el candidato y estable
dentro de cada muestra; no se mide VRAM. La mejora del posproceso también
se aplica a BASE.

Dos soaks adicionales con el candidato cambian en vivo entre precisiones a
los 2 s. Pasan con backend CUDA final, mensaje de modelo cambiado y 30 FPS:

| Cambio con REFINED | Máscaras/s | Inferencia final p50/p95 ms | RSS a 32 / 40 s, KiB | Delta |
| --- | --- | --- | --- | --- |
| FP32→FP16 | 30,0 | 10,7 / 13,7 | 1 714 804 / 1 714 812 | +72 KiB |
| FP16→FP32 | 29,9 | 6,1 / 15,0 | 1 727 892 / 1 727 900 | +72 KiB |

Una serie previa, con los filtros O(n·r), dio el mismo resultado de FPS y
máscaras/s y es la que detectó el coste del posproceso; no se mezcla con
estas tablas. Los percentiles son ventanas móviles finales de 300 muestras,
y las máscaras/s se calculan entre las muestras de 32 y 40 s. Las consultas
de RSS impresas son posteriores a las usadas para el delta.

**Límites y decisión pendiente.** Estas mediciones sólo establecen que el
candidato cabe en el presupuesto de 30 FPS en este equipo. **No hay evidencia
visual**: no se atribuye mejora de bordes a las pruebas sintéticas ni a las
latencias, y no se capturaron imágenes de la cámara del usuario. Para la
comparación visual queda una prueba ignorada que procesa los mismos frames
de la webcam con ambas entradas (modelo, preproceso e historial temporal
propios) y guarda `camara.png`, `mascara-<tamaño>.png` y
`composicion-<tamaño>.png` sobre fondo verde:

```bash
MASKI_REFINER_COMPARISON_DIR=/tmp/maski-refinador cargo test --release -p maski-app exports_refiner_comparison -- --ignored --nocapture
# opcionales: MASKI_SOAK_MODEL, MASKI_SOAK_CPU=1, MASKI_REFINER_COMPARISON_FRAMES (90)
```

Antes de adoptarlo deben decidirse además: si aplicar el refinador también
con capturas menores que 640×360 (hoy se ampliarían), y el margen en CPU.
No se ejecutó la prueba de diez minutos en CPU, aplazada por el usuario: el
criterio de Fase 1 sigue pendiente. No se prueba vista previa nativa,
consumidor real ni desconexión física. **1.8 queda abierta** hasta la
evidencia visual y la decisión del usuario. No se adelantan otras fases.

### Adopción de 1.8 — Refinador automático (07-10-2026)

El usuario generó la comparación con `exports_refiner_comparison` y confirma
que **640×360 se ve mejor**. Su captura también muestra la escena muy oscura:
la silla y parte del fondo oscuro junto al pelo quedan como primer plano. No
se atribuye esa parte a la resolución; la inclusión de la silla puede ser
propia de RVM y la del fondo oscuro, de la poca luz. Se registra como 1.9.

Decisiones del usuario: refinador predeterminado con CUDA; CPU conserva
256×144 por el margen medido (p95 32,7 de 33,3 ms); capturas menores que
640×360 usan 256×144 porque ampliarlas no añade detalle. Pregunta si puede
elegirse la mejor configuración disponible: `RvmInputPolicy::Automatic`
resuelve la entrada con el backend real (`LoadedModel::uses_cuda`, no el
solicitado) y el tamaño de captura, al iniciar y en cada cambio de modelo en
vivo; si cambia, recrea el preprocesador. Estados e historial ya se
reiniciaban con el modelo nuevo y el compositor se adapta al tamaño de la
máscara. `start_engine` usa `Automatic`; `RvmInputPolicy::Fixed` queda para
pruebas. En el soak, `MASKI_SOAK_REFINER=1/0` fija la entrada, su ausencia
usa la política automática y `MASKI_SOAK_SWAP_BACKEND=cpu|cuda` cambia de
backend en vivo. No se añade un selector manual en la interfaz.

Pasan formato Rust, clippy estricto y `cargo test --workspace`: **51
aprobadas y seis ignoradas**. Una prueba nueva cubre la política (CUDA y CPU,
1280×720, 640×360, 640×480, capturas menores y entradas fijas); el ciclo
recurrente comprueba además el backend real. Las pruebas release FP32/CUDA y
FP16/CUDA pasan explícitamente.

Cinco soaks release de 40 s con la política automática, mismas condiciones
que la evaluación anterior, comprobando antes de cada una Maski cerrado y
nodos libres. Las cinco pasan con 30/30,0/30 FPS y la entrada esperada:

| Muestra | Entrada final | Máscaras/s | Inferencia p50/p95 ms | Posproceso p50/p95 ms | RSS a 32 / 40 s, KiB |
| --- | --- | --- | --- | --- | --- |
| FP32/CUDA | 640×360 | 30,0 | 6,6 / 15,4 | 1,5 / 2,0 | 1 183 316 / 1 183 320 |
| FP16/CUDA | 640×360 | 30,1 | 11,2 / 15,2 | 1,3 / 1,6 | 1 585 004 / 1 585 012 |
| FP32/CPU | 256×144 | 30,0 | 21,7 / 26,7 | 0,3 / 0,4 | 185 848 / 185 864 |
| FP32 CUDA → CPU | 256×144 | 30,0 | 22,0 / 25,7 | 0,3 / 0,3 | 1 226 428 / 1 226 436 |
| FP32 CPU → FP16 CUDA | 640×360 | 30,1 | 11,0 / 14,4 | 1,3 / 1,6 | 1 609 780 / 1 609 784 |

La inferencia FP16/CUDA refinada (11,0–11,2 ms p50) supera aquí a la de
FP32/CUDA y a la muestra anterior con entrada fija (9,9 ms); incluye convertir
a `f16` en CPU una fuente de 640×360 y la carga de la GPU por el escritorio.
Cabe con margen en el frame; no se optimiza en este punto. Los cambios de
backend conservan el RSS del modelo anterior durante la transición, como en
1.6–1.7. Las latencias son ventanas finales de 300 muestras; no se prueba
vista previa nativa, consumidor real ni desconexión física.

**1.8 completada.** La prueba de diez minutos en CPU sigue aplazada y el
criterio de Fase 1, pendiente. El siguiente trabajo propuesto es 1.9.

### Selector de calidad del recorte (07-10-2026)

El usuario autoriza un selector manual en la pestaña Recorte. «Calidad del
recorte» ofrece **Automática** (predeterminada), **Rendimiento · 256×144** y
**Detalle · 640×360**, con una ayuda que explica cada opción y avisa que
Detalle puede no alcanzar 30 máscaras por segundo en CPU. Se guarda en el
perfil como `segmentationQuality` (`auto`, `performance`, `detail`); los
perfiles y peticiones anteriores reciben `auto`, y un valor desconocido se
normaliza a `auto` en el frontend y se rechaza en Rust.

La calidad viaja con `set_processing_options` como el resto de ajustes y se
aplica en vivo: `NativeEffectSettings::rvm_input` contiene la política y el
hilo de inferencia la resuelve en cada frame con el backend real. Si la
entrada cambia, por calidad o por backend, recrea el preprocesador, reinicia
estados recurrentes, historial temporal y métricas del modelo, y el
compositor se adapta al nuevo tamaño de máscara. `PipelineConfig` ya no
recibe la entrada. Detalle se respeta también en CPU o con capturas menores
(se amplían), por ser una elección explícita.

Pasan `npm run check`, `npm run build`, las **siete pruebas Chromium** (la
de coherencia elige Detalle y comprueba ayuda, perfil guardado, opciones
aplicadas e inicio), formato Rust, clippy estricto y `cargo test --workspace`
(**53 aprobadas y seis ignoradas**: correspondencia calidad → política,
nombres serializados y compatibilidad con perfiles y peticiones anteriores).
Las pruebas Chromium usan IPC simulado; no acreditan WebKitGTK.

Dos soaks release de 40 s cambian la calidad en vivo a los 2 s junto con el
cambio al mismo modelo (`MASKI_SOAK_SWAP_REFINER=0|1`), en las mismas
condiciones de captura y efectos y con nodos libres antes y después:

| Cambio | Entrada final | FPS | Máscaras/s | Inferencia p50/p95 ms | Posproceso p50/p95 ms |
| --- | --- | --- | --- | --- | --- |
| FP32/CUDA, Automática → Rendimiento | 256×144 | 30/30,0/30 | 29,9 | 9,4 / 12,0 | 0,2 / 0,3 |
| FP32/CPU, Automática → Detalle | 640×360 | 30/30,0/30 | 30,1 | 21,2 / 26,3 | 1,6 / 2,1 |

Detalle en CPU sostuvo esta muestra (suma p95 del hilo de inferencia
2,7 + 26,3 + 2,1 = 31,1 ms), pero el margen sigue siendo escaso y depende
del equipo; por eso Automática no lo elige en CPU. RSS final impreso
1 176 340 y 205 776 KiB. No se muestra en la interfaz qué resolución eligió
Automática; la ayuda describe la regla.

### Implementación de 1.9 — Brillo de la webcam (07-10-2026)

**Medición previa.** Con Fluidez (exposición 156, MJPG 1280×720/30) se midió
la luminancia de un frame de la LifeCam con cinco valores de `brightness`,
sin guardar imágenes y restaurando después el valor del usuario (140). Los
FPS no cambian en ningún caso:

| `brightness` | Media | p5 | p50 | p95 |
| --- | --- | --- | --- | --- |
| 30 | 66 | 26 | 54 | 155 |
| 80 | 99 | 47 | 83 | 214 |
| 140 | 155 | 86 | 143 | 253 |
| 200 | 211 | 142 | 218 | 253 |
| 255 | 246 | 218 | 253 | 253 |

En esta cámara el control actúa sobre todo como **desplazamiento**: los
negros (p5) suben casi tanto como la media, así que aclara pero resta
contraste y no añade información en las sombras. La LifeCam no expone
ganancia. En el momento de la medición la escena estaba bien iluminada (con
140 las luces ya saturan); no se pudo reproducir la escena oscura de la
captura del usuario.

**Diseño.** `CameraBrightness` (en `capture.rs`) abre su propio descriptor,
lee el valor original y el rango anunciado (mínimo, máximo y paso) y
restaura el original al soltarse. El modo manual traduce un porcentaje del
rango a un valor válido (`mínimo + n · paso`). El automático corrige una vez
por segundo hacia una luminancia de 118 (BT.601, 0–255), con zona muerta de
±12: cada paso corrige la mitad del error expresado en el rango del control,
con un máximo de un octavo del rango, y tras cada cambio descarta un segundo
de medidas porque la cámara tarda algunos frames en aplicarlo.

El hilo de inferencia mide, sólo en modo automático, la luminancia media de
la persona ponderada por el alfa sobre el frame reducido que vio el modelo
(tiene el tamaño de la máscara y no incluye el tono de Maski). Con menos de
un 2 % de persona mide el frame entero. El bucle principal promedia esas
medidas cada segundo. El control se abre al elegir Manual o Automático y
se suelta (restaurando el valor) al volver a Sin cambios, al desconectar la
webcam (se reabre al reconectar) y al detener. Si la cámara no lo admite o
falla un ajuste, se publica «Brillo de la webcam: …» y no se reintenta hasta
cambiar de modo o reconectar. No requiere reiniciar la captura: la LifeCam
aplica `brightness` durante el stream, a diferencia de la exposición.

**Interfaz.** La pestaña Cámara añade «Brillo de la webcam» (Sin cambios,
Manual, Automático) y, en Manual, «Nivel de brillo de la webcam» como
porcentaje del rango. Se guardan por perfil como `cameraBrightnessMode`
(`camera`, `manual`, `auto`) y `cameraBrightness` (50 % por defecto); los
perfiles anteriores quedan en Sin cambios. Los deslizadores de tono por
software pasan a llamarse «Brillo de imagen» y «Contraste de imagen», con una
nota de que no cambian el recorte; antes se llamaban «de cámara» y podían
confundirse con el control de la webcam.

**Validación.** Pasan `npm run check`, `npm run build`, las siete pruebas
Chromium (la de coherencia recorre Sin cambios, Manual con nivel 70 y
Automático, y comprueba perfil y opciones), formato Rust, clippy estricto y
`cargo test --workspace`: **57 aprobadas y seis ignoradas**. Las pruebas
nuevas cubren porcentajes y pasos del rango, convergencia sin sobrepasar el
objetivo sobre el modelo medido de la LifeCam (≈0,93 de luminancia por
unidad), límites, medida ponderada y respaldo al frame completo, y la
compatibilidad de perfiles y peticiones anteriores.

Soaks release de 40 s, FP32/CUDA, mismas condiciones de captura y efectos
que 1.8, comprobando nodos libres y Maski cerrado antes y después. El soak
admite `MASKI_SOAK_BRIGHTNESS=auto|0..100`, muestrea cada 5 s con brillo de
webcam y exige que el valor original se restaure al detener:

| Modo | FPS | Máscaras/s | Brillo (valor original 140) | Luminancia de la persona | Restaurado |
| --- | --- | --- | --- | --- | --- |
| Automático | 30/30,0/30 | 30,0 | 115 → 102 → 108 → 99 → 92 | 105–139 | 140 |
| Manual 80 % | 30/30,0/30 | 30,0 | 210 estable | no se mide | 140 |
| Sin cambios | 30/30,0/30 | 30,0 | no se toca | no se mide | 140 |

En automático la escena, ya clara, se mantuvo alrededor del objetivo
(118 ± 12) con correcciones pequeñas; no se pudo separar si las variaciones
se deben a movimiento, a la máscara o al control, porque no se observó la
escena. La muestra Sin cambios dio composición p95 de 13,9 ms, mayor que en
otras muestras (3,9–7,6 ms); el código nuevo sólo compara el modo por frame,
pero esa variación no se investigó.

**Límites.** No hay evidencia de que el brillo mejore el recorte con poca
luz: en esta cámara el control desplaza más que amplifica. Debe comprobarlo
el usuario en su escena oscura con la vista previa de Maski, alternando Sin
cambios y Automático. `exports_refiner_comparison` abre la webcam por su
cuenta y no aplica este control. 1.9 queda abierta hasta esa revisión.

### Continuación de 1.9 — Límites de brillo y exposición automática (07-10-2026)

Se recuperan los cambios que quedaron sin commit al agotarse la sesión anterior.
El brillo automático se limita a ±25 % del rango alrededor del valor de fábrica,
ajustado a los pasos admitidos por el driver. Para la LifeCam (30–255, fábrica
133) queda en **77–189**. Manual conserva todo el rango. Si el valor previo
está fuera de esos límites, el automático lo devuelve al límite más cercano
con la primera medida válida, incluso dentro de la zona muerta. Se conserva
la restauración del valor que tenía el usuario antes de activar el control.

**Fluidez desactivada** pasa a elegir exposición automática de la webcam:
prioridad de apertura (3) si está disponible, o automático completo (0).
No se elige prioridad de obturador, que mantiene fijo el tiempo de exposición.
El guardia conserva el modo y el tiempo originales para restaurarlos al
detener o al activar Fluidez; las cámaras que no lo admiten muestran el error.
La ayuda de Cámara explica que permitir más exposición puede reducir los FPS.

En la revisión de esta continuación se corrige el cambio en vivo de Fluidez
a exposición automática: soltar el guardia manual ya restaura el modo
automático, por lo que el siguiente guardia podía considerar que nada había
cambiado y omitir el reinicio del stream. Ahora también se reinicia sólo la
captura al soltar Fluidez; inferencia y salida siguen abiertas.

El soak incorpora `MASKI_SOAK_TOGGLE_FLUIDITY=1` para alternar cada diez
segundos y comprobar el modo real por ioctl. Registra exposición junto a
brillo y luminancia y comprueba al detener la restauración del brillo y del
modo. `MASKI_SOAK_MIN_FPS` permite una cadencia menor para revisar exposición
automática con poca luz; esas muestras no acreditan el criterio de 30 FPS.

**Validación automática.** Pasan TypeScript, ESLint, build, las siete pruebas
Chromium, `cargo fmt --all -- --check`, clippy estricto y `cargo test --workspace`:
**60 aprobadas y siete ignoradas**. Las pruebas cubren selección de modo,
límites de brillo, valores heredados fuera de rango y zona muerta.

**Hardware.** Pasa la prueba aislada de exposición, que fuerza además manual
→ automático → manual aunque la webcam ya estuviera en automático antes de
probar, y comprueba la restauración del tiempo y del modo originales.
Se ejecutan muestras release consecutivas con LifeCam libre, MJPG 1280×720/30,
RVM MobileNetV3 FP32/CUDA, entrada automática 640×360 y brillo automático.
Antes y después de cada muestra se comprueban Maski cerrado y ambos nodos
libres. Estado inicial restaurado: brillo **189**, exposición **3**, tiempo
absoluto **156**.

| Fluidez | Duración | FPS min/prom/max | Máscaras/s | Brillo muestreado | Luminancia muestreada | RSS final − primera muestra |
| --- | --- | --- | --- | --- | --- | --- |
| No | 40 s | 7 / 7,3 / 8 | 7,5 | 137 → 130 → 123 → 115 → 132 | 114–138 | +28 KiB |
| Sí | 40 s | 30 / 30,0 / 30 | 30,0 | 189 estable | 24–44 | −2536 KiB |

Sin Fluidez se observa modo 3 y captura p50/p95 **132 / 136 ms**; con
Fluidez, modo 1 y **32 / 36 ms**. En esta muestra el brillo limitado llega al
techo con exposición corta y no alcanza la luminancia objetivo. Las medidas
dependen de la escena y de la máscara; no hubo revisión visual ni control de
iluminación entre muestras. No demuestran por sí solas un recorte mejor.

Comandos de repetición, con la webcam y la salida libres:

```bash
cargo test --release -p maski-app applies_and_restores_automatic_exposure -- --ignored --nocapture
MASKI_SOAK_SECONDS=40 MASKI_SOAK_BRIGHTNESS=auto MASKI_SOAK_MIN_FPS=5 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
MASKI_SOAK_SECONDS=40 MASKI_SOAK_BRIGHTNESS=auto MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
MASKI_SOAK_SECONDS=90 MASKI_SOAK_BRIGHTNESS=auto MASKI_SOAK_PRIORITIZE_FPS=1 MASKI_SOAK_TOGGLE_FLUIDITY=1 MASKI_SOAK_MIN_FPS=5 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
```

**Memoria al cambiar en vivo.** Las primeras pruebas alternando Fluidez
confirmaron los modos y los FPS, pero fallaron el límite de crecimiento de
64 MiB: **+67664 KiB en 45 s** y **+175232 KiB en 90 s**. Cada reinicio
reservaba otros seis buffers RGBA y se observaba un salto de aproximadamente
22 MiB en RSS. Los valores originales de la webcam sí se restauraron.

Se corrige conservando el `FramePool`: el hilo de captura lo devuelve al
terminar y el siguiente stream lo reutiliza, tanto para V4L2 como para el
respaldo FFmpeg. Los frames que todavía tiene otro hilo conservan su `Arc`;
el pool sólo escribe en slots exclusivos. No se añade un mutex por frame.
Una prueba con dos sesiones de captura y un lector de la sesión anterior
verifica contenido inmutable y las mismas direcciones de memoria al reciclar.
El selector del soak evita ordenar otro cambio justo al terminar la muestra.

Tras la corrección pasa la repetición de **90 s con ocho cambios en vivo**:
30 FPS en las muestras con Fluidez y 7–8 FPS con exposición automática,
brillo muestreado 129–189 y **RSS −584 KiB** entre primera y última muestra
(antes: +175232 KiB). El promedio mezclando ambos modos es 19,4 FPS y
17,4 máscaras/s; no es una medición de cadencia sostenida con Fluidez.
Al detener se restauran brillo 189, modo 3 y tiempo 156, y ambos nodos quedan
libres. No se observa el crecimiento por reinicio en esta muestra; no se
extrapola a una sesión larga ni a reconexiones físicas.

**Pendientes de cierre.** 1.9 conserva pendiente la comparación visual del
usuario con poca luz. El criterio de diez minutos a 30 FPS en CPU tampoco
se acredita con estas muestras breves en CUDA.

### Prueba de diez minutos en CPU (07-10-2026)

Sobre `fa6594a` (pipeline de `e3f54b8`), se ejecuta el comando solicitado sin
selectores adicionales ni compilaciones concurrentes durante la captura:

```bash
MASKI_SOAK_CPU=1 MASKI_SOAK_PRIORITIZE_FPS=1 cargo test --release -p maski-app sustains_processed_frames -- --ignored --nocapture
```

LifeCam HD-3000 `/dev/video0`, salida `/dev/video10`, MJPG 1280×720/30,
RVM MobileNetV3 FP32 **CPU**, calidad Automática resuelta a **256×144**,
Fluidez activada, brillo de webcam Sin cambios y efectos predeterminados
(desenfoque 48, sensibilidad 65, bordes 42, temporal 65, tono 100/100), sin
espejos, vista previa ni consumidor. La prueba cambia al mismo modelo a los
2 s. Se comprobaron Maski cerrado y nodos libres antes de iniciar; no se
interrumpió ninguna aplicación. No se observaron procesos FFmpeg durante
la captura directa.

**Pasa en 600,39 s**. Las veinte muestras (32 s a 600 s) publican
**30/30,0/30 FPS** y el contador de inferencia registra **30,0 máscaras/s**
entre primera y última muestra. RSS impreso inicial/final:
**188 880 → 99 320 KiB**; rango **99 320–188 896 KiB**, delta usado por
la prueba **−89 496 KiB**. No se atribuye la caída al cambio de comandos:
la medición precede esa implementación y no identifica su causa.

| Etapa | p50 / p95 ms |
| --- | --- |
| Captura (intervalo) | 32,0 / 36,0 |
| Decodificación | 4,4 / 6,6 |
| Preproceso | 0,7 / 1,1 |
| Inferencia | 20,2 / 24,7 |
| Posproceso | 0,3 / 0,4 |
| Composición | 5,4 / 7,1 |
| Conversión | 0,6 / 0,8 |
| Escritura | 0,2 / 0,3 |

Son ventanas móviles finales de 300 muestras, no percentiles de toda la
sesión ni una medición de latencia total. Los FPS son consultas periódicas
al contador de salida, no un historial de cada segundo. No se midió VRAM,
frames descartados ni consumidor real; el modelo usa CPU.

La prueba y la consulta independiente posterior confirman restauración:
**brightness 189 → 189**, **auto_exposure 3 → 3** y
**exposure_time_absolute 156 → 156**. Maski sigue cerrado y ambos nodos
libres al terminar. Registro íntegro en
[`validation/2026-10-07-cpu-soak.txt`](validation/2026-10-07-cpu-soak.txt).

El criterio de diez minutos en CPU queda acreditado en este equipo.
**Fase 1 sigue abierta por 1.9**: se proporciona la guía de comparación
visual en `TEST_PLAN.md` y se solicita la revisión del usuario; no se registra
aprobación sin su confirmación.

## Fase 2 — Interfaz compacta sin scroll

Antes de esta fase la ventana exigía `minHeight: 1000` y toda la página hacía
scroll vertical; en 1280×1000 las miniaturas de fondo ya quedaban cortadas.

Distribución implementada (Fluidez está en la pestaña Cámara):

```text
┌ Maski · [Perfil ▾] [+][🗑]                          [↻] [_ □ ✕] ┐  barra 48 px
├───────────────────────────────────────────┬─────────────────────┤
│                                           │ [Fondo][Recorte][Cámara]
│              Vista previa 16:9            │  contenido de la    │
│          (ocupa el alto disponible)       │  pestaña activa     │
│                                           │  (scroll interno    │
├───────────────────────────────────────────┤   sólo si falta)    │
│ Cámara ▾ · 1280×720 ▾ · 30 ▾ · Espejo  [▶ Iniciar]             │
├───────────────────────────────────────────┴─────────────────────┤
│ ● CUDA ● loopback ● modelo ● webcam ● consumidor · 30 FPS · p50 │  estado 28 px
└─────────────────────────────────────────────────────────────────┘
```

- [x] Layout en grid `auto 1fr auto` con `min-height: 0`; `.app-shell` sin
  `overflow-y: auto`. La ventana nunca hace scroll: sólo el panel lateral.
- [x] Panel lateral con pestañas: **Fondo** (modos, color, blur, biblioteca),
  **Recorte** (modelo, sensibilidad, bordes, temporal), **Cámara** (brillo,
  contraste).
- [x] Perfil en la barra superior; título grande reemplazado por el logotipo.
- [x] Vista previa que se adapta al alto (`object-fit: contain`), sin silueta de
  275×410 fija.
- [x] Biblioteca de fondos en 3 columnas con scroll propio y scrollbar fina.
- [x] `tauri.conf.json`: 1280×800 por defecto, mínimo 960×640.
- [x] Mostrar "Sin modelo cargado" en lugar de `NoopSegmenter`.
- [x] Separar `App.tsx` (992 líneas en `e45cf4d`, ~40 `useState`) en `useEngine`,
  `useProfiles`, `useBackgrounds` y un componente por pestaña; un único
  constructor de `ProcessingOptions` (antes repetido al aplicar efectos,
  guardar perfiles e iniciar).
- [x] ESLint con `react-hooks`: reglas de hooks y dependencias como errores.

Criterio: sin scroll de ventana en 1280×720 y 1366×768; en 960×640 sólo hace
scroll el panel lateral.

### Resultados de la Fase 2 (07-10-2026)

Medición antes/después sobre `e45cf4d`, con el mismo Chromium local, build de
producción (`vite preview`), vista inicial sin Tauri, sin cámara ni biblioteca
cargada y 800 ms de espera. El scroll sobrante es
`.app-shell.scrollHeight - .app-shell.clientHeight`, en píxeles CSS:

| Ventana | Scroll antes | Scroll después | Alto de vista previa antes/después |
| --- | --- | --- | --- |
| 1280×720 | 355 px | **0 px** | 485 / 439 px |
| 1366×768 | 305 px | **0 px** | 531 / 487 px |
| 960×640 | 537 px | **0 px** | 330 / 359 px |

Antes la vista previa formaba parte del contenido desplazable. Ahora el botón
de inicio/detención, los controles de captura y el estado permanecen visibles.
El perfil está en la cabecera; Fondo / Recorte / Cámara usan un panel lateral
con scroll interno. La biblioteca tiene tres columnas, scroll propio y barra
fina. La ventana abre en 1280×800 y permite reducirse hasta 960×640.
Las latencias p50/p95 de todas las etapas y el comando de preparación de
loopback se consultan desde el desplegable del pie; el resumen muestra los FPS
y el p50 de inferencia.

`App.tsx` pasa de **992 a 76 líneas**. `useEngine`, `useProfiles` y
`useBackgrounds` encapsulan IPC, eventos, preferencias y biblioteca. Las tres
pestañas tienen componentes propios. `createProcessingOptions` es el único
constructor: sus valores alimentan los efectos en vivo, el perfil y el inicio.
El guardado automático consulta el catálogo actual sin volver a guardar por
recibir el resultado de su propia escritura. La aplicación muestra los errores
de efectos también desde las otras pestañas y usa «Sin modelo cargado» en
lugar del nombre interno `NoopSegmenter`.

Validación: TypeScript, build, ESLint (`rules-of-hooks` y `exhaustive-deps`),
`cargo fmt`, clippy estricto y **33 pruebas Rust** pasan; tres pruebas de
hardware siguen ignoradas. **Cinco pruebas Playwright** pasan y se ejecutan en
CI: las tres dimensiones con 30 fondos y motor activo simulado, navegación
por teclado y vista sin Tauri, y coherencia entre efectos, guardado e inicio,
seguida de recepción de vista previa y detención. Comprueban que el botón y el
pie están dentro de la ventana, además de que no hay scroll horizontal ni
vertical externo. Los controles deslizantes tienen etiquetas accesibles
explícitas. Las pruebas de IPC usan datos simulados; esta fase no añade una
medición de rendimiento del pipeline ni una validación visual en WebKitGTK.

ESLint usa el parser de Babel para sintaxis TS/TSX y deja los tipos a `tsc`:
la versión publicada de `typescript-eslint` exige TypeScript < 6.1 y el proyecto
usa 7.0.2. ESLint queda en 9.39.5, compatible con ese parser, sin forzar peers.
FFmpeg conserva su requisito de inicio; hacerlo opcional sigue pendiente de
decisión. El próximo punto del pipeline es 1.4; la medición de 10 minutos en
CPU sigue pendiente.

### Revisión manual nativa y corrección de desarrollo (07-10-2026)

La revisión del usuario sobre `63c209a` detectó baja cadencia en Tauri nativo:
10 FPS en una captura de 640×480 y 2–3 FPS en 1280×720, con 20 FPS
solicitados, Fluidez activada y un fondo de imagen. El proceso abierto era
`target/debug/maski-app`. En la captura con las latencias desplegadas se usa
RVM MobileNetV3 FP16 con CUDA; brillo 80 % y contraste 95 % según las capturas
anteriores de la misma revisión. No se conoce la duración de estas muestras.

| Etapa | p50 ms antes de corregir desarrollo | p95 ms antes de corregir desarrollo |
| --- | --- | --- |
| Captura (intervalo) | 148,0 | 300,0 |
| Decodificación | 290,0 | 313,4 |
| Preproceso | 0,4 | 0,6 |
| Inferencia | 16,3 | 41,8 |
| Posproceso | 1,0 | 1,5 |
| Composición | 4,1 | 7,2 |
| Conversión | 67,4 | 78,6 |
| Escritura | 0,2 | 0,3 |

La configuración de desarrollo sólo optimizaba `maski-app`; `zune-jpeg`,
`zune-core`, `yuvutils-rs` e `image` se compilaban sin optimización. Se fija
`opt-level = 3` para esas cuatro dependencias en desarrollo, conservando los
controles de depuración. La decodificación lenta también puede producir
saltos entre timestamps de frames leídos; el intervalo de captura observado
no demuestra por sí solo un fallo de Fluidez.

Tras la corrección `0ed58f4`, el usuario confirma la recuperación de cadencia
con una nueva captura nativa: **30 FPS publicados**, 1280×720 y fondo de
imagen. El texto del formato en la vista previa indica ahora 30 FPS
solicitados. La muestra anterior solicitaba 20 FPS; las otras pestañas no
están abiertas en la captura posterior para confirmar todos sus ajustes.
Son observaciones manuales antes/después, no una comparación controlada con
idénticas condiciones ni una prueba de cadencia sostenida.

| Etapa | p50 ms después de corregir desarrollo | p95 ms después de corregir desarrollo |
| --- | --- | --- |
| Captura (intervalo) | 32,0 | 36,0 |
| Decodificación | 3,8 | 4,6 |
| Preproceso | 0,1 | 0,3 |
| Inferencia | 8,6 | 12,0 |
| Posproceso | 1,1 | 1,5 |
| Composición | 3,9 | 6,4 |
| Conversión | 0,6 | 1,1 |
| Escritura | 0,2 | 0,4 |

| Observación manual | Condiciones visibles | FPS publicados |
| --- | --- | --- |
| Antes (`63c209a`) | Debug, 1280×720, 20 FPS solicitados, imagen; Fluidez y RVM FP16/CUDA visibles en las capturas previas | 2–3 |
| Después (`0ed58f4`) | Desarrollo recompilado, 1280×720, 30 FPS solicitados, imagen | 30 |

No se comparan estas muestras con las mediciones release de la fase 1.3. No
se han repetido pruebas automáticas ni de hardware en esta revisión. La
recompilación y la recuperación de FPS tienen confirmación manual del
usuario; la revisión visual nativa completa (las tres dimensiones, perfiles,
persistencia y salida con consumidor real) sigue pendiente. En la última
captura se indica «Sin consumidor». El punto 1.4, la prueba de 10 minutos en
CPU y la decisión sobre FFmpeg continúan pendientes.

### Diálogo de creación de perfiles (revisión manual, 07-10-2026)

El usuario detectó que «Crear perfil» abría el `window.prompt` de WebKitGTK:
un cuadro estrecho con título `JavaScript - http://127.0.0.1:1420/` y botones
en inglés, ajeno al estilo de Maski. Se reemplaza por `CreateProfileDialog`,
un `<dialog>` modal con el tema de la aplicación, campo etiquetado y botones
«Cancelar» / «Crear perfil». Se monta fuera de la cabecera para no heredar la
región de arrastre. El nombre inicial se selecciona al abrir; el diálogo
gestiona Enter, Escape y la devolución del foco al control de origen.

`useProfiles.createProfile` recibe el nombre y comunica el resultado de
guardado. El diálogo permanece abierto ante errores, muestra la causa y
bloquea sus controles durante el guardado. Abrir o cancelar no crea un perfil;
se mantiene el guardado de la configuración actual para la cámara seleccionada.

La captura aportada acredita el problema anterior. Tras la corrección, el
usuario da conformidad general a la revisión manual («las pruebas las veo
bien») y solicita un prompt para continuar las mejoras. Se registra esa
conformidad, sin atribuir comprobaciones individuales de teclado, las tres
dimensiones, persistencia o consumidor que no se detallaron. Las
comprobaciones TypeScript/ESLint y build posteriores a `dad3eb2` siguen
pendientes. No se ejecutan pruebas nuevas en esta sesión ni se avanza al
punto 1.4; éste será el siguiente trabajo al retomar.

En la continuación se completan los pendientes de `dad3eb2`: TypeScript,
ESLint y build pasan. Se incorporan dos pruebas de navegador del diálogo
(selección, cancelación, foco, Enter y error de guardado); las siete pruebas
Playwright pasan con Chromium local e IPC simulado. Este resultado se añade
a la conformidad general del usuario, sin atribuir nuevas comprobaciones
manuales ni persistencia real.

## Fase 3 — Estabilidad y respuesta

- [x] Comandos `async` + `spawn_blocking`: `start_engine`, `stop_engine`,
  `select_model`, `list_background_images`, `get_system_status`. Trabajo
  bloqueante fuera de la WebView y ciclo de vida serializado con la bandeja.
- [x] Leer el stderr de los FFmpeg que queden (respaldo) en un buffer circular y
  mostrar el último error en la UI.
- [x] Cachear `cuda_available()` en un `OnceLock` (≈5 llamadas por inicio).
- [x] Reemplazar el sondeo de cámaras cada 5 s por
  `VIDIOC_QUERYCAP` con `v4l` y avisos de inotify sobre `/dev`.
- [x] Descarga de modelos con progreso (evento Tauri) en lugar de `curl`
  bloqueante.
- [x] Diagnóstico exportable: sistema, métricas por etapa y últimos errores.

### Comandos asíncronos y ciclo de vida (07-10-2026)

Se revisan bloqueos, callbacks del pipeline y operaciones de bandeja antes de
migrar los cinco comandos. Los workers conservan `AppHandle` y obtienen
`AppState` dentro de `spawn_blocking`; no cruzan préstamos de `State` ni
mutex guards por `await`. Los errores de ejecución se devuelven por IPC.

`engine_operation` serializa inicio, detención y carga/intercambio de modelo,
incluida la bandeja. ONNX y los joins sólo retienen ese bloqueo de operación:
el handle anterior se extrae en una sentencia separada para liberar el mutex
del pipeline antes de esperar. Estado, consulta y ajustes quedan disponibles.
Se valida la cámara y el modelo antes de retirar una sesión previa; al
retirarla se usa Stopping para evitar un falso error de parada inesperada.
La bandeja decide activar/desactivar dentro del bloqueo y publica errores
antes de liberarlo; así no aplica una decisión o un Error tardíos.

La interfaz bloquea solicitudes de motor/modelo durante las transiciones y
permite navegar entre pestañas. Una prueba Rust invoca la selección real de
un modelo inválido mientras otra operación retiene el bloqueo: comprueba
espera, acceso simultáneo al estado/pipeline/efectos y estado Idle intacto.
La prueba Chromium retrasa inicio y detención, verifica navegación y
controles deshabilitados y exige exactamente una petición de cada tipo.

Pasan formato Rust, clippy estricto, compilación del workspace, **61 pruebas
Rust** (siete de hardware ignoradas), TypeScript/ESLint, build y **ocho
pruebas Chromium**. La primera ejecución con ocho procesos de navegador,
solapada con compilación Rust, tuvo cuatro timeouts en pruebas anteriores;
la nueva pasó. La repetición con `npm run test:ui -- --workers=2` pasa las
ocho en 7,8 s. No se atribuyen los timeouts a una regresión corregida.
No se mide aún la respuesta de WebKitGTK con ONNX real ni los 20 ciclos
ventana/bandeja de `TEST_PLAN.md`; la evidencia de interfaz usa IPC simulado.
No se marca la fase completa.

### Errores, dispositivos, descargas y diagnóstico (07-10-2026)

- El respaldo FFmpeg drena stderr en un hilo propio y retiene **8 KiB** en
  un buffer circular. Al desconectar o fallar se mata/recolecta el proceso,
  se une el lector y se publica el detalle. Un fallo anterior al primer frame
  vuelve como error de inicio, sin esperar el timeout genérico. El pool RGBA
  sigue reciclándose; la ruta directa no crea ese lector.
- `cuda_available` conserva el resultado de `nvidia-smi`/`ldconfig` en un
  `OnceLock` por proceso. ONNX sigue comprobando su backend real y conserva
  el respaldo CPU; los cambios de instalación requieren reiniciar Maski.
- Las capacidades de captura proceden de `Device::query_caps` (`device_caps`):
  captura simple o multiplanar, excluyendo metadatos/salida. No se lanza
  `udevadm`. Un monitor inotify de `/dev` agrupa avisos de videoN y permisos
  durante 300 ms; el frontend recibe el catálogo por evento y deja de
  enumerarlo cada cinco segundos. La consulta manual es asíncrona. La
  enumeración de formatos aún usa `v4l2-ctl`; no se afirma haber eliminado
  todos los subprocessos. El monitor se cierra al salir; su fallo se registra
  y conserva la actualización manual.
- La descarga reemplaza `curl` por HTTP nativo con `ureq` en un worker,
  HTTPS y timeouts. Usa chunks de **64 KiB**, SHA-256 incremental, el tamaño
  del registro como límite y `.part`, que se elimina ante errores. Publica
  bytes/total y etapas de descarga/verificación; la interfaz muestra progreso.
  Un bloqueo independiente impide dos descargas sobre el mismo temporal;
  la red no retiene el ciclo de vida y sólo la activación lo serializa.
  Después se consulta el estado real para intercambiar el modelo si el
  motor está activo, evitando usar el estado capturado antes de descargar.
- El historial retiene **32 errores**, hasta **2048 caracteres** finales cada
  uno, agrupando duplicados consecutivos. El desplegable muestra el último
  al abrir. «Exportar diagnóstico» guarda JSON en **Descargas**, desde Rust,
  con versión, arquitectura/kernel, sistema, estado, métricas por etapa y
  errores; muestra la ruta y no sobrescribe otros informes. La vista de
  navegador conserva su descarga local sin Tauri.

Pruebas nuevas: stderr de 1 MiB drenado sin bloquear el proceso, cola acotada,
UTF-8 inválido, recolección del hijo/lector, historial y mensajes acotados,
inotify sobre un directorio temporal (ignora otros nombres), exportación sin
sobrescritura, streaming/tamaño/hash/progreso y errores de lectura/licencia.
Chromium verifica cambios por evento, último error/exportación y progreso con
navegación. Pasan formato, clippy estricto, compilación del workspace y
**68 pruebas Rust** (siete ignoradas), TypeScript/ESLint y **11 Chromium**
con dos procesos. No se descargan pesos reales ni se fuerzan fallos de una
webcam para verificar el respaldo. Siguen pendientes la descarga remota y
reconexión física en Tauri nativo, la respuesta con ONNX real y los 20 ciclos
ventana/bandeja; se detallan en `TEST_PLAN.md`. Los puntos están implementados,
pero **no se declara Fase 3 completa** sin esas comprobaciones manuales.

### Validación nativa en WebKitGTK (08-10-2026)

`scripts/native-validation/run.mjs` maneja el binario de producción
(`npx tauri build --no-bundle`) con `WebKitWebDriver` y
`TAURI_WEBVIEW_AUTOMATION=true`: IPC, eventos, CSP y WebKitGTK reales, con
`XDG_DATA_HOME`/`XDG_CONFIG_HOME`/`XDG_CACHE_HOME` y Descargas en
`/tmp/maski-native`, sin tocar perfiles, modelos ni la biblioteca personal.
La bandeja se acciona por StatusNotifierItem/dbusmenu (`Event clicked`), el
mismo evento que un clic en el menú de Plasma. Antes de cada escenario con
hardware se exige Maski cerrado y ambos nodos libres; siempre se detiene el
motor antes de cerrar. KDE con `GDK_BACKEND=x11`, LifeCam `/dev/video0`,
salida `/dev/video10`, perfil aislado RVM MobileNetV3 FP16/CUDA con Fluidez
desactivada (7–8 FPS con la luz de la sesión). Registro íntegro:
[`validation/2026-10-08-native-webkitgtk.txt`](validation/2026-10-08-native-webkitgtk.txt)
(**69/69** comprobaciones de producción y **5/5** de desarrollo).

| `TEST_PLAN` Fase 3 | Resultado nativo |
| --- | --- |
| 1. Respuesta con ONNX real | Inicio en 1,06 s navegando: pestañas p50 18 / máx. 190 ms, `get_engine_status` p50 2 / máx. 38 ms, un retraso máximo de temporizador de 189 ms. Tres clics → una sola petición `start_engine` (botón deshabilitado tras el primero). Cambio en vivo FP16→FP32→FP16 en 0,12 s con el selector bloqueado y una petición `select_model`. Detención en 0,31 s. Vista previa nativa dibujada (JPEG por evento). |
| 2. 20 ciclos ventana/bandeja | **0 fallos** alternando ventana→bandeja, bandeja→ventana, ventana→ventana, bandeja→bandeja y bandeja+ventana simultáneos. Muestreo cada 25 ms: nunca más de una apertura de `/dev/video10` (un pipeline); webcam con stream y guardias de controles. UI y bandeja coherentes, nodos libres tras cada parada. |
| 3. Error de inicio y recuperación | Con la webcam retenida por otro FFmpeg falla la apertura directa y el respaldo: «Device or resource busy» llega a la vista previa en 0,90 s, estado Idle sin transición atascada, sin hijos FFmpeg ni descriptores retenidos; controles restaurados. Al liberar la webcam vuelve a iniciar. |
| 4. Avisos de dispositivos | **Pendiente**: requiere desconectar/reconectar físicamente la webcam. |
| 5. Descarga remota | Proxy CONNECT local limitado a 2 MiB/s que corta la primera descarga desde GitHub a 4 MiB: progreso creciente (21 muestras, 25 %), error «La descarga se interrumpió: Peer disconnected», sin `.part` ni pesos; el segundo intento (65 muestras) verifica tamaño y SHA-256 y selecciona FP32. Navegación p95 87 ms; temporizador p95 8–9 ms. La etapa de verificación dura demasiado poco para verse. |
| 6. Exportar diagnóstico | Dos exportaciones desde el desplegable crean dos JSON distintos en Descargas con versión, kernel, sistema, motor y latencias por etapa; tras el error del punto 3, desplegable y JSON contienen el detalle de FFmpeg. |
| 7. Respaldo FFmpeg | Ruta de error validada con la webcam real (punto 3). **Pendiente** el respaldo con éxito: la LifeCam no lo necesita. |

**Corrección.** La UI mostraba «No se pudo descargar el modelo.» en vez del
motivo: los comandos rechazan con el texto de Rust (no un `Error`) y siete
manejadores (descarga, cambio de modelo, perfiles, cámaras y refresco) sólo
leían `Error.message`. `errorMessage` usa el texto recibido y conserva el
genérico como respaldo; una prueba Chromium lo cubre.

Los controles de la LifeCam estaban en brillo **171**, exposición **3** y
tiempo **156** antes de la primera prueba con motor de esta sesión (el
07-10 se registró 189 como brillo). Cada escenario los restaura a esos valores; no se
atribuye el cambio previo a estas pruebas. RSS del proceso CUDA tras cada
ciclo: 1,29 GiB en el primero, 1,54 GiB en el décimo y estable (±5 MiB) del
10 al 20; descriptores 86 → 94, estables desde el quinto ciclo.

**Fase 3 sigue abierta** por la reconexión física (punto 4) y el respaldo
FFmpeg con una cámara que lo necesite (punto 7).

## Fase 4 — Biblioteca de fondos

- [x] Cachear la imagen decodificada por `background_id` en `AppState`. Caché LRU
  acotada que conserva el mismo `Arc` durante los ajustes; el compositor
  reutiliza su imagen escalada.
- [x] Recorte proporcional tipo *cover*: recorte centrado sin deformar, con
  Lanczos3 SIMD F32 (`Compositor::background`).
- [x] Miniaturas PNG 320×180 generadas al importar, con migración diferida de
  fondos anteriores, servidas por protocolo de assets limitado a miniaturas.
- [x] Importación binaria por IPC (`tauri::ipc::Request` y `Uint8Array`),
  sin convertir los bytes a arrays JSON.
- [x] CSP de producción mínima y política separada para desarrollo/HMR.

### Caché decodificada y cover (07-10-2026)

`AppState::backgrounds` conserva hasta **16 imágenes / 128 MiB** en una LRU
por identificador. Los archivos importados se tratan como inmutables; eliminar
un id invalida su entrada. Los lectores activos conservan su `Arc`. Una
petición repetida presta el mismo objeto, por lo que el compositor reconoce
la fuente y evita repetir el escalado al mover sliders. El límite mide la
caché, no todo el RSS: lectores retenidos y scratch del escalador pueden
ocupar memoria adicional. Antes de decodificar se comprueban dimensiones
(máximo 8192 por eje y 128 MiB de RGBA) y se fijan límites del decoder.

Los efectos y la eliminación son ahora asíncronos con worker. La preparación
no retiene el RwLock de efectos; una revisión monotónica descarta resultados
y errores antiguos si terminó antes un ajuste posterior. La bandeja registra
su revisión por la misma ruta. La invalidación/eliminación se serializa con
la carga en el mutex de caché, fuera de la WebView.

El compositor usa `fit_into_destination` centrado, conservando Lanczos3 F32
y el filtrado de canales sin premultiplicar alfa. Se recorta el eje sobrante
antes de escalar; no se estira ni se añaden bandas. El primer uso de una imagen
nueva todavía prepara el fondo escalado en el compositor; no se afirma haber
eliminado ese coste ni todas las asignaciones.

Pasan formato, clippy estricto, compilación del workspace y **72 pruebas Rust**
(siete ignoradas). Las nuevas verifican caché sin tocar disco en ajustes
repetidos, invalidación con lectores activos, LRU, identificadores inválidos,
archivos corruptos/dimensiones excesivas, resultados tardíos y recorte de
ambos ejes. Se adapta la prueba del compositor de estiramiento a cover;
espejos y privacidad siguen pasando. No cambia el frontend ni se repite
Chromium. No se mide rendimiento con una biblioteca grande ni se acredita
una revisión nativa del encuadre. Miniaturas, IPC binario y CSP son el bloque
siguiente; **Fase 4 continúa abierta**.

### Miniaturas, importación binaria y CSP (07-10-2026)

La biblioteca conserva el original y genera un PNG **320×180** con el mismo
cover centrado Lanczos3 F32. El listado devuelve ruta de miniatura, id y nombre;
React usa `convertFileSrc` y carga diferida. No lee ni codifica el original en
base64 cuando ya existe la miniatura. Los fondos anteriores generan su
miniatura en el primer listado sin cambiar ids ni archivos de origen. Una
fuente inválida sin miniatura se omite y deja un error en diagnóstico.

Listado, importación y eliminación se serializan en un mutex independiente,
dentro de workers. Importar envía `Uint8Array` como cuerpo binario y el nombre
UTF-8 escapado en una cabecera. Se comprueban 1 byte–12 MiB, firma PNG/JPEG/WebP
y decodificación limitada antes de persistir. Los ids únicos y `create_new`
evitan sobrescribir otro fondo. La miniatura se publica por renombrado; un
fallo limpia el temporal y revierte el original recién importado. Eliminar
invalida la caché y retira la miniatura, sin modificar lectores activos.

El protocolo de assets sólo permite `$APPDATA/backgrounds/thumbnails/*`.
La CSP de producción permite scripts/estilos locales, IPC nativo, miniaturas
y las imágenes data/blob de vista previa; bloquea recursos remotos, objetos y
frames. No permite `unsafe-inline` ni `unsafe-eval` en producción. Desarrollo
añade únicamente lo necesario para Vite/HMR y sus estilos inyectados.

Pasan formato, clippy estricto, compilación del workspace, TypeScript/ESLint,
build frontend, **76 pruebas Rust** (siete de hardware ignoradas) y **13 pruebas
Chromium** con dos procesos. Las nuevas verifican originales intactos,
miniaturas/migración, ids únicos, eliminación, rechazo de corruptos y rollback;
el adaptador rechaza arrays JSON y acepta nombres UTF-8. Chromium comprueba
importación binaria, assets y errores, y aplica la CSP real al build de
producción: recursos locales y preview cargan sin infracciones; una imagen
remota queda bloqueada.

Esta evidencia no ejecuta IPC, protocolo de assets ni CSP en WebKitGTK nativo,
ni mide una biblioteca grande. La revisión nativa y del encuadre figura en
`TEST_PLAN.md`; **Fase 4 permanece abierta** hasta esas comprobaciones.

### Comprobación CPU tras Fases 3/4 (07-10-2026)

Con Maski cerrado y `/dev/video0` y `/dev/video10` libres, se repite la prueba
de pipeline con `MASKI_SOAK_SECONDS=40 MASKI_SOAK_CPU=1
MASKI_SOAK_PRIORITIZE_FPS=1`, una vez terminada la compilación. Pasa en
**40,31 s**: FP32 CPU, calidad Automática a 256×144, salida 1280×720/30,
**30/30,0/30 FPS**, **30,1 máscaras/s**, RSS muestreado a 32/40 s
**189012/189012 KiB** y variación informada **+64 KiB** respecto al inicio.
Latencias finales p50/p95 en ms: captura 32/36, decode 4,6/7,4,
preproceso 0,8/1,2, inferencia 21,3/25,5, postproceso 0,3/0,4,
composición 6/8, conversión 0,6/0,8 y escritura 0,3/0,3. Son ventanas
móviles por etapa, no la latencia total.

Se comprueban independientemente antes/después los controles: brillo
**189/189**, modo de exposición **3/3** y tiempo **156/156**; ambos nodos
quedan libres. Log: `docs/validation/2026-10-07-final-cpu-smoke.txt`.
Usa blur y no ejecuta la WebView ni selección de imágenes. Es una comprobación
breve de regresión del pipeline, no otra prueba de diez minutos ni aprobación
visual de 1.9. El soak CPU de 600 s anterior se conserva como evidencia de
Fase 1, sin atribuir sus mediciones a estos cambios posteriores.

### Validación nativa de biblioteca y CSP (08-10-2026)

Con el mismo arnés y una biblioteca aislada de **200 originales (289 MiB)**
generados con `scripts/native-validation/fixtures.py`: JPEG 3840×2160 y
1920×1080, PNG 2560×1440, WebP y tres patrones de *cover* (cuadrado
2000×2000, vertical 1000×4000 y panorámico 4000×1000 con bandas rojas en la
zona que debe recortarse y un círculo central). Antes de corregir:
[`validation/2026-10-08-native-library-before-fixes.txt`](validation/2026-10-08-native-library-before-fixes.txt).

| `TEST_PLAN` Fase 4 | Resultado nativo |
| --- | --- |
| 1. Biblioteca existente | 200/200 miniaturas en la primera apertura, ids y SHA-256 de originales intactos. Segunda apertura: ninguna miniatura reescrita (mtime) y listados p50 32 / máx. 82 ms. |
| 2. Importar y eliminar | PNG, JPEG y WebP con espacios y acentos por el `<input>` real (`Uint8Array`), 165–193 ms, original idéntico y miniatura de 320 px servida por `asset:`. PNG corrupto y PNG de 20,4 MiB rechazados sin archivos ni miniaturas parciales. Eliminar con el diálogo nativo borra original y miniatura y no reaparece al reiniciar. |
| 3. Cover y cambios | Miniaturas: bordes del color del campo y círculo de 90×90 px centrado en (160, 90) en los tres patrones. Salida capturada de `/dev/video10`: esquinas superiores del campo, sin bandas. Siete cambios cada 15 ms aplican el último; mover sliders conserva el fondo. |
| 4. Respuesta y RSS | Ver abajo. |
| 5. CSP y assets | Producción: script/estilos locales, IPC, preview, miniaturas y exportación sin infracciones; `asset:` rechaza originales fuera de `thumbnails` y archivos del sistema; imagen, `fetch` remoto y `eval` bloqueados y reportados. Desarrollo: ver corrección. |

**Primera apertura.** El refresco inicial esperaba en un `Promise.all` el
listado que migra miniaturas: con esta biblioteca, cámaras, formatos, modelos
y perfiles tardaban **13,6 s** (navegación disponible, pestañas p95 17 ms).
Ahora el listado corre en paralelo y sólo lo esperan la biblioteca y «Actualizar
todo»: controles de cámara listos en **0,3 s**, biblioteca en 13,7 s, pestañas
p95 19 ms y `get_engine_status` p95 4 ms durante la migración. La biblioteca
muestra «Cargando biblioteca y preparando miniaturas…» y no permite importar
hasta terminar; sin perfil se elige el primer fondo al recibir el listado.
Dos pruebas Chromium retienen el listado para cubrirlo.

**Nombres.** `safe_file_stem` sólo admitía ASCII: «fondo con espacios
ñandú.png» se mostraba «fondo con espacios  and ». Ahora conserva letras y
números Unicode y diacríticos combinantes NFD, hasta 80 caracteres y 160
bytes (el id y su `.png.tmp` caben en NAME_MAX). Los ids existentes no cambian.
Prueba Rust nueva; en nativo se muestran «ñandú», «café» y «árbol» y sus
miniaturas cargan por el protocolo de assets.

**CSP de desarrollo.** En escritorio Tauri sólo hace de proxy de Vite en
móvil; la WebView cargaba `http://127.0.0.1:1420` sin ninguna CSP (imagen
remota y `eval` permitidos). `vite.config.ts` envía ahora `devCsp` desde
`tauri.conf.json`: eval e imágenes remotas quedan bloqueados y reportados,
sin infracciones de Vite/HMR, y un cambio de `styles.css` se aplica y retira
en 50 ms sin recargar. Una respuesta HTML cacheada por WebKit antes del cambio
puede conservar la política anterior hasta vaciar su caché.

**RSS y respuesta con el motor activo** (CUDA FP16, Fluidez desactivada,
7–8 FPS). Recorrido de 60 cambios entre 60 fondos cada 250 ms: clic hasta
`aria-pressed` p50 47 / máx. 88 ms, temporizador p95 36 ms. RSS 1788 MiB
dos segundos después de iniciar, máximo 2208 MiB y 1991 MiB al final. Antes
de las correcciones, con el mismo pipeline, 240 cambios en 70 s se
estabilizan en 1973 MiB con picos de 2111–2182 MiB, sin crecimiento
sostenido; con `MALLOC_ARENA_MAX=2` el resultado es similar (máximo
2090 MiB). La base de ~1,75 GiB corresponde sobre todo al contexto y las
bibliotecas CUDA; el resto, a la LRU (≤ 128 MiB), decodificaciones 4K
transitorias y el scratch F32 del compositor, fuera del límite LRU. La
composición p95 de 104 ms refleja la preparación inicial de cada fondo 4K en
el hilo de composición, limitación ya documentada.

Pasan TypeScript/ESLint, build, **16 pruebas Chromium** con dos procesos,
formato, clippy estricto y **77 pruebas Rust** (siete de hardware ignoradas).
**Fase 4 queda completa**: los cinco puntos de su revisión nativa tienen
evidencia. Las comprobaciones de *cover* son numéricas sobre miniaturas y
fotogramas de salida, no una revisión visual del usuario.

## Fase 5 — Cámara virtual

- [x] Detectar la salida por nombre exacto `Maski Virtual Camera`; hoy cualquier
  loopback cuyo nombre contenga "loopback" puede elegirse como salida.
- [x] Verificar `exclusive_caps=1` y explicarlo en la UI si falta.
- [ ] Segunda salida opcional como nodo PipeWire (`pipewire` 0.10). Firefox ya
  consume cámaras PipeWire y Chrome lo integra vía WebRTC; Zoom, Discord y
  aplicaciones V4L2 siguen necesitando v4l2loopback, así que no lo reemplaza.
- [ ] Seguir la propuesta de un *virtual camera driver* en el kernel (discusión
  en LKML, 2026) como posible reemplazo futuro de v4l2loopback.
- [ ] Ejecutar la matriz de `TEST_PLAN.md`: Chrome, Firefox, Meet, Discord, Zoom
  y OBS (pendiente en el Hito 4). Chrome acreditado el 08-10-2026.

### Nombre exacto y exclusive_caps (08-10-2026)

`maski_virtual_camera` elige sólo el nodo `videoN` cuyo `name` en sysfs es
exactamente `Maski Virtual Camera` (el menor número si hubiera varios); los
scripts y la aplicación aceptan otra etiqueta con
`MASKI_VIRTUAL_CAMERA_LABEL`. Una salida con otra etiqueta que contenga
«maski» deja de usarse. `is_virtual` no cambia: sólo excluye esos nodos del
selector de cámaras.

`exclusive_caps` se comprueba por dispositivo con QUERYCAP y no con el array
del módulo, que no refleja dispositivos añadidos después. Con el valor 1,
v4l2loopback anuncia sólo salida sin productor y sólo captura mientras se
publica; anunciar ambas indica 0. La consulta abre el nodo en sólo escritura,
por lo que el detector de consumidores no la cuenta como lector. Un fallo
de la consulta se registra en diagnóstico y deja el estado desconocido.

`SystemStatus` añade `virtualCameraExclusiveCaps`. El pie muestra «Sin
loopback», «Sin cámara virtual» (módulo cargado sin la salida de Maski) o
«Sin exclusive_caps», y el desplegable explica el problema con el comando:
`load-virtual-camera.sh` o, si el módulo ya está cargado con otras opciones,
`--reload`. El error de inicio distingue ambos casos. El script ya no informa
de éxito si el módulo está cargado sin la salida de Maski: busca el
dispositivo por etiqueta, sólo descarga el módulo con `--reload` explícito
(elimina también otras cámaras de v4l2loopback) y avisa si faltan caps
exclusivas.

Pruebas: selección exacta sobre un sysfs simulado (etiquetas parecidas,
subdispositivos y orden numérico), decisión de caps exclusivas, prueba de
hardware ignorada contra `/dev/video10` y dos escenarios Chromium del pie.
En nativo, con el motor activo, 20 consultas de `get_system_status` informan
`/dev/video10` con `exclusive_caps` y el motor no detecta un consumidor falso;
el pie muestra «Loopback». Pasan formato, clippy estricto, **79 pruebas Rust**
(ocho ignoradas), TypeScript/ESLint y **17 Chromium**. Registro:
[`validation/2026-10-08-virtual-camera.txt`](validation/2026-10-08-virtual-camera.txt).
No se recargó el módulo con `exclusive_caps=0` ni sin la etiqueta de Maski
(requiere sudo y eliminaría las cámaras virtuales activas): esos casos se
cubren con pruebas unitarias, Chromium y la etiqueta alternativa del script.

**Matriz: Chrome (08-10-2026).** El escenario `browsers` abre Google Chrome
154 del sistema con un perfil temporal mientras Maski publica un fondo de
color. Chrome lista «Maski Virtual Camera» junto a la LifeCam (ocupada por
Maski), recibe 1280×720 con el color publicado en las esquinas y 7,8 FPS
(la cadencia que Maski publicaba con Fluidez desactivada y poca luz). En cinco
aperturas y cierres, Maski marca el consumidor 692 ms (p50; máx. 703 ms)
después de que el descriptor de Chrome aparezca en `/proc` y vuelve a «En
espera» 782 ms (p50; máx. 884 ms) después de cerrarlo, con sondeo de 500 ms y
dos observaciones. Controles restaurados y nodos libres. Registro:
[`validation/2026-10-08-chrome-webrtc.txt`](validation/2026-10-08-chrome-webrtc.txt).
Firefox, Meet, Discord, Zoom y OBS siguen pendientes de prueba manual.

## Fase 6 — Modelos

Revisión de alternativas a octubre de 2026:

| Modelo | Licencia | Tiempo real | Decisión |
| --- | --- | --- | --- |
| RVM MobileNetV3 (actual) | GPL-3.0 | Sí, con memoria temporal | Mantener por defecto |
| MediaPipe Selfie Segmentation | Apache-2.0 | Sí, 5–10 ms en CPU | Integrado y **retirado** (ver 6.3) |
| MediaPipe Selfie Multiclass (cabello, cara, cuerpo, ropa; 256×256, ~16 MB) | Apache-2.0 | Sí | **Evaluar** para mejorar cabello |
| MODNet | Revisar pesos | Sí | Evaluar sólo con licencia clara |
| MatAnyone 2 (CVPR 2026) | NTU S-Lab (restrictiva) | No: requiere máscara inicial, sólo PyTorch | Descartado; seguir |
| SAM2Matting / BiRefNet | Varias | No en webcam | Descartado para video en vivo |

- [x] Hacer que `RvmSegmenter` implemente `SegmentationEngine` de `maski-core`;
  hoy esa abstracción no se usa.
- [x] Describir entradas y salidas por familia en `models/registry.json`.
- [x] ~~Integrar MediaPipe Selfie (ONNX con procedencia verificada y SHA-256).~~
  Integrado en `63b8f73` y retirado a petición del usuario: no lo detectaba
  en la app (ver 6.3).

### 6.1 — RVM detrás de `SegmentationEngine` (08-10-2026)

El contrato anterior (`process(&Frame, ProcessingOptions) -> Mask`) obligaba
a copiar el frame y a repetir umbral y bordes en cada modelo. Se sustituye
por `configure` / `segment` / `reset` (ver `ARCHITECTURE.md`): el pipeline
reduce el frame al tamaño que pide el motor y aplica el mismo posproceso a
cualquier familia. `SegmentationQuality` pasa a `maski-core` con el mismo
formato de perfil; la política de entrada RVM (Automática → refinador sólo
con CUDA real y capturas ≥ 640×360) se resuelve dentro de `RvmSegmenter`,
que reinicia sus estados recurrentes al cambiar de entrada. `LoadedModel`
guarda un `Box<dyn SegmentationEngine>`; se eliminan `Frame` y
`ProcessingOptions`, sin uso.

Pasan formato, clippy estricto y **80 pruebas Rust** (ocho ignoradas), más
las dos ignoradas de ciclo recurrente FP32/FP16 con CUDA. Soak de 40 s
consecutivo antes (`28123c6`) y después, mismas condiciones:

| Pasada | FPS min/prom/max | Máscaras/s | Entrada final | Inferencia p50/p95 ms | RSS |
| --- | --- | --- | --- | --- | --- |
| FP32 CPU antes | 30/30,0/30 | 30,0 | 256 | 21,2 / 28,2 | +68 KiB |
| FP32 CPU después | 30/30,0/30 | 30,0 | 256 | 20,5 / 27,3 | +68 KiB |
| FP16 CUDA antes | 30/30,0/30 | 30,0 | 640 | 8,7 / 12,2 | +64 KiB |
| FP16 CUDA después | 30/30,0/30 | 30,1 | 640 | 7,4 / 11,4 | +76 KiB |

Las diferencias están dentro de la variación entre muestras; no se atribuye
una mejora a la refactorización. Controles 171/3/156 restaurados y nodos
libres. Registro:
[`validation/2026-10-08-segmentation-engine.txt`](validation/2026-10-08-segmentation-engine.txt).

### 6.2 — Contrato por familia en el registro (08-10-2026)

`registry.json` pasa de un array a `{ families, models }`. La familia `rvm`
declara `src` (RGB NCHW 0..1, tamaño variable), `downsample_ratio`, los pares
recurrentes `r1i→r1o … r4i→r4o`, el alfa `pha` y `fgr` como salida ignorada,
comprobados con ONNX Runtime sobre los pesos FP32 y FP16. Rust sólo lee lo
que valida (nombres, NCHW, RGB, rangos 0..1 y tamaño fijo opcional); tipos,
formas y descripciones documentan. Al cargar, la sesión debe declarar
exactamente esas entradas y salidas, también tras el respaldo CPU.
`manage-models.sh` y el arnés nativo leen `.models[]`. Detalle en
`docs/MODELS.md`.

Pruebas nuevas: todas las familias son admitidas y cada modelo tiene la
suya; una sesión con nombres de otra familia o salidas incompletas se
rechaza. Pasan la carga real de RVM FP32 en CPU y las dos ignoradas FP32/FP16
con CUDA, formato, clippy estricto y **82 pruebas Rust** (ocho ignoradas);
`manage-models.sh list` y `verify` funcionan con el nuevo formato.

### 6.3 — MediaPipe Selfie, integrado y retirado (08-10-2026)

`63b8f73` añadió la exportación ONNX de Qualcomm AI Hub v0.64.0
(Apache-2.0) con un `FrameSegmenter` genérico en CPU, descarga de ZIP
verificada por SHA-256 y calidad fija a 256×256. En la app nativa, con el
perfil «Reunión» (fondo de imagen, sensibilidad, bordes y suavizado temporal
al 100 %, espejo y brillo de webcam automático), el motor publicaba 29 FPS
con inferencia p50 3,9 ms pero sólo el fondo: el usuario no aparecía.

No se reprodujo fuera de la app: el modelo detecta a la persona en un frame
de la misma webcam (Python y la ruta Rust de Maski, también con los ajustes
de ese perfil) y el pipeline real con cambio en vivo RVM → MediaPipe y
efectos predeterminados publica a la persona a 30 FPS (inferencia p50
4,2 ms). La causa queda sin identificar. A petición del usuario se revierte
el commit completo (registro, motor, extracción ZIP y dependencia `zip`,
script y escenario del arnés). Se conserva lo genérico de la interfaz:
elegir en Recorte un modelo sin descargar pide su licencia y lo descarga.
Un `model.json` que apunte a un modelo retirado del registro deja de
considerarse activo y la interfaz elige otro disponible.

### 6.4 — MediaPipe de vuelta y Longpipe (22-12-2026)

A petición del usuario se ofrecen los dos. Tras probar Longpipe con su webcam
pidió dejarlo por defecto; se eligió Large por la comparación de calidad y
consumo. RVM y MediaPipe quedan como opciones. Comparación y límites en
`MODELS.md`. Falta probarlos con la webcam y CUDA, en especial MediaPipe con el
perfil que falló en 6.3.

Fuentes: [MediaPipe Selfie (Qualcomm AI Hub)](https://huggingface.co/qualcomm/MediaPipe-Selfie-Segmentation),
[rendimiento MediaPipe](https://www.forasoft.com/learn/ai-for-video-engineering/articles-ai/mediapipe-selfie-segmentation-webgpu-background-blur),
[MatAnyone 2](https://github.com/pq-yang/MatAnyone2),
[SAM2Matting](https://arxiv.org/pdf/2606.27339),
[PipeWire como v4l2loopback](https://ideasonboard.com/news/pipewire-is-the-new-v4l2loopback),
[RFC virtual camera driver](https://lkml.iu.edu/2604.0/07897.html).

## Fase 7 — Fondo de video

Depende de las fases 1 (buffers y escalado) y 4 (caché y *cover*).

- [x] `BackgroundSource::Video` con hilo decodificador que publica el último
  frame; el compositor nunca espera al video.
- [x] Normalizar al importar con FFmpeg: resolución de salida, sin audio, límite
  de duración y tamaño. Decidido por el usuario: H.264 sin audio, 60 s y
  200 MB como máximo, y dos variantes (1280×720 y, si el original lo permite,
  1920×1080) elegibles por perfil o automáticamente según la salida.
- [x] Decodificación por hardware (VAAPI/NVDEC) cuando exista.
- [x] Pausar la decodificación sin consumidor (`consumer_connected`) y con
  la vista previa oculta.
- [x] Admitir GIF y WebP animados con el mismo mecanismo. La miniatura con el
  primer frame queda completada en 7.2.

Criterio: fondo de video 720p sin bajar los FPS medidos en la fase 1.

### 7.1 — Reproductor de video en el compositor (08-10-2026)

`BackgroundSource::Video` lleva un `VideoSource` leído de la carpeta
`<id>.video` de la biblioteca (`video.json` con FPS, duración y variantes).
El compositor arranca un `VideoPlayer` con la variante más pequeña que cubre
la salida: FFmpeg en bucle, sin audio, con *cover* al tamaño de salida y RGBA
por stdout. Un hilo lee cada frame en un pool de tres slots, publica el último
y marca el ritmo del video; el pipe frena a FFmpeg. El compositor sólo toma
el último frame: publica negro hasta el primero o si FFmpeg falla (error en
el diagnóstico). Los ajustes se comparan por valor, así que mover un slider no
reinicia el video; cambiar de modo o detener mata FFmpeg y lo recoge. El
espejo del fondo se aplica también al video. La UI e importación llegan en 7.2.

**Medición.** Prueba soak de 40 s en CPU (RVM MobileNetV3 FP32, calidad
Automática a 256×144, Fluidez, LifeCam MJPG 1280×720/30, sin consumidor),
una tras otra en las mismas condiciones. Video: 20 s de `testsrc2` H.264
1280×720/30 (CRF 23, GOP 60), con movimiento en todo el cuadro.

| Fondo | FPS min/prom/máx | Máscaras/s | Composición p50/p95 | CPU (usuario + sistema) |
| --- | --- | --- | --- | --- |
| Imagen (JPEG 4K de la biblioteca) | 30 / 30,0 / 30 | 30,0 | 3,2 / 5,2 ms | 100,8 s |
| Video 720p | 30 / 30,0 / 30 | 30,0 | 2,8 / 4,2 ms | 112,1 s |

El fondo de video no baja los FPS de la Fase 1 y la composición no espera al
decodificador. La decodificación por software, el *cover* y la conversión a
RGBA cuestan unos **0,28 núcleos** (11,3 s de CPU en 40 s, incluido FFmpeg).
La salida capturada de `/dev/video10` muestra a la persona sobre el video en
movimiento. Sin procesos FFmpeg huérfanos tras las pruebas.

Pruebas nuevas: frames con *cover* al ritmo del video y en bucle, consulta del
último frame sin espera, detención rápida, archivos corruptos o FPS inválidos
sin frames, manifiesto con variantes ordenadas y elección por altura, rechazo
de rutas fuera de la carpeta, y composición con negro hasta el primer frame,
espejo y detención al cambiar de modo. Las pruebas que necesitan FFmpeg se
omiten si no está instalado.

### 7.2 — Importación y variantes por perfil (08-10-2026)

Se importan MP4, WebM, MOV y MKV desde «Importar imagen o video». Subida
binaria secuencial de 8 MiB con id numérico seguro, offset exacto y máximo
acumulado de **200 MiB** del original. Los `.part` de más de 24 horas se
retiran al iniciar otra subida; una importación reclama el archivo antes de
normalizar y la limpieza del frontend retira fragmentos ante fallos.
`ffprobe` comprueba dimensiones/FPS y duración: máximo **60 s**, con 0,5 s
de margen en metadatos y salida limitada a 60 s efectivos.

FFmpeg decodifica una sola vez y reparte la salida a dos codificadores H.264
(sin audio, YUV420P, CRF 23, veryfast, máximo 30 FPS): hasta **1280×720**
siempre y hasta **1920×1080** cuando el original supera la primera caja.
Conserva proporción, sin ampliar ni recortar; redondea a dimensiones pares.
La normalización, el manifiesto y la miniatura ocurren fuera del mutex de
biblioteca; el renombrado final publica la carpeta completa bajo el mutex.
Un error elimina subida, variantes temporales y miniatura. `FfmpegCapture`
puede esperar el final natural y recoger stderr sin matar el codificador.

La biblioteca lista/elimina carpetas `.video`, devuelve tipo, variantes y
duración, y regenera miniaturas ausentes desde el primer frame. La UI muestra
«Copiando N %» / «Normalizando N %», insignia y duración. El selector
**Resolución del video** guarda `videoResolution: auto | 720 | 1080` por
perfil; perfiles anteriores usan `auto`. Automática elige según la altura de
salida. La opción explícita selecciona la caja correspondiente aunque su
altura real sea menor (verticales/panorámicos); 1080 se deshabilita si falta
esa variante. El texto del espejo se refiere al fondo importado.

**Medición de importación.** Misma [toma del mar de Vincenzo Malagoli,
distribuida por Sample.Cat](https://sample.cat/en/mp4), en 1920×1080 y
3840×2160, **12,233333 s / 30 FPS**. Importadas una tras otra por la UI nativa
Tauri/WebKitGTK, motor de cámara detenido, FFmpeg n9.0.2 por CPU, sin
compilaciones concurrentes. Los tiempos entre el primer evento de progreso y
el último al 100 % incluyen sondeo inicial, normalización y sondeo de las
variantes; excluyen descarga, copia IPC, miniatura y publicación.

| Original | Tamaño original | Normalización + sondeo | Variante 720 | Variante 1080 | Total final¹ |
| --- | --- | --- | --- | --- | --- |
| 1080p | 7,17 MiB | **8,171 s** | 9,52 MiB | 16,88 MiB | **26,55 MiB** |
| 4K | 31,85 MiB | **9,664 s** | 10,12 MiB | 20,88 MiB | **31,15 MiB** |

¹ Ambas variantes, `video.json` y miniatura. CRF 23 no garantiza un archivo
más pequeño que el original: la toma contiene agua en movimiento. La
importación completa desde el inicio de la copia tarda 8,395 y 10,045 s,
respectivamente. Son dos muestras, sin inferir una mejora estadística ni
compararlas con mediciones CPU de 7.1.

**Reproducción nativa.** LifeCam MJPG 1280×720/30, Fluidez, RVM MobileNetV3
FP16/CUDA y vista previa activa. Selección 720 → 1080 → Automática desde la
UI: un único FFmpeg usa `720.mp4` → `1080.mp4` → `720.mp4`; el perfil guarda
la opción y las tres muestras cortas, tomadas 3 s después de cada cambio,
marcan **30 FPS**. Capturas de `/dev/video10` muestran el video y confirman
movimiento entre frames. Detener recoge el decodificador, restaura controles
189/1/156 y deja los nodos libres, sin FFmpeg huérfanos.

**Validación.** Pasan `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace` (**96 aprobadas, 8 ignoradas**), `npm run check`,
`npm run test:ui` (**20 Chromium**) y build de producción.
El escenario nativo `video` pasa **27/27 comprobaciones**, incluido archivo
corrupto sin temporales. Pruebas Rust cubren offsets/reintentos, límite de
200 MiB, reclamación/cancelación y limpieza de subidas antiguas; variantes
sin audio/FPS limitados, videos pequeños/verticales sin ampliar ni recortar,
rechazo de duración/corrupción, listado/eliminación/regeneración de miniatura
y limpieza si falla su publicación. Chromium verifica fragmentos/progreso,
filtrado por id, resolución persistida, opción 1080 deshabilitada y reintento
tras error. También se revisó visualmente la biblioteca en WebKitGTK.
Registro: [`validation/2026-10-08-video-import.txt`](validation/2026-10-08-video-import.txt).

### 7.3 — NVDEC/VAAPI con respaldo por CPU (08-10-2026)

El hilo del reproductor también arranca FFmpeg y gestiona los reintentos.
Prueba NVDEC/CUDA si existe `/dev/nvidia0`, los nodos VAAPI `/dev/dri/renderD*`
en orden y finalmente software. Solicita frames en memoria GPU y descarga
NV12 antes del *cover* y la conversión RGBA. Un driver ausente, un formato
no admitido o un error de decodificación recoge el hijo y prueba el siguiente
backend, conservando el último frame durante el reintento. Si falla CPU,
limpia el frame y registra el error inmediatamente. Se acotan a dos los hilos
de decodificación y de filtros de FFmpeg.

La prueba ignorada de NVDEC pasa en la RTX 3060 Ti con H.264 YUV420P, rojo →
azul → rojo en bucle, usando únicamente CUDA y **sin respaldo software**.
Un nodo VAAPI inexistente verifica el reintento y el avance por CPU. No hay
una GPU Intel/AMD con VAAPI operativo en este equipo: su decodificación real
queda sin medir. La importación continúa codificando por CPU.

### 7.4 — Pausa sin consumidor ni vista previa (08-10-2026)

El compositor recibe el estado estabilizado del consumidor mediante un
atómico y lo combina con `preview_enabled`. Sin ambos, el hilo publica un
primer frame para mostrar el fondo y después espera una variable de condición:
el pipe acotado bloquea también a FFmpeg y conserva la posición y el último
frame. Abrir la ventana o conectar un consumidor reanuda el mismo proceso,
reiniciando el reloj para evitar recuperar de golpe el tiempo en pausa.
Detener interrumpe tanto la pausa como una espera larga entre frames.

La prueba nativa encontró un consumidor falso: `v4l` abre con `O_RDWR` y sin
`O_CLOEXEC`; FFmpeg heredaba el descriptor del productor de `/dev/video10`.
Se impide la herencia en los hijos de captura, reproducción, normalización
y sondeo mediante `close_range(CLOEXEC)` antes de exec, con respaldo `fcntl`
para kernels anteriores a 5.11. Una prueba con un descriptor nativo sin
CLOEXEC reproduce la herencia y comprueba su eliminación. En nativo, el
reproductor no tiene descriptores V4L2; sólo los tiene el consumidor externo.

Con el mar 720p, RVM FP16/CUDA y Fluidez, el decodificador registra **0 ticks
de CPU en 1,5 s** tras ocultar la ventana sin consumidor. Abrir mediante una
segunda instancia reanuda el mismo PID; ocultar y conectar un consumidor
FFmpeg vuelve a activarlo. Al cerrar el consumidor registra otros **0 ticks
en 1,5 s**, con el mismo PID. Detener recoge el decodificador y restaura los
controles de la webcam.

### 7.5 — GIF y WebP animados (08-10-2026)

GIF usa la subida binaria de video. WebP con el bit de animación de VP8X usa
esa misma ruta; WebP estático conserva la importación de imagen. Las
animaciones se normalizan a H.264 YUV420P sin audio, a 30 FPS, con los límites
y variantes de 7.2. Se ignora el bucle del original al importar: se conserva
una vuelta y el reproductor la repite.

WebP animado puede omitir la duración total. El sondeo suma los tiempos de
los paquetes en streaming y se interrumpe al superar 60,5 s. FFmpeg sin
soporte de animaciones WebP pide actualizarlo. Dos fixtures originales de
64×36, rojo/azul/verde y retrasos de 100/300/200 ms verifican una vuelta de
**0,6 s**, sus colores en 0/0,2/0,5 s y las miniaturas nativas de 320×180.

**Validación final.** Pasan formato, clippy estricto, **101 pruebas Rust**
(nueve ignoradas), TypeScript/ESLint, build de producción y **23 Chromium**.
El escenario nativo `video` pasa **35/35 comprobaciones** en Tauri/WebKitGTK:
GIF/WebP, variantes, movimiento, 30 FPS, pausa/reanudación y limpieza. El
arnés fuerza carga inmediata de la miniatura seleccionada: WebDriver dejaba
`loading=lazy` en espera incluso dentro del viewport; al activarla carga
correctamente. La captura gráfica WebDriver queda opcional porque se bloqueó
en una pasada; la validación final usa el DOM y frames reales de V4L2.

**Comparación de rendimiento, criterio de cierre.** Dos soaks consecutivos
release de 40 s, LifeCam MJPG 1280×720/30, Fluidez, RVM FP32/CPU a 256×144,
sin GUI ni consumidor. `MASKI_SOAK_PREVIEW=1` mantiene el video en movimiento;
con `app: None` no hay codificación JPEG de vista previa. La imagen es el
primer frame PNG del mismo mar 720p de 7.2; después se usa la carpeta `.video`.
No hubo compilaciones ni otras pruebas de cámara durante las mediciones.

| Fondo | FPS min/prom/máx | Máscaras/s | Composición p50/p95 ms | Variación RSS |
| --- | --- | --- | --- | --- |
| Imagen del primer frame | 30 / 30,0 / 30 | 30,0 | 3,4 / 4,6 | +68 KiB |
| Video 720p en movimiento | 30 / 30,0 / 30 | 30,0 | 2,9 / 3,6 | +128 KiB |

Las latencias corresponden a la ventana móvil final; FPS y RSS se toman a
32 y 40 s. No se atribuye la diferencia de latencia a una mejora estadística,
ni estas muestras sustituyen la prueba de diez minutos pendiente de Fase 1.
Se cumple el criterio de Fase 7: el fondo 720p mantiene los FPS de Fase 1.
Registro: [`validation/2026-10-08-video-phase7.txt`](validation/2026-10-08-video-phase7.txt).

Fuentes técnicas: [opciones de aceleración de FFmpeg](https://ffmpeg.org/ffmpeg.html#Advanced-Video-options),
[demuxers GIF/WebP y tiempos de frames](https://ffmpeg.org/ffmpeg-formats.html).
