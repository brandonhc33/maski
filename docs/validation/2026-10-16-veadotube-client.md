# Cliente de la API de veadotube (V3.1) — 2026-10-16

Validación de V3.1 de [`PLAN_VEADOTUBE.md`](../PLAN_VEADOTUBE.md):
`VeadotubeClient` (`src-tauri/src/veadotube_client.rs`) contra veadotube mini
real, todavía sin interfaz. Las salidas en bruto están en
[`2026-10-16-veadotube-client/`](2026-10-16-veadotube-client/):
`cliente-real.txt` (dos ejecuciones de la prueba ignorada),
`referencia-un-cliente.txt` (la misma medida con el cliente Python de V0) y
`reinicio.txt` (dos cierres y relanzamientos de veadotube durante la prueba).

## Entorno

| Elemento | Versión |
| --- | --- |
| Sistema | CachyOS, kernel 7.2.9, KDE Plasma 6.8.0 en Wayland |
| Rust | 1.97.1; `tungstenite` 0.30.0 (la última en crates.io el 16-10-2026, del 11-07-2026) sin TLS; `nix` 0.30.1 |
| veadotube mini | 2.2 (la última en itch.io el 16-10-2026, del 24-03-2026) |
| Referencia | Python 3.12.13 con el cliente WebSocket sin dependencias de V0 |

## Método

- **Instancia aislada**: `/tmp` se había vaciado; se recreó
  `HOME=/tmp/maski-v2/home` con una copia de `~/.veadotube/data/mini`:
  `data.yaml` con `background: transparent`, `frameServer: true` y
  `micName: 'maski-sin-microfono'`; `window.yaml` con `frameRate: 30`,
  960×540 y sin maximizar. Lanzada con `setsid` desde `/tmp/maski-v2`. La
  instancia del usuario no estaba abierta y no se tocó. Ningún sonido.
- **Prueba ignorada**
  `veadotube_client::tests::follows_a_running_veadotube` con
  `MASKI_VEADOTUBE_INSTANCES=/tmp/maski-v2/home/.veadotube/instances`:
  espera conexión, estados, estado actual y todas las miniaturas; alterna seis
  veces entre dos estados con `set_state` y mide desde el envío hasta el aviso
  `on_change` con el estado nuevo (el `peek` de veadotube); deja el estado
  original. Con `MASKI_VEADOTUBE_RESTART=1` escribe «reinicia veadotube ahora»
  y anota cada cambio de estado hasta tener estados y miniaturas de la
  instancia nueva; `~/proyectos/maski-probes/veadotube-v25/reiniciar.sh`
  manda `SIGTERM` sólo al `veadotube-mini` con ese `HOME`, espera 3 s y lo
  relanza.
- **Referencia**: un único cliente Python con `listen` que manda `set` y
  espera su propio `peek` (`~/proyectos/maski-probes/v31/ws_self_set.py`),
  en la misma instancia y a continuación.

## Resultados

| Medida | Resultado |
| --- | --- |
| Conexión | `ws://127.0.0.1:<puerto>/?n=Maski` leído del archivo de instancia; saludo `instance` ignorado |
| Nodos | un `stateEvents` (`mini`, «avatar state»); el `boolean` de pulsar para hablar se ignora |
| Estados | `aaAAA!` y `aaAAA! 2`, ids iguales a los nombres |
| Miniaturas | 128×129 (PNG de 6 794 bytes) y 139×126 (34 692 bytes), las mismas de V0 |
| Arranque → estados y miniaturas | 222–247 ms en cuatro ejecuciones |
| `set` → aviso del `peek` | 93,5–100,0 ms (24 cambios); referencia de un cliente Python: 91,7–100,0 ms (12) |
| Reinicio | reconecta solo a la instancia nueva; estados y miniaturas 222 y 228 ms después de que el archivo de instancia anuncie el servidor |

**Latencia del `set`.** La primera versión esperaba en el socket con un plazo
de lectura de 20 ms: un `set` aguardaba a que venciera y, tras cada mensaje,
el cliente volvía a esperar otro plazo antes de publicar. Medía
122,3–137,3 ms frente a ~100 ms de la referencia. Ahora el socket no bloquea
y el hilo espera con `poll` a los datos, a un `eventfd` que despierta
`set_state` o a la siguiente búsqueda de instancia (250 ms): el `set` sale al
momento y el hilo no despierta cada pocos milisegundos. El resto (~100 ms) es
de veadotube, que atiende la API una vez por frame (limitado a 30). El primer
cambio de cada tanda es algo más rápido en los dos clientes (91,7–97,1 ms).

**Reinicio** (`reinicio.txt`, dos ejecuciones): al cerrar, veadotube cierra
el WebSocket («veadotube cerró la conexión») y Maski ve «no encontrado»
0,17 y 0,61 s después, en la búsqueda siguiente al borrado del archivo de
instancia. Al relanzarlo, el archivo aparece a los 1,59 y 1,37 s **sin
`server`** («sin servidor») y lo añade 0,5 s después; Maski conecta 10 ms más
tarde. Desde el relanzamiento hasta tener estados y miniaturas: 2,3 y 2,1 s,
como la fuente de video en V2.5 (2,1 s).

## Pruebas deterministas

Un servidor WebSocket falso en `127.0.0.1:0` imita a mini 2.2: cierra a los
clientes sin `n` con un marco de cierre (`88 00`) sin negociar, saluda con
`instance`, usa ids iguales a los nombres, `listen` responde `list` y `peek`,
`set` no responde (avisa con `peek` a los que escuchan) y declara 128×128
aunque el PNG mida otra cosa. Comprueban:

- Miniaturas de 128×129 y 139×126; un PNG roto, uno de 600×600, uno más
  grande que el mensaje máximo y un estado sin `thumbHash` quedan sin
  miniatura y no se vuelven a pedir. El mensaje demasiado grande corta la
  conexión una vez (sólo se pide una miniatura a la vez, así que se sabe de
  cuál es) y al reconectar ya no se pide.
- `set` desde Maski y cambios hechos desde veadotube; otro avatar avisado
  sólo con un `peek` desconocido: se vuelve a pedir la lista y sólo se piden
  las miniaturas nuevas.
- Reconexión a la instancia de arranque más reciente (una `veado` con otro id
  de nodo), vuelta a la anterior al cerrarse, reintento tras un corte sin
  cierre WebSocket (no antes de 1 s) y «no encontrado» al borrarse el archivo.
- Un archivo de instancia con `192.168.1.20:2424` no conecta; sólo se aceptan
  `127.0.0.1` y `::1` (ni `localhost`, ni otras direcciones de bucle, ni el
  puerto 0).
- Mensajes reales de mini 2.2, JSON inválido, otros canales y nodos, y
  límites de nodos, estados, textos y tamaño de miniatura.
