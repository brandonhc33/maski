# Plan: bibliotecas de fondos separadas

Fecha: 17-10-2026. Rama `fondos-separados`, creada desde `main` (`0149bb0`).
Estado: decisiones tomadas (sección 3) y los cuatro puntos hechos
(17-10-2026). Plan cerrado y la rama `fondos-separados` fusionada en `main`
por avance rápido el mismo día, sin subir. Quedan dos cosas que no hago yo:
la migración real, que ocurre la primera vez que abras un build de `main` o
de una rama posterior, y ejecutar el arnés nativo (punto 3) cuando lo
autorices.

Objetivo: lo que se importa en **Fondo → Habitual** sólo aparece ahí y lo que
se importa en **Fondo → En espera** sólo aparece ahí. Sin cambios en el bucle
de la cámara ni en la composición: sin soaks.

## 1. Cómo está hoy (verificado en el código)

- Una biblioteca plana en `<app_data_dir>/backgrounds/`: imágenes
  `<timestamp>-<nombre>.{png,jpg,webp}`, videos en carpetas `<id>.video`
  (`video.json` y `720.mp4`/`1080.mp4`/`original.mp4`), miniaturas en
  `backgrounds/thumbnails/<id>.png` y fragmentos de subida en
  `backgrounds/uploads/`.
- `background_library.rs` ya recibe la carpeta como `&Path` en `list`, `save`,
  `delete` y `prepare_video`; sólo `directory(app)` fija `backgrounds/`. Los
  comandos de `commands.rs` usan siempre esa carpeta, y
  `load_background_source` busca `backgroundId` y `standbyBackgroundId` en la
  misma. `BackgroundCache` indexa sólo por id.
- `tauri.conf.json` expone por el protocolo de assets sólo
  `$APPDATA/backgrounds/thumbnails/*`; el escenario `csp` del arnés nativo
  comprueba que carga una miniatura y rechaza un original.
- React: `useBackgrounds` guarda una lista; `BackgroundTab` muestra la misma
  cuadrícula en Habitual y En espera (ésta añade «Fondo oscuro»). Importar
  selecciona en la pestaña de origen pero añade a la lista común; borrar
  deselecciona en las dos.
- Un id que no existe hoy: `set_processing_options` falla con «No se pudo
  abrir el fondo…» (o el error del video), la vista previa lo muestra y la
  cuadrícula no marca nada.
- Tus datos (`~/.local/share/cl.brandonhc.maski/backgrounds`, btrfs):
  **15 fondos, no 16** (14 videos y 1 PNG), 163 MB, 15 miniaturas, `uploads/`
  vacío, sin temporales. Los 3 perfiles (Reunión, Zoom, Meet; versión 7) usan
  los mismos dos: `…32ee31af.video` (`1791567338…`) como habitual y
  `…Generar_video_de_sala_cyberpunk….video` como espera. Ninguno se usa en las
  dos. Los otros 13 no los usa nadie; entre ellos hay otro
  `gemini_generated_video_32ee31af` (`1791562781…`) con el mismo nombre que
  el habitual.

## 2. Diseño propuesto

- Dos bibliotecas con la misma estructura que la actual, cada una con su
  `thumbnails/`. Los ids no cambian: `profiles.json` no se toca ni sube de
  versión. `backgroundId` sólo se busca en la habitual y
  `standbyBackgroundId` sólo en la de espera; un id ausente da el mismo error
  que hoy.
- Los comandos de listar, guardar, importar video y borrar reciben
  `library: "background" | "standby"`. Las subidas de video siguen en
  `backgrounds/uploads/` (temporales, sin destino hasta importar); la
  normalización y la publicación ocurren en la biblioteca elegida.
- La caché de imágenes indexa por biblioteca e id.
- El protocolo de assets expone sólo las dos carpetas de miniaturas.
- React guarda una lista por biblioteca; cada pestaña muestra, importa y borra
  sólo en la suya. Borrar deselecciona sólo en esa pestaña (en Habitual,
  como hoy, pasa al primero que quede o a Desenfoque si no queda ninguno; en
  Espera, a «Fondo oscuro»).
- **Migración** al abrir Maski, en `setup` y antes de atender comandos
  (sólo renombrados y enlaces duros: milisegundos):
  - Lee `profiles.json` y decide el destino de cada fondo de la raíz.
  - Un destino: `rename` del original (archivo o carpeta) y de su miniatura.
  - Dos destinos: enlaces duros de cada archivo en la primera (la carpeta
    `.video` se recrea con sus archivos enlazados en una temporal que se
    renombra al final) y `rename` a la segunda. Sin copias.
  - Idempotente: el `rename` desde la raíz es el último paso de cada fondo;
    si se interrumpe, el siguiente arranque repite sólo lo que falta y omite
    los destinos que ya existen. No borra nada: si algo falla, el fondo se
    queda en la raíz, se anota y se reintenta en el siguiente arranque.
  - Registro en `backgrounds/migracion.log` (fecha, cada acción, errores y
    resumen) y los errores también en el diagnóstico.
  - Si `profiles.json` no se puede leer, no migra (y lo anota): no reparte
    fondos sin saber qué usa cada perfil.
- Volver a una versión anterior de Maski después de migrar no ve los fondos
  (están en las subcarpetas); habría que moverlos a mano.

## 3. Decisiones (17-10-2026)

1. **Fondos existentes:** los que usa algún perfil van a su biblioteca (si
   uno se usara en las dos, un enlace duro en cada una) y los que no usa nadie
   van a Habitual. Con tus datos: 14 a Habitual y 1 a En espera, todo por
   `rename`. Un `backgroundId` cuenta aunque el perfil no esté en modo Imagen
   (lo recupera al volver a Imagen).
2. **Carpetas:** `backgrounds/habitual/` y `backgrounds/espera/`, cada una con
   `thumbnails/`; el ámbito de assets se limita a esas dos carpetas de
   miniaturas.
3. **Mismo archivo en las dos:** dos copias independientes (cada importación
   guarda y normaliza la suya); borrar en una no afecta a la otra.

## 4. Puntos

Cada punto es un commit y se marca como hecho con lo que se comprobó.

1. **Migración** (hecho). Módulo `background_migration.rs`, con
   `BackgroundLibrary` (carpetas `habitual` y `espera`) en
   `background_library.rs`; aún no se llama al abrir. Pruebas unitarias con
   carpetas temporales: un destino, dos, interrumpida a medias (carpeta
   `.migrando` incompleta y enlace sin `rename`), repetida, conflictos,
   elementos que no son fondos (subidas, temporales, archivos ajenos,
   miniaturas huérfanas) y sin perfiles legibles. Prueba ignorada
   `migrates_a_copy_of_a_real_library` (`MASKI_MIGRATION_LIBRARY`,
   `MASKI_MIGRATION_PROFILES`).
   Comprobado el 17-10-2026 con una copia de tu biblioteca y de
   `profiles.json` en `/tmp`: 15 movidos (14 a `habitual/`, el de espera a
   `espera/`), 0 enlaces, 0 errores, 15 miniaturas en su sitio, la carpeta
   `thumbnails/` antigua vacía retirada y 163 MB antes y después; todos los
   archivos conservan inodo y bytes, cada id de perfil está en su biblioteca
   y una segunda pasada no cambia nada ni escribe en el registro. Con otra
   copia en que un perfil usa el video de espera también como habitual: 1
   enlace, y los tres archivos del video comparten inodo en las dos
   bibliotecas (163 MB, sin copia).
2. **Bibliotecas separadas** (hecho). Comandos con `library` (en la
   importación de imágenes, cabecera `x-maski-library`),
   `load_background_source` por biblioteca, caché indexada por ruta, ámbito
   de assets con las dos carpetas de miniaturas y migración en `setup`, antes
   que el resto; en React una lista por biblioteca en `useBackgrounds`
   (`useEngine` lista las dos a la vez), cuadrícula propia en cada pestaña,
   importar y borrar sin cruzar. Va en un solo commit para no dejar uno
   intermedio en que Rust pida la biblioteca y la interfaz no la envíe.
   Comprobado el 17-10-2026: pruebas unitarias de listar, guardar y borrar
   sin cruzar (también el mismo archivo en las dos, como copias
   independientes) y de la caché con el mismo id en las dos; `npm run
   test:ui` con 39 pruebas: el mock tiene 30 fondos habituales y 3 de espera
   y rechaza llamadas sin biblioteca; dos nuevas comprueban que cada pestaña
   muestra, importa y borra sólo en la suya (borrar en una no toca la otra ni
   su selección) y que un id de la otra biblioteca no se marca y da el error
   de un fondo inexistente; las que elegían un fondo habitual como de espera
   eligen ahora uno de espera o importan otra copia. Capturas de Habitual,
   En espera y En espera vacía a 1280×720 sin problemas de maquetación.
3. **Arnés nativo** (hecho, sin ejecutar). `library`, `video` y `csp` de
   `scripts/native-validation/run.mjs` usan las dos carpetas. `library` sigue
   generando la biblioteca con el formato anterior en la raíz y ahora
   comprueba la migración: todo a `habitual/` (ningún perfil del arnés elige
   fondo de espera), sin `thumbnails/` antigua, registro «Fin: N fondos
   movidos, 0 enlazados y 0 en la raíz», originales intactos en `habitual/` y
   una segunda apertura que no vuelve a migrar; con
   `MASKI_NATIVE_KEEP_LIBRARY=1` devuelve los originales a la raíz antes de
   repetir. Añade una importación por IPC a la de espera (el botón abriría el
   selector de archivos del sistema): se guarda sólo en `espera/`, su
   miniatura carga por el protocolo de assets, la habitual no puede borrarla
   y se borra en la suya con su miniatura. `video` comprueba los temporales en
   la raíz y en `habitual/`, y `csp` toma la miniatura y el original de
   `habitual/`. Corrige también dos nombres desfasados de antes de este
   trabajo: la pestaña «Cámara» es «Origen» desde `5ad7bd5` y el botón
   «Importar imagen local» es «Importar imagen o video».
   Comprobado el 17-10-2026 sólo de forma estática: `node --check`, y contra
   el código, el texto del registro, que un `profiles.json` ausente migra con
   perfiles vacíos, la cabecera `x-maski-library`, los argumentos de
   `delete_background_image` (un id ausente da error) y las etiquetas de la
   interfaz. **No se ejecutó**: necesita tu permiso y la cámara libre.
4. **Documentación** (hecho). ARCHITECTURE: en «Fondos de imagen», las dos
   bibliotecas, cada id buscado sólo en la suya, la migración y su registro,
   la caché por ruta, una lista por biblioteca en React y el ámbito de assets
   con las dos carpetas de miniaturas; en «Fondos de video», las subidas
   comunes en `backgrounds/uploads` y la normalización en la biblioteca
   elegida; en «Espera y espejos», el fondo de espera cargado de `espera/`.
   README: la línea de la biblioteca. TEST_PLAN: lo que comprueba ahora
   `library` en «Validación nativa»; en «Biblioteca y CSP», la migración en el
   paso 1, las dos carpetas de miniaturas en el paso 5 y el aviso de que el
   arnés adaptado no se ha ejecutado; y
   `background_migration::tests::migrates_a_copy_of_a_real_library` con
   `MASKI_MIGRATION_LIBRARY` y `MASKI_MIGRATION_PROFILES` en «Pruebas
   ignoradas».
   Comprobado el 17-10-2026 contrastando cada afirmación con el código
   (`background_migration.rs`, `background_library.rs`, `commands.rs`,
   `useBackgrounds`, `useEngine` y `tauri.conf.json`). Después te aviso para
   que abras Maski y se haga la migración real.
