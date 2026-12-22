# Prompt para continuar: bibliotecas de fondos separadas

> Plan cerrado el 17-10-2026: los cuatro puntos hechos en la rama
> `fondos-separados` (ver [`PLAN_FONDOS.md`](PLAN_FONDOS.md)), fusionada en
> `main` el mismo día, sin subir. Quedan la migración real al abrir un build de la rama y ejecutar el
> arnés nativo. El texto de abajo es el prompt con el que empezó el trabajo y
> queda como historia.

Copiar en una sesión nueva desde la raíz de Maski:

```text
Quiero separar la biblioteca de fondos en dos: la del fondo habitual y la del
fondo de espera. Lo que importe en Fondo → Habitual sólo aparece ahí, y lo
que importe en Fondo → En espera sólo aparece ahí. No comparten imágenes ni
videos: son usos distintos y hoy se me mezclan todos en la misma cuadrícula.

Trabaja en una rama nueva `fondos-separados` creada desde `main`. Antes de
tocar código lee docs/ARCHITECTURE.md («Fondos de imagen», «Fondos de video»
y «Espera y espejos») y docs/TEST_PLAN.md («Biblioteca y CSP», «Fondos de
video» y «Pruebas ignoradas»). Escribe primero un plan corto en
docs/PLAN_FONDOS.md con puntos numerados y consúltame las decisiones de
abajo antes de implementar.

Cómo está hoy (verifícalo en el código):
- Una sola biblioteca plana en `<app_data_dir>/backgrounds/`
  (~/.local/share/cl.brandonhc.maski/backgrounds): imágenes
  `<timestamp>-<nombre>.{png,jpg,webp}` y videos en carpetas `<id>.video`,
  con miniaturas en `backgrounds/thumbnails/`. Rust:
  `background_library.rs` (`directory`, `list`, `save`, `delete`,
  `prepare_video`), `background_cache.rs`, `video_import.rs` y los comandos
  `list_background_images`, `save_background_image`,
  `import_background_video` y `delete_background_image` en `commands.rs`.
- El protocolo de assets sólo expone `$APPDATA/backgrounds/thumbnails/*`
  (`tauri.conf.json`); hay pruebas de CSP y de ese límite.
- React: `useBackgrounds` guarda una sola lista; `BackgroundTab` tiene las
  subpestañas Habitual / En espera y muestra la misma cuadrícula en las dos
  (la de espera añade «Fondo oscuro»). Importar desde una pestaña selecciona
  el fondo en esa pestaña pero lo añade a la lista común. Borrar quita el
  archivo y deselecciona en las dos.
- Los perfiles (`~/.config/cl.brandonhc.maski/profiles.json`, versión 7)
  guardan `backgroundId` y `standbyBackgroundId`, que apuntan a la misma
  biblioteca.
- Mis datos hoy: 16 fondos (163 MB, en btrfs). Mis 3 perfiles usan sólo 2:
  un video como habitual y otro como espera, los mismos en los tres. Los
  otros 14 no los usa ningún perfil.

Decisiones que necesito que me consultes (con tu recomendación):
1. Qué pasa con los 16 fondos que ya tengo. Por ejemplo: los que usa algún
   perfil van a su biblioteca (si uno se usara en las dos, una copia en cada
   una) y los que no usa nadie van a Habitual; o los que no usa nadie
   aparecen en las dos y yo borro de cada lado lo que sobre.
2. Dónde viven en disco: por ejemplo, `backgrounds/habitual/` y
   `backgrounds/espera/`, cada una con sus miniaturas (y el ámbito del
   protocolo de assets ampliado sólo a esas dos carpetas de miniaturas).
3. Si importo el mismo archivo en las dos, ¿dos copias independientes? (Lo
   esperable: sí; borrar en una no afecta a la otra.)

Requisitos:
- La migración de lo existente no puede perder ni borrar nada mío: sin
  copias innecesarias (en el mismo sistema de archivos, mover o enlazar
  duros), idempotente si se interrumpe y con un registro de lo que hizo.
  Pruébala antes con una copia de mi biblioteca y de profiles.json en /tmp;
  la real se hace al abrir Maski, avísame antes.
- Un perfil sólo puede apuntar a un fondo de la biblioteca que le toca; un
  id que no está en ella se trata como hoy un fondo inexistente.
- No cambia nada del bucle de la cámara ni de la composición: sin soaks.
- Pruebas proporcionadas: unitarias en Rust (listar, guardar, borrar y
  migrar con carpetas temporales), pruebas de interfaz con el mock
  (`npm run test:ui`; cada pestaña muestra sólo lo suyo, importar y borrar
  no cruzan) y una revisión visual con capturas. Nada de mediciones largas
  salvo que te las pida. Revisa si el escenario `library` del arnés nativo
  (`scripts/native-validation/run.mjs`) necesita cambios; no lo ejecutes sin
  avisarme.
- No abras la GUI de Maski en mi escritorio. Para ver el aspecto, copia
  ~/proyectos/maski-probes/v52/shot.spec.js a tests/zz-shot.spec.js,
  adáptalo, ejecútalo con SHOT=/ruta.png npx playwright test
  tests/zz-shot.spec.js y bórralo después.

Reglas: responde y documenta en español; comentarios del código en español
con el estilo existente; mensajes de commit en inglés. Un commit por punto
del plan, marcándolo como hecho con lo que se comprobó. Consulta antes de
cualquier cambio de comportamiento que no esté decidido. Si añades una
dependencia, verifica su versión y licencia el mismo día. Antes de cada
commit pasa cargo fmt --all --check, cargo clippy --workspace --all-targets
-- -D warnings (haz `touch` de los archivos tocados), cargo test --workspace,
npm run check y, si tocas la interfaz, npm run test:ui. Al terminar actualiza
ARCHITECTURE, README y TEST_PLAN. No subas nada sin que te lo pida.
```
