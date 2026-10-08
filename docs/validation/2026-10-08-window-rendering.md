# Diagnóstico de dibujo de la ventana de Maski — 2026-10-08

## Resultado comprobado

En este equipo, la ventana nativa transparente de Tauri/GTK pierde contenido al
repintar. Ocurre tanto con Vite (desarrollo) como con el protocolo `tauri://`
(producción). Los elementos permanecen en el DOM, visibles y con dimensiones
correctas. Cambiar únicamente `transparent` a `false`, sin modificar React, CSS,
efectos, procesamiento de video ni variables gráficas, elimina la pérdida en
las pruebas comparables. El commit anterior `61bcae7`, compilado y ejecutado
desde un worktree aislado, también reproduce el fallo.

La causa aislada es la ruta de ventana transparente de esta combinación de
Tauri/GTK/WebKitGTK/compositor. No se ha identificado mediante un bisect de las
bibliotecas cuál contiene el defecto exacto: atribuirlo exclusivamente a NVIDIA,
WebKitGTK o Tao sería ir más allá de la evidencia.

## Entorno real

- CachyOS; kernel 7.2.9; sesión `loginctl` activa de tipo Wayland, escritorio KDE.
- KWin 6.7.5; `kwin_wayland --xwayland`; XWayland 24.1.14.
- NVIDIA GeForce RTX 3060 Ti; módulo `nvidia`, controlador abierto 615.71.09.
- `glxinfo -B`: renderizado directo, vendor NVIDIA, renderer RTX 3060 Ti,
  OpenGL 4.6 / OpenGL ES 3.2, controlador 615.71.09.
- GTK 3.24.52; `webkit2gtk-4.1` 2.54.1. Está instalado también
  `webkitgtk-6.0` 2.54.1, pero Maski usa `/usr/lib/webkit2gtk-4.1`.
- Dependencias del lockfile: Tao 0.35.3, Wry 0.55.1; Tauri 2.11.2.

El proceso inicial ejecutaba `npm run tauri:dev`. Se verificó `/proc/<pid>/environ`
del CLI, de Maski y de WebKitWebProcess: todos recibían `GDK_BACKEND=x11` y
`WEBKIT_DISABLE_DMABUF_RENDERER=1`. Las condiciones KDE/Wayland del script se
cumplen; el fallo no es que estas variables se pierdan. `main.rs` ya desactiva
DMA-BUF con Wayland/NVIDIA si el usuario no ha fijado esa variable; esto también
cubre el binario de producción.

## Revisión del arranque

Se revisaron git status (limpio, rama `mejoras/plan`, HEAD `96f1ce5`),
CONTRIBUTING.md, ARCHITECTURE.md, scripts/tauri-dev.sh, configuración Tauri,
main.rs, lib.rs, bandeja, App.tsx, main.tsx, CSS y los tres hooks de inicio.

La ventana se crea visible por configuración; `setup` inicializa catálogo de
modelos, bandeja y monitor de dispositivos. No hay un arranque automático de
captura. `useEngine` consulta datos y suscribe eventos; `useProfiles` carga y
guarda preferencias y aplica efectos con debounce; `useBackgrounds` conserva
la biblioteca. Los callbacks del refresco son estables. StrictMode duplica
algunos efectos en desarrollo, pero producción reproduce el defecto sin eso.
El CSS deja transparentes html/body/root y dibuja el fondo oscuro y los bordes
redondeados dentro de `.app-shell`.

## Método y controles

Se guardaron logs completos, capturas de la superficie X11 con ImageMagick
`import`, capturas de la ventana presentada por KWin con Spectacle y lecturas
del DOM de WebKitGTK mediante su inspector remoto. En producción se usó
WebKitWebDriver para comprobar el DOM, además de lanzamientos directos sin
WebDriver para evitar depender de un modo de automatización.

Las variantes se compilaron mediante `TAURI_CONFIG` temporal, sin editar los
archivos del repositorio. La prueba opaca inicial cambia sólo `transparent`.
Las comparaciones mantienen sesión, GPU, tamaño 1280×800, datos y las variables
X11/DMA-BUF. Cada proceso termina antes del siguiente. El mouse se sitúa fuera
de la ventana antes de abrirla. La captura de arranque precede a la inspección
del DOM y a cualquier interacción. Después se prueba hover sobre varios
controles, tamaño 1200×760 y minimizar/restaurar.

La comparación anterior usa un worktree en `61bcae7`, binario recompilado y
Vite servido desde ese checkout. Se copia el directorio de datos mediante
reflink a una ruta temporal para que el código anterior no escriba sobre las
preferencias personales. Después se restaura Vite al checkout actual.

No se inició el motor ni se capturaron frames de la webcam. `fuser` mostró
`/dev/video0` y `/dev/video10` libres.

## Observaciones

| Variante | Resultado |
| --- | --- |
| Desarrollo original, X11, DMA-BUF desactivado | Arranque parcial; en una repetición, 94,2 % de la superficie era negra. |
| Producción original, X11, DMA-BUF desactivado | Arranque parcial (márgenes/pie perdidos); el hover llegó a borrar toda la superficie. |
| Desarrollo original, más `WEBKIT_DISABLE_COMPOSITING_MODE=1` | Sigue fallando; 94,2 % negro en el arranque. |
| Desarrollo original, sólo `WEBKIT_DISABLE_DMABUF_RENDERER=0` | Ventana negra; stderr registra `Failed to create GBM buffer of size 1280x800: Invalid argument`. |
| Desarrollo original, sólo backend Wayland | Se reproducen zonas perdidas; no demuestra que XWayland sea el único origen. |
| Commit anterior `61bcae7`, X11/DMA-BUF desactivado | Dos arranques parciales; hover deja 91,8 % / 99,9 % negro; redimensionar recupera el dibujo. |
| Desarrollo actual, sólo ventana opaca | Dos arranques completos; hover, tamaño y restauración conservan toda la interfaz. |
| Producción actual, sólo ventana opaca | Dos arranques completos; hover, tamaño y restauración conservan toda la interfaz. |

Mover el mouse no garantiza la recuperación completa: genera invalidaciones
locales y puede tanto hacer reaparecer controles como borrar el resto.
Redimensionar recupera la superficie completa en las pruebas; minimizar y
restaurar después de redimensionar conserva esa recuperación. Una recarga desde
el inspector puede dibujar el contenido central sin recuperar los márgenes.

En desarrollo se encontraron 222 nodos, `readyState=complete`, viewport
1280×800 y los nueve elementos principales con `visibility=visible`,
`opacity=1`, display correcto y rectángulos positivos. Por ejemplo,
`.app-shell` mide 1280×800, `.preview-card` 912×561 y `.system-footer`
1246×28 en y=771 incluso cuando están vacíos en la captura.
Producción presenta 220 nodos y los mismos rectángulos con ambas variantes.

El stderr de la variante original con DMA-BUF desactivado sólo registra el
aviso de deprecación de libayatana-appindicator; el proceso permanece vivo.
La consola de desarrollo registra Vite conectado y errores de origen al cargar
miniaturas `asset://` desde `http://127.0.0.1:1420`. Es un problema adicional de
miniaturas en desarrollo: persiste con ventana opaca, mientras en producción
las tres miniaturas tienen `naturalWidth=320`. No hay excepción de React que
explique la desaparición general; no se modificó ese problema independiente.

Como contexto, el [código de Tao para Linux](https://raw.githubusercontent.com/tauri-apps/tao/tao-v0.35.3/src/platform_impl/linux/event_loop.rs)
contiene un borrado con Cairo en el callback `draw` de ventanas transparentes,
y Wry fija el fondo de WebKit con alfa cero. Esto es compatible con un problema
de conservación de superficie durante invalidaciones parciales, pero no prueba
por sí solo dónde está el defecto. No se parchearon dependencias.

## Corrección aplicada

```diff
-        "transparent": true
+        "transparent": false,
+        "backgroundColor": "#090b10"
```

Se fija el color `#090b10` de `.app-shell` como fondo de la ventana.
Durante los primeros instantes GTK todavía puede mostrar su fondo de tema
antes de que se pinte el documento; no se promete ocultar esa fase de carga.
Las esquinas exteriores ya no muestran el escritorio. El usuario aprobó este
cambio visual antes de aplicarlo permanentemente.

## Evidencia

Los scripts de diagnóstico, variantes de binarios, logs, capturas y JSON del DOM
se encuentran en `/tmp/maski-render-diagnostico`. El inspector sólo se habilitó
en lanzamientos de prueba y escuchó en localhost. No se añade un inspector al
producto ni temporizadores de repintado o remontajes de React.

## Serie final de arranque sin interacción

Se probó la configuración propuesta temporalmente con tres procesos nuevos de
desarrollo y tres de producción. En cada apertura se capturó la superficie a
0,2 / 0,5 / 1 / 2 / 3 / 5 segundos desde que se mapea la ventana. El mouse
permanece fuera, sin resize, recarga, minimizar/restaurar ni inspector durante
esa serie. Además se capturó la ventana presentada por KWin con Spectacle.

En desarrollo, el documento terminó de aparecer a 1 s en los tres arranques;
en producción, a 0,5 s en los tres. Las capturas posteriores mantienen
cabecera, texto de vista previa, pestañas, captura y pie. Se contaron píxeles
claros en esas cinco regiones y se inspeccionaron las imágenes. No se
presentó desaparición después del primer dibujo completo. En los instantes
anteriores hay una superficie de carga sin contenido; en una muestra de
desarrollo a 0,2 s era negra. Eso se registra explícitamente para distinguir
el tiempo de carga del fallo persistente de repintado.

### Comprobaciones antes del commit

- `cargo fmt --all --check`: pasa.
- `cargo clippy --workspace --all-targets -- -D warnings`: pasa.
- `cargo test --workspace`: 96 pasan, 8 ignorados; ninguno falla. Los tests
  ignorados de hardware/modelos no se activaron.
- `npm run check`: TypeScript y ESLint pasan.
- `npm run test:ui`: 20 pasan. Estos tests usan Chromium con IPC simulado;
  la evidencia del repintado procede de los lanzamientos nativos anteriores.

Los cinco comandos pasaron sobre el árbol final antes del commit. No se
altera ni se marca ningún punto del plan de mejoras.

## Capturas conservadas en el repositorio

- [Arranque parcial anterior](window-rendering/before-development.png).
- [Producción anterior tras hover](window-rendering/before-production-hover.png).
- [Desarrollo corregido sin interacción](window-rendering/after-development.png).
- [Producción corregida sin interacción](window-rendering/after-production.png).
- [Instalación local con el entorno predeterminado](window-rendering/after-installed.png).

Las capturas proceden de las pruebas controladas descritas arriba; la validación
sobre los binarios recompilados con el archivo definitivo se registra a
continuación.

### Resultado de las comprobaciones sobre la corrección definitiva

- Formato: código de salida 0.
- Clippy: código de salida 0, sin warnings; 3,39 s.
- Tests de Rust: código de salida 0, 96 pasan / 8 ignorados / 0 fallan.
- TypeScript y ESLint: código de salida 0.
- UI: código de salida 0, 20 tests pasan; 8,3 s.

Los logs completos están en `/tmp/maski-render-diagnostico/final-*.log`.

### Binarios definitivos e instalación local

Se recompilaron desde el árbol corregido, sin `TAURI_CONFIG` temporal:

```bash
cargo build --bin maski-app
cargo build --release --bin maski-app --features tauri/custom-protocol
```

La nueva serie de seis arranques (tres por binario) conservó las cinco regiones
completas en todas las capturas a partir de 1 s, sin mover el mouse. Se
repitieron hover, resize y minimizar/restaurar con cada binario definitivo:
no reapareció la pérdida de contenido. Las capturas «after» del repositorio
se actualizaron con estos binarios.

Se actualizó la instalación local existente en
`~/.local/share/maski/maski` con el ejecutable de producción, tras comprobar
que no estaba abierto y conservar una copia del ejecutable anterior en
`/tmp/maski-render-diagnostico/maski-installed-before-fix`. Se probó también
el ejecutable instalado con el entorno gráfico predeterminado, sin forzar
`GDK_BACKEND` ni variables WebKit desde el lanzador, con el mouse fuera de la
ventana: la interfaz se dibujó completa. El proceso terminó al finalizar la
prueba; no se inició la webcam.
