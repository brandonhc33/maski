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
