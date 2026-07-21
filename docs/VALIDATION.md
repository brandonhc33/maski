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
