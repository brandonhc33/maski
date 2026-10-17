# Latencia voz → cámara virtual con veadotube (V4.3) — 2026-10-17

Prueba del punto V4.3 de [`PLAN_VEADOTUBE.md`](../PLAN_VEADOTUBE.md). Las
salidas en bruto están en
[`2026-10-17-veadotube-voice/`](2026-10-17-veadotube-voice/): un archivo por
ejecución (salida de la prueba, de `rafagas.sh` y los enlaces y el cuanto del
grafo durante la reproducción) y, en `diagnostico/`, las pasadas en silencio
que llevaron a dar un reloj a la fuente virtual.

## Entorno

| Elemento | Versión |
| --- | --- |
| Sistema | CachyOS, kernel 7.2.9, KDE Plasma 6.8.0 en Wayland |
| PipeWire | 1.6.9 con WirePlumber 0.5.18; 48 kHz, cuanto habitual 1024 |
| veadotube mini | 2.2 (sigue siendo la última el 17-10-2026), instancia aislada en `HOME=/tmp/maski-v2/home`: fondo transparente, limitado a 30, ventana 960×540 |
| Cámara virtual | v4l2loopback 0.15.4, 1280×720 YUYV a 30 FPS |
| GPU | RTX 3060 Ti, controlador 615.78.08 |

## Método

- **Prueba ignorada** `service::tests::measures_voice_to_virtual_camera_latency`
  (`service.rs`): arranca el servicio con la fuente veadotube a 1280×720/30
  (con el fondo por defecto el avatar va sobre el color liso de espera), lee
  `/dev/video10` con el crate `v4l` (mmap, 4 buffers) y fecha la llegada de
  cada frame con una firma de su luma (una muestra cada 8 píxeles de cada 4
  filas). Capta la fuente que oye veadotube (`MASKI_VOICE_SOURCE`, por
  defecto `maski-sin-microfono`) con el cuanto pedido (`MASKI_VOICE_QUANTUM`,
  256 como en V0) y fecha cada inicio de ráfaga por su muestra. La latencia es
  el primer cambio de imagen tras el inicio; se descartan las ráfagas con un
  cambio en los 300 ms anteriores (un parpadeo o la animación de la ráfaga
  anterior). Escucha `MASKI_VOICE_SECONDS` (55 s) y falla si la fuente no va a
  48 kHz (±2 %) o si mide menos de 5 ráfagas.
- **Ráfagas**: 18 de 350 ms de onda cuadrada de 220 Hz (amplitud 0,8)
  separadas 1,6–2,6 s, tras 2 s de silencio (47,9 s en total), como en V0.
- **Sin sonido por los altavoces**: el envoltorio de las pruebas con
  veadotube (fuera del repositorio) crea con `pw-loopback` la entrada
  `maski-voz-entrada` (`Audio/Sink`) y la fuente `maski-sin-microfono`
  (`Audio/Source`, el `micName` de la aislada), lanza la aislada y cancela si
  SDL no abrió esa fuente o si su captura enlaza otra. `rafagas.sh` reproduce
  con `pw-play --target 0` (no se enlaza solo), lo enlaza a mano sólo a
  `maski-voz-entrada` durante el silencio inicial y lo corta si aparece otro
  enlace o si la prueba termina; al salir, el envoltorio lo mata antes de
  quitar el loopback. Antes de reproducir nada audible hubo tres pasadas con
  `--silencio` (el mismo WAV con ceros), y en cada ejecución se guardó
  `pw-link -l`: `pw-play` sólo hacia `maski-voz-entrada`, y
  `maski-sin-microfono` sólo hacia veadotube (`SDL Application`) y la prueba.

## Resultados

| Cuanto | Ejecuciones | Ráfagas medidas | p50 | p95 | Mín.–máx. | p50 de cada ejecución |
| --- | --- | --- | --- | --- | --- | --- |
| 256 | 4 | 64 de 72 | 56,5 ms | 71,5 ms | 42,2–74,3 ms | 52,0 · 53,5 · 58,2 · 59,4 ms |
| 1024 (el habitual) | 3 | 44 de 54 | 63,2 ms | 84,9 ms | 40,1–90,5 ms | 63,0 · 63,1 · 69,7 ms |

- Las 18 ráfagas se detectan en todas las ejecuciones; se descartan de 0 a 4
  por ejecución con la imagen en movimiento. Sin voz la imagen cambia 44
  veces en 56 s (parpadeos); tras cada ráfaga cambia en cada frame durante
  ~1 s (399–423 cambios por ejecución), como en V0.
- En todas, `pw-top` muestra el Dummy-Driver al cuanto pedido y `pw-play`
  termina 47,9–48,2 s después de enlazarse; las dos últimas, con la
  comprobación del ritmo ya en la prueba, dan además 48 000 muestras/s.
- veadotube capta por SDL a 44,1 kHz estéreo en bloques de 1024 muestras
  (23 ms), sea cual sea el cuanto del grafo.

## Comparación con V0

V0 midió hasta el frame en PipeWire con cuanto 256: p50 57 ms (39–71 ms, 8
ráfagas). De extremo a extremo y con el mismo cuanto sale p50 56,5 ms
(42,2–74,3 ms): lo que añade Maski no se distingue de la dispersión. El
servicio compone y publica cada frame de veadotube al llegar (su reloj de
30 FPS sólo marca el ritmo sin señal o en pausa) y sus etapas suman ~4 ms (en
el soak de V4.2, p50 de decodificación 2,0, composición 1,6, conversión 0,4 y
escritura 0,2 ms). La dispersión entre ejecuciones (p50 de 52,0 a 59,4 ms)
viene de la fase entre la ráfaga y los frames de veadotube (33 ms a 30 FPS) y
de su captura en bloques de 23 ms. Con el cuanto habitual de 1024, +7 ms en
la mediana y +13 ms en el p95. La mediana queda por debajo del objetivo de
80 ms de la cámara (TEST_PLAN, «Rendimiento»); el p95 con el cuanto habitual
lo supera por la parte de veadotube.

## El reloj de la fuente virtual

En las dos primeras pasadas en silencio (`diagnostico/1-…` y `2-…`) el
`pw-play` del WAV de 47,9 s seguía vivo al acabar la ventana de la prueba
(55 y 70 s). Sin un driver propio, PipeWire asigna la cadena de audio virtual
(loopback, `pw-play` y las capturas de SDL y de la prueba) al driver que esté
activo:

- con algo sonando por un altavoz, la tarjeta de sonido: tiempo real, pero el
  cuanto de esa tarjeta baja al de la prueba mientras dura (`1-…`, con el
  navegador del usuario sonando);
- si no, con Maski leyendo el video, el nodo `veadotube-mini`
  (`priority.driver` 1), que avanza 1024 muestras por frame: 30 720
  muestras/s, el 64 % del tiempo real (`2-…`). Las horas de los inicios no
  valdrían y el cuanto pedido no se respetaría.

Con veadotube abierto pero sin Maski no pasa (`3-…`): su nodo no corre sin
consumidor. La corrección pone el loopback en el grupo del Dummy-Driver
(`pw-loopback -g pipewire.dummy`), que va con el reloj del sistema y no toca
las tarjetas del usuario (`4-…`). La prueba mide además el ritmo de la fuente
y falla si se aparta más de un 2 % de 48 kHz: sin el grupo da «la fuente va a
30720 muestras/s y no a 48 000: ¿tiene reloj propio?» (`5-…`). En el uso
normal no ocurre: un micrófono real es su propio driver ALSA, y la captura de
veadotube va con él.

## Consecuencias

- Voz → cámara virtual con veadotube: ~57 ms de mediana y hasta 74 ms con
  cuanto 256; ~63 ms y hasta 91 ms con el habitual. Casi todo es de veadotube
  (su captura por SDL y su frame a 30 FPS); la parte de Maski (~4 ms) queda
  por debajo de lo que esta medición distingue.
- El procedimiento (envoltorio, `rafagas.sh` siempre primero con
  `--silencio`, revisión de `pw-link -l` y grupo del Dummy-Driver) se
  documenta en TEST_PLAN en V4.5.
