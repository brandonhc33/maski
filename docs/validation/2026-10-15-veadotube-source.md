# Fuente veadotube con veadotube mini real (V2.5) — 2026-10-15

Validación de V2.5 de [`PLAN_VEADOTUBE.md`](../PLAN_VEADOTUBE.md): el
servicio de salida con la fuente veadotube y una instancia real de veadotube
mini, el cambio en caliente con un consumidor leyendo y un reinicio de
veadotube. Las salidas en bruto están en
[`2026-10-15-veadotube-source/`](2026-10-15-veadotube-source/):
`servicio-real.txt` (prueba del servicio), `servicio-real-antes-de-corregir.txt`
(la misma prueba antes de corregir los dos mensajes de abajo) y
`reinicios.txt` (cierre y relanzamiento de veadotube en las dos ejecuciones).
Los frames volcados no se guardan: muestran el avatar de la configuración del
usuario.

## Entorno

| Elemento | Versión |
| --- | --- |
| Sistema | CachyOS, kernel 7.2.9, KDE Plasma 6.8.0 en Wayland |
| PipeWire | 1.6.9; crate `pipewire` 0.10.1 (la última en crates.io el 15-10-2026) |
| GPU | RTX 3060 Ti, controlador NVIDIA 615.78.08 |
| Cámara virtual | v4l2loopback 0.15.4 con `exclusive_caps=1` (`/dev/video10`) |
| Webcam | Microsoft LifeCam HD-3000 (`uvcvideo`) |
| FFmpeg | n9.0.2 (consumidor de la cámara virtual) |
| veadotube mini | 2.2 (la última en itch.io el 15-10-2026, del 24-03-2026) |

## Método

- **Instancia aislada**: `HOME=/tmp/maski-v2/home` con una copia de
  `~/.veadotube/data/mini`: `data.yaml` con `background: transparent`,
  `frameServer: true` y `micName: 'maski-sin-microfono'` (no abre ningún
  micrófono); `window.yaml` con `frameRate: 30`, 960×540 y sin maximizar.
  Lanzada con `setsid` desde `/tmp/maski-v2`; para cerrarla se busca el PID de
  `veadotube-mini` cuyo entorno tiene ese `HOME` y se le manda `SIGTERM`. La
  instancia del usuario no estaba abierta y no se tocó.
- **Prueba de la fuente** (ignorada,
  `veadotube_source::tests::receives_a_running_veadotube_through_the_gpu`)
  con `MASKI_VEADOTUBE_INSTANCES=/tmp/maski-v2/home/.veadotube/instances` y
  `MASKI_VEADOTUBE_DUMP` (frame premultiplicado de 1280×720 en PNG).
- **Prueba del servicio** (ignorada,
  `service::tests::switches_sources_without_closing_the_virtual_camera`) con
  la misma `MASKI_VEADOTUBE_INSTANCES` (instancia real en lugar del emisor
  sintético), `MASKI_OUTPUT_DUMP` (frame de la cámara virtual) y
  `MASKI_VEADOTUBE_RESTART=1`. Servicio a 1280×720 y 30 FPS con fondo de
  color claro (225, 225, 225), para que un halo oscuro se viera. Recorrido:
  1. veadotube 4 s; sin webcam ni hilo de inferencia.
  2. Un FFmpeg lee la cámara virtual 5 s y otro guarda un frame (v4l2loopback
     0.15.4 no admite dos lectores en streaming a la vez: el segundo recibe
     `EBUSY`, así que van antes de la «videollamada»).
  3. Arranca la «videollamada»: un FFmpeg que lee `/dev/video10` hasta el
     final e informa de los frames por `-progress`.
  4. Cambio a la cámara (modelo cargado fuera del servicio) y de vuelta a
     veadotube, 4 s cada uno.
  5. La prueba escribe «reinicia veadotube ahora»; un script fuera del
     repositorio cierra la instancia aislada, espera 3 s y la vuelve a abrir.
     La prueba sigue el estado cada 250 ms hasta que vuelve la señal.
  6. El descriptor de la salida es el mismo y FFmpeg sigue leyendo.
- Antes de cada ejecución se comprobó que ningún proceso tenía abiertos
  `/dev/video0` ni `/dev/video10`.

## Resultados

| Criterio | Resultado |
| --- | --- |
| Video de veadotube | DMA-BUF con sincronización explícita, 30,1 y 30,0 FPS recibidos y entregados en dos ejecuciones de la prueba de la fuente; no opaco. |
| 720p30 en la cámara virtual | El lector de 5 s recibe `rawvideo yuyv422 1280x720 … 30 fps`: 150 frames, 30,0 FPS (dos ejecuciones). El servicio publica 30 FPS en todas las fases con señal. |
| Webcam y ONNX con veadotube | Ningún descriptor hacia `/dev/video0` ni hilo `maski-inference` al arrancar con veadotube; al volver de la cámara, webcam cerrada y el hilo de inferencia (dueño de la sesión ONNX) terminado. |
| Bordes | En el frame de la fuente (1280×720), 6 563 píxeles semitransparentes (866 con color) y ninguno con un canal por encima de su alfa. El frame publicado sobre el fondo claro, ampliado en el contorno, pasa del trazo al fondo sin franja clara ni oscura. |
| Cambio en caliente con consumidor | veadotube → cámara en 385 y 364 ms y cámara → veadotube en 162 y 159 ms sin publicar (quien lee conserva el último frame). El descriptor de `/dev/video10` no cambia y FFmpeg sigue leyendo: 392 frames, 27,0 FPS de media en toda la llamada, incluidos los cambios y el reinicio. |
| Reinicio de veadotube | veadotube quita su nodo y borra su archivo de instancia al cerrarse (0,4 s tras `SIGTERM`). Maski muestra «veadotube no está abierto · se muestra el fondo de espera» y se reconecta sola 5,5 s después del aviso: 0,4 s de cierre, 3 s de espera del script y 2,1 s desde el relanzamiento (veadotube tarda ~1,3 s en publicar su nodo y el estado se publica una vez por segundo). Igual en las dos ejecuciones. |

Los FPS publicados bajan a 4 en el segundo que sigue al cierre: sin frames,
el servicio conserva el último 1 s sin publicar (decisión del 15-10-2026) y
después publica el fondo de espera a 30 FPS.

## Errores encontrados y corregidos

La primera ejecución con reinicio (`servicio-real-antes-de-corregir.txt`)
pasó, pero con dos mensajes engañosos:

1. Con veadotube cerrado decía «veadotube no publica video: activa su
   servidor PipeWire…». Al cerrarse, veadotube quita primero el nodo (con el
   archivo de instancia todavía presente: «sin salida PipeWire» es correcto
   en ese instante) y después borra el archivo. El temporizador de la fuente
   salía antes de actualizar el estado cuando no había conexión ni nodo
   destino, así que el primer motivo se quedaba fijo. Ahora el motivo se
   actualiza en cada vuelta; la prueba sintética lo comprueba borrando el
   archivo de instancia tras cerrar el emisor.
2. Al reconectar decía «veadotube envía 10 FPS: elige «limitado a 30»»: los
   FPS se medían desde el informe anterior, y en ese segundo sólo una parte
   tuvo frames. Ahora la ventana empieza en el primer frame de la racha
   (tras 1 s o más sin frames) y una racha de menos de 0,5 s no se mide.

Con las correcciones (`servicio-real.txt`): «veadotube no está abierto · se
muestra el fondo de espera» y, al volver, «Cámara virtual en uso».
