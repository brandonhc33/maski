# Distribución de Maski

Maski admite dos flujos distintos:

- **Instalación local:** compila el código actual para el mismo equipo y permite
  reinstalarlo después de cada cambio.
- **GitHub Releases:** genera instaladores versionados para compartir sin subir
  `target/`, `node_modules/`, modelos ONNX ni binarios al historial de Git.

## Instalar, actualizar y desinstalar localmente

Desde el repositorio:

```bash
npm run install:local
```

Para actualizar esa instalación después de modificar el código, ejecuta el
mismo comando. Los datos de usuario se mantienen fuera del ejecutable.

La desinstalación normal conserva perfiles, fondos, preferencias y modelos:

```bash
npm run uninstall:local
```

Para eliminar también esos datos, el script pide escribir `ELIMINAR`:

```bash
npm run uninstall:local -- --purge
```

En una automatización se puede omitir la pregunta con `--purge --yes`. La
configuración del módulo de cámara virtual es independiente; se quita con:

```bash
sudo ./scripts/uninstall-virtual-camera-autoload.sh
```

## Publicar un instalable en GitHub

El workflow `.github/workflows/release.yml` se ejecuta al subir una etiqueta
que comience con `v`. Compila en Ubuntu 22.04 y crea un borrador de GitHub
Release con dos archivos:

- `.deb`, apropiado para Ubuntu, Debian y derivados compatibles.
- `.AppImage`, portátil para distribuciones Linux compatibles.

Antes de publicar, la versión debe coincidir en estos tres archivos:

- `package.json`
- `Cargo.toml`, dentro de `[workspace.package]`
- `src-tauri/tauri.conf.json`

Ejemplo para la versión `0.1.0`:

```bash
git add .
git commit -m "release: 0.1.0"
git tag v0.1.0
git push origin main
git push origin v0.1.0
```

Cuando termine la acción, abre **Releases** en GitHub, revisa el borrador y
publícalo. Los usuarios podrán descargar el instalador sin clonar el código.

No conviene agregar los instaladores generados al repositorio: GitHub Releases
los aloja por versión y `.gitignore` ya excluye `.AppImage`, `.deb` y `.rpm`.

## Experiencia para quien lo instala

En Ubuntu o Debian, el `.deb` se instala desde el explorador de archivos o con:

```bash
sudo apt install ./Maski_*.deb
```

Y se desinstala con:

```bash
sudo apt remove maski
```

El AppImage no modifica el sistema. Se marca como ejecutable y se abre:

```bash
chmod +x Maski_*.AppImage
./Maski_*.AppImage
```

Para desinstalarlo basta con eliminar ese archivo. Los datos de Maski se
mantienen en los directorios XDG hasta que el usuario decida borrarlos.

En ambos casos, la cámara virtual requiere V4L2 y `v4l2loopback`. FFmpeg es
opcional: la captura MJPEG/YUYV y la salida funcionan directamente en Rust.
Si la captura directa no puede iniciarse o necesita otro formato, como H264,
Maski intenta el respaldo y avisa si FFmpeg no está instalado o en `PATH`.
Los modelos no se incluyen en el paquete: la interfaz muestra el botón de
descarga solamente cuando faltan y solicita aceptar la licencia correspondiente.

El `.deb` declara `ffmpeg`, `v4l-utils` y `v4l2loopback-dkms` como paquetes
recomendados, por lo que los gestores APT suelen instalarlos junto con Maski.
FFmpeg permanece recomendado para disponer del respaldo; su ausencia no
impide iniciar una captura directa. Los scripts de preparación también lo
instalan por conveniencia.
El AppImage no puede instalar un módulo del kernel: en ese caso el usuario debe
preparar `v4l2loopback` con el gestor de paquetes de su distribución.

## Actualizaciones

Cada etiqueta crea una nueva versión instalable. Por ahora la actualización es
manual: se descarga el nuevo `.deb` o AppImage desde Releases y se reemplaza la
versión anterior. La instalación local se actualiza con
`npm run install:local`.

Un actualizador automático puede añadirse después con el plugin updater de
Tauri. Para distribuirlo de forma segura requiere claves de firma, publicar el
manifiesto de actualización y conservar la clave privada fuera de Git.
