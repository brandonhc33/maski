# Prompt para continuar: avatar desde veadotube

> Plan cerrado el 17-10-2026: V0–V5 hechas y fusionadas en `main` (ver
> [`PLAN_VEADOTUBE.md`](PLAN_VEADOTUBE.md)). Sólo queda probar veadotube
> completo cuando deje el acceso anticipado. El texto de abajo es el prompt
> con el que empezó el trabajo y queda como historia.

Copiar en una sesión nueva desde la raíz de Maski:

```text
Continúa el plan docs/PLAN_VEADOTUBE.md en la rama `veadotube`. Léelo entero
antes de empezar, junto con docs/ARCHITECTURE.md y el ROADMAP (hito 6).

Contexto: Maski NO implementa avatares 2D ni 3D (decisión del 14-10-2026). El
avatar lo produce veadotube mini (y en el futuro veadotube completa); Maski
recibe su video con alfa por PipeWire, lo compone sobre el fondo y lo publica
en la cámara virtual, y cambia expresiones por la API de veadotube. No
reabras la decisión, no captures ventanas ni uses chroma key y no empaquetes
veadotube. La rama `avatar-2d` es historia descartada: no la fusiones ni
copies código de ella.

Estado: V0 hecha (docs/validation/2026-10-14-veadotube-pipewire.md). Sólo
hay DMA-BUF NVIDIA block-linear con sincronización explícita; decisión del
usuario: importarlo por EGL/GLES y leerlo a RAM. V1 hecha
(docs/validation/2026-10-14-output-service.md): el servicio de salida
(src-tauri/src/service.rs) es independiente de la fuente y la cámara vive en
camera_source.rs, sin regresiones medibles.

Trabaja por etapas V2 → V4 según el plan. El programa de prueba de V0 (fuera
del repo, en ~/proyectos/maski-probes/veadotube-pw) sirve de referencia para
la negociación, la sincronización y la importación EGL. veadotube mini 2.2
está en ~/Downloads/veadotube-mini-linux-x64/. Para comparar la fuente cámara
con un commit anterior, mide en un worktree con MASKI_SOAK_SECONDS=40 y orden
ABBA, en las mismas condiciones.

Reglas: responde y documenta en español; comentarios del código en español
con el estilo existente; mensajes de commit en inglés. Un commit por punto,
marcando el punto como hecho en el plan con sus resultados medidos. Consulta
antes de cualquier decisión que cambie el comportamiento para el usuario.
Verifica versiones y documentación de veadotube y de crates el mismo día;
no supongas. Antes de cada commit: cargo fmt --all --check, cargo clippy
--workspace --all-targets -- -D warnings, cargo test --workspace y
npm run check.

El avatar de prueba está en /home/brandonhc/proyectos/brandonhc-avatar-2d/veadotube/
(propietario, no se copia al repo).
```
