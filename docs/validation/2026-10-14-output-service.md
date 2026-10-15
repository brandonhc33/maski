# Servicio de salida independiente de la fuente (V1) — 2026-10-14

Medición de V1 de [`PLAN_VEADOTUBE.md`](../PLAN_VEADOTUBE.md): el bucle de
`pipeline.rs` se separa en el servicio de salida (`service.rs`: cámara
virtual, consumidores, compositor, vista previa, reloj y métricas) y la
fuente de cámara (`camera_source.rs`: captura, inferencia RVM, exposición y
brillo de la webcam). El comportamiento no cambia; el criterio es «fuente
cámara sin regresiones medibles frente a `dbd20b4`». Las salidas en bruto
están en [`2026-10-14-output-service/`](2026-10-14-output-service/).

## Entorno

| Elemento | Valor |
| --- | --- |
| Sistema | CachyOS, kernel 7.2.9-2-cachyos (EEVDF con autogroup, sin sched_ext) |
| GPU | RTX 3060 Ti, controlador 615.78.08 |
| Webcam | Microsoft LifeCam HD-3000 (`/dev/video0`), MJPG 1280×720/30 |
| Salida | v4l2loopback `/dev/video10`, sin consumidor |
| Modelo | RVM MobileNetV3 FP32 con CUDA, calidad Automática (entrada 640 px) |
| Antes | `dbd20b4` en un worktree (`/tmp/maski-v1-antes`) |
| Después | `0a9044f` + V1 sin confirmar (el código de este commit) |

## Método

Prueba de hardware existente en release, 40 s, con el mismo comando en los dos
árboles (cambia de modelo a los 2 s, muestrea FPS y RSS a los 32 y 40 s):

```bash
MASKI_SOAK_SECONDS=40 [variables] cargo test --release -p maski-app sustains_processed_frames_for_ten_minutes -- --ignored --nocapture
```

| Variante | Variables | Fondo |
| --- | --- | --- |
| `soak` | — (exposición automática) | desenfoque |
| `soak-fluidez` | `MASKI_SOAK_PRIORITIZE_FPS=1` | desenfoque |
| `soak-fluidez-video-preview` | además `MASKI_SOAK_PREVIEW=1` y `MASKI_SOAK_BACKGROUND=<video 1920×1080/30 de la biblioteca>` | video |

- **Orden ABBA**: el 14-10, de 22:42 a 22:52, cada variante en la ronda 1
  como antes → después y en la ronda 2 como después → antes. Antes de cada
  ejecución se comprobó que nadie usaba `/dev/video0` ni `/dev/video10`, sin
  compilaciones concurrentes.
- **Latencias**: resumen final de las ventanas móviles de 300 muestras por
  etapa, no percentiles de los 40 s completos.
- **CPU**: ticks de `/proc/<pid>/task/*/stat` entre los 10 y los 40 s, por
  hilo; GPU con `nvidia-smi` cada 2 s. Antes todos los hilos se llaman
  `maski-pipeline`; los dos de más CPU son la inferencia y el bucle de
  salida, y el resto se agrupa. Después tienen nombre (`maski-output`,
  `maski-inference`, `maski-consumer`, `maski-rayon-N`; la captura hereda
  `maski-output`).
- **Vista previa**: la prueba no tiene `AppHandle`, así que en ningún árbol
  se codifica JPEG; la variante con vista previa sólo ejercita el envío al
  canal y, sobre todo, el fondo de video.

## Resultados del 14-10 (12 ejecuciones)

FPS, máscaras nuevas por segundo y RSS (ronda 1 · ronda 2):

| Variante | Árbol | FPS mín./prom./máx. | Máscaras/s | RSS final (KiB) | Variación RSS (KiB) |
| --- | --- | --- | --- | --- | --- |
| `soak` | antes | 7/7,5/8 · 7/7,0/7 | 7,6 · 7,6 | 1 190 572 · 1 191 648 | +80 · +84 |
| `soak` | después | 7/7,5/8 · 7/7,5/8 | 7,5 · 7,6 | 1 193 420 · 1 188 224 | +84 · +76 |
| `soak-fluidez` | antes | 30/30,0/30 · 30/30,0/30 | 30,1 · 30,0 | 1 191 780 · 1 202 072 | +64 · +64 |
| `soak-fluidez` | después | 30/30,0/30 · 30/30,0/30 | 30,0 · 29,9 | 1 188 876 · 1 190 532 | +68 · +64 |
| `soak-fluidez-video-preview` | antes | 30/30,0/30 · 30/30,0/30 | 30,0 · 30,0 | 1 205 420 · 1 205 548 | +64 · +64 |
| `soak-fluidez-video-preview` | después | 30/30,0/30 · 30/30,0/30 | 29,9 · 30,0 | 1 202 964 · 1 203 324 | +64 · +64 |

Sin Fluidez, con poca luz de noche, la webcam alarga la exposición: intervalo
de captura p50 132 ms y 7–8 FPS en **los dos árboles**. Esas cuatro
ejecuciones terminan con código 101 por el umbral de 27 FPS de la prueba
(`MASKI_SOAK_MIN_FPS` no se fijó), no por el código.

CPU en % de un núcleo (ronda 1 · ronda 2):

| Variante | Árbol | Proceso | Inferencia | Bucle de salida | Consumidores + captura + rayon | Video de fondo | Sistema (núcleos) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `soak` | antes | no válida | — | — | — | — | 1,34 · 1,85 |
| `soak` | después | no válida | — | — | — | — | 1,20 · 1,42 |
| `soak-fluidez` | antes | 137 · 141 | 29,5 · 31,8 | 9,1 · 10,1 | 98,2 · 98,9 | — | 2,59 · 2,80 |
| `soak-fluidez` | después | 142 · 137 | 33,9 · 29,9 | 9,2 · 9,7 | 98,5 · 97,3 | — | 2,85 · 2,62 |
| `soak-fluidez-video-preview` | antes | 112 · 108 | 31,3 · 28,6 | 9,5 · 9,6 | 67,1 · 65,3 | 4,1 · 3,8 | 2,73 · 2,91 |
| `soak-fluidez-video-preview` | después | 110 · 108 | 30,6 · 29,9 | 9,4 · 9,5 | 65,1 · 64,5 | 4,0 · 3,7 | 2,80 · 2,77 |

En las ejecuciones sin Fluidez la segunda muestra de CPU llegó a los 41 s,
con los hilos ya terminados tras el fallo de la prueba: su CPU del proceso
(0–21 %) no es válida y sólo queda la del sistema. Con nombres, el resto se
reparte en consumidores 7,7–8,0 %, captura 3,6–4,7 % y rayon ×12 85,9–86,0 %
(desenfoque) o 52,0–52,4 % (video).

Latencias en ms, media de las dos rondas (mín.–máx.):

| Variante | Etapa | Antes p50 | Después p50 | Antes p95 | Después p95 |
| --- | --- | --- | --- | --- | --- |
| `soak` | Captura (intervalo) | 132,0 | 132,0 | 136,0 | 136,0 |
| `soak` | Decodificación | 2,75 (2,7–2,8) | 2,80 | 3,10 (3,0–3,2) | 3,10 |
| `soak` | Preproceso | 1,30 | 1,30 | 1,95 (1,8–2,1) | 1,60 |
| `soak` | Inferencia | 17,0 (14,9–19,1) | 23,5 (15,4–31,6) | 36,0 (32,7–39,2) | 40,6 (40,3–40,8) |
| `soak` | Posproceso | 1,30 | 1,25 (1,2–1,3) | 1,60 (1,5–1,7) | 1,50 (1,4–1,6) |
| `soak` | Composición | 3,55 (3,5–3,6) | 3,45 (3,4–3,5) | 4,65 (4,1–5,2) | 4,25 (4,0–4,5) |
| `soak` | Conversión | 0,40 | 0,40 | 0,65 (0,6–0,7) | 0,65 (0,6–0,7) |
| `soak` | Escritura | 0,20 | 0,20 | 0,30 | 0,30 |
| `soak-fluidez` | Captura (intervalo) | 32,0 | 32,0 | 36,0 | 36,0 |
| `soak-fluidez` | Decodificación | 3,15 (3,0–3,3) | 3,15 (3,0–3,3) | 3,40 (3,2–3,6) | 3,50 (3,4–3,6) |
| `soak-fluidez` | Preproceso | 1,25 (1,2–1,3) | 1,30 | 1,55 (1,5–1,6) | 2,05 (2,0–2,1) |
| `soak-fluidez` | Inferencia | **6,05 (5,9–6,2)** | **10,30 (9,9–10,7)** | 14,50 (13,2–15,8) | 14,60 (13,9–15,3) |
| `soak-fluidez` | Posproceso | 1,30 | 1,30 | 1,55 (1,5–1,6) | 1,60 (1,5–1,7) |
| `soak-fluidez` | Composición | 3,60 (3,5–3,7) | 3,65 (3,6–3,7) | 4,45 (4,3–4,6) | 5,25 (4,9–5,6) |
| `soak-fluidez` | Conversión | 0,45 (0,4–0,5) | 0,45 (0,4–0,5) | 0,65 (0,6–0,7) | 0,95 (0,6–1,3) |
| `soak-fluidez` | Escritura | 0,20 | 0,20 | 0,30 | 0,35 (0,3–0,4) |
| `soak-fluidez-video-preview` | Captura (intervalo) | 32,0 | 32,0 | 36,0 | 36,0 |
| `soak-fluidez-video-preview` | Decodificación | 3,30 (3,2–3,4) | 3,15 (3,1–3,2) | 3,65 (3,5–3,8) | 3,80 (3,4–4,2) |
| `soak-fluidez-video-preview` | Preproceso | 1,65 (1,6–1,7) | 1,60 (1,5–1,7) | 2,90 (2,7–3,1) | 2,85 (2,3–3,4) |
| `soak-fluidez-video-preview` | Inferencia | 6,05 (5,9–6,2) | 6,00 (5,9–6,1) | 15,10 (14,2–16,0) | 14,45 (14,4–14,5) |
| `soak-fluidez-video-preview` | Posproceso | 1,30 (1,2–1,4) | 1,30 | 1,55 (1,4–1,7) | 1,60 |
| `soak-fluidez-video-preview` | Composición | 2,65 (2,6–2,7) | 2,70 (2,5–2,9) | 3,95 (3,6–4,3) | 4,10 (3,4–4,8) |
| `soak-fluidez-video-preview` | Conversión | 0,45 (0,4–0,5) | 0,45 (0,4–0,5) | 1,00 (0,9–1,1) | 1,00 (0,7–1,3) |
| `soak-fluidez-video-preview` | Escritura | 0,20 | 0,20 | 0,45 (0,4–0,5) | 0,40 (0,3–0,5) |

La única diferencia apreciable es la inferencia p50 de `soak-fluidez`
(+4,3 ms en las dos rondas), junto a p95 algo mayores de preproceso,
composición y conversión en esa variante. No aparece con fondo de video.

## Repetición del 15-10: la inferencia p50 es bimodal

El código de inferencia es el mismo, sólo movido a `camera_source.rs`, y el
orden por frame no cambia (enviar a inferencia, leer la máscara, ajustes,
componer). Para descartar una causa en V1 se repitió `soak-fluidez` el 15-10
(tras reiniciar el equipo) con un envoltorio reescrito que toma la CPU entre
los 10 y los 39 s:

- rondas 3–4 en orden ABBA;
- rondas 5–6 alrededor de una variante D (`pool`) que crea el pool global de
  rayon dentro de `maski-output`, justo antes del bucle, como el pool
  perezoso de `dbd20b4`. En V1 se crea en `service::start`, desde el hilo que
  llama y antes que el resto de hilos; era la única diferencia de
  planificación encontrada. Orden: antes, después, D, D, después, antes.

| Fecha y hora | Árbol | Ronda | FPS prom. | Máscaras/s | Inferencia p50/p95 | Preproceso p95 | Composición p50/p95 | CPU proceso | Hilo de inferencia | GPU MHz media | Muestras P5/P8 | Uso GPU % |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 14-10 22:44 | antes | 1 | 30,0 | 30,1 | 5,9 / 13,2 | 1,6 | 3,7 / 4,6 | 137 | 29,5 | 1114 | 2/20 | 24,8 |
| 14-10 22:45 | después | 1 | 30,0 | 30,0 | 9,9 / 15,3 | 2,0 | 3,7 / 5,6 | 142 | 33,9 | 1062 | 9/20 | 31,2 |
| 14-10 22:49 | después | 2 | 30,0 | 29,9 | 10,7 / 13,9 | 2,1 | 3,6 / 4,9 | 137 | 29,9 | 1040 | 8/20 | 32,6 |
| 14-10 22:50 | antes | 2 | 30,0 | 30,0 | 6,2 / 15,8 | 1,5 | 3,5 / 4,3 | 141 | 31,8 | 1106 | 6/20 | 26,9 |
| 15-10 10:19 | antes | 3 | 30,0 | 30,0 | 10,4 / 13,1 | 1,9 | 3,6 / 4,1 | 137 | 31,0 | 1093 | 10/21 | 26,4 |
| 15-10 10:20 | después | 3 | 30,0 | 30,0 | 12,0 / 14,4 | 1,4 | 3,5 / 3,8 | 147 | 42,8 | 821 | 19/20 | 35,4 |
| 15-10 10:20 | después | 4 | 30,0 | 30,1 | 11,2 / 15,6 | 1,5 | 3,5 / 4,0 | 147 | 41,8 | 720 | 20/20 | 35,5 |
| 15-10 10:21 | antes | 4 | 30,0 | 30,1 | 9,5 / 13,6 | 1,5 | 3,5 / 4,0 | 145 | 39,4 | 764 | 19/20 | 34,0 |
| 15-10 10:28 | antes | 5 | 30,0 | 29,9 | 10,9 / 14,1 | 1,5 | 3,5 / 4,2 | 138 | 31,7 | 987 | 8/21 | 25,3 |
| 15-10 10:28 | después | 5 | 30,0 | 29,9 | **5,9** / 14,3 | 1,6 | 3,4 / 4,1 | 135 | 30,7 | 902 | 11/20 | 34,1 |
| 15-10 10:29 | D (`pool`) | 1 | 30,0 | 29,9 | 5,6 / 13,0 | 1,6 | 3,6 / 4,4 | 135 | 30,3 | 1039 | 5/20 | 19,1 |
| 15-10 10:30 | D (`pool`) | 2 | 30,0 | 30,0 | 11,2 / 15,4 | 1,5 | 3,5 / 4,1 | 139 | 34,1 | 980 | 9/20 | 23,9 |
| 15-10 10:31 | después | 6 | 30,0 | 30,0 | 10,8 / 14,4 | 1,6 | 3,5 / 4,1 | 142 | 37,0 | 961 | 12/20 | 28,9 |
| 15-10 10:32 | antes | 6 | 30,0 | 30,0 | 6,2 / 14,0 | 1,5 | 3,8 / 4,9 | 138 | 33,6 | 976 | 11/20 | 29,8 |

- La inferencia p50 toma dos valores, ~6 ms o ~10–12 ms, **en los tres
  árboles**: antes 5,9 · 6,2 · 10,4 · 9,5 · 10,9 · 6,2; después 9,9 · 10,7 ·
  12,0 · 11,2 · 5,9 · 10,8; D 5,6 · 11,2. En la ronda 5, después quedó en el
  modo rápido y antes en el lento. El p95 se mantiene en 13–16 ms en todas.
- Después cayó 5 de 6 veces en el modo lento y antes 3 de 6: con estas
  muestras la diferencia no se distingue del azar (Fisher exacto bilateral
  p = 0,55). La variante D también reproduce los dos modos: la hipótesis del
  pool de rayon queda descartada y V1 no se modifica.
- El modo coincide en parte con el estado de la GPU (más muestras en P5 y
  menos MHz en las lentas), pero no del todo (antes-5 con 8/21 en P5 fue lento
  y después-5 con 11/20, rápido). La inferencia CUDA incluye
  `cudaDeviceSynchronize` y depende de los relojes que elige el controlador
  con sólo ~25–35 % de uso de la GPU. Con fondo de video (NVDEC mantiene la
  GPU más ocupada) no aparece el modo lento en ninguna de sus cuatro
  ejecuciones. *Nota del 15-10 por la tarde*: en las mediciones de V2.1 sí
  apareció con video (11,7 y 11,8 ms, GPU en P5 en ambos árboles), lo que
  confirma que el modo depende de la GPU y no del fondo ni del código.
- Los p95 de preproceso, composición y conversión del 14-10 tampoco se
  repiten: el 15-10 son iguales en los dos árboles (preproceso 1,4–1,6 frente
  a 1,5–1,9 ms; composición 3,8–4,1 frente a 4,0–4,9 ms).
- El hilo de consumidores baja de 7,7–8,0 % a 4,8–5,0 % tras reiniciar: su
  coste es recorrer `/proc/*/fd` y depende de cuántos procesos haya.

## Conclusión

Sin regresiones medibles de la fuente cámara frente a `dbd20b4`:

- **FPS y máscaras**: 30/30,0/30 FPS y 29,9–30,1 máscaras/s en las 18
  ejecuciones con Fluidez (antes, después y D); 7–8 FPS sin Fluidez en ambos
  árboles por la exposición automática con poca luz.
- **Memoria**: RSS final de `soak-fluidez` entre 1 175 156 y 1 202 072 KiB
  antes y entre 1 178 816 y 1 190 532 KiB después, sin tendencia (en cada
  par queda por encima o por debajo); con video, 1 205 420–1 205 548 frente a
  1 202 964–1 203 324 KiB. Variación durante la prueba: +4 a +84 KiB antes y
  −444 a +84 KiB después.
- **CPU**: proceso 135–147 % con desenfoque y 108–112 % con video en ambos
  árboles; inferencia 29–43 %, bucle de salida 8,7–10,1 % y rayon ×12
  86–88 % (desenfoque) o ~52 % (video), con el mismo reparto.
- **Latencias**: iguales salvo la inferencia p50 con desenfoque, que es
  bimodal en los dos árboles y no depende de V1. Preproceso, inferencia y
  posproceso suman menos de 20 ms en p95, por debajo de los 33 ms entre
  frames: las máscaras siguen llegando a 30 por segundo.

Limitaciones: ejecuciones cortas (40 s) y pocas por variante; sin vista
previa real (no hay `AppHandle`), sin consumidor de la cámara virtual y sin
CPU válida en la variante sin Fluidez.
