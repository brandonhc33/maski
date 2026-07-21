#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
data_home="${XDG_DATA_HOME:-${HOME}/.local/share}"
install_dir="${data_home}/maski"
bin_dir="${HOME}/.local/bin"
applications_dir="${data_home}/applications"
icon_dir="${data_home}/icons/hicolor/128x128/apps"

cd "$repo_dir"

printf '\n==> Compilando Maski para este equipo\n'
npm install
npm run build
cargo build --release --bin maski-app --features tauri/custom-protocol

mkdir -p "$install_dir" "$bin_dir" "$applications_dir" "$icon_dir"
install -m 755 "$repo_dir/target/release/maski-app" "$install_dir/maski"
ln -sfn "$install_dir/maski" "$bin_dir/maski"
install -m 644 "$repo_dir/src-tauri/icons/128x128.png" "$icon_dir/maski.png"
sed "s|@MASKI_EXEC@|$install_dir/maski|g" \
  "$repo_dir/packaging/maski.desktop.in" > "$applications_dir/maski.desktop"

command -v update-desktop-database >/dev/null 2>&1 \
  && update-desktop-database "$applications_dir" >/dev/null 2>&1 \
  || true

cat <<MSG

Maski quedó instalado correctamente.

  Aplicación: $install_dir/maski
  Comando:    $bin_dir/maski

Para actualizar después de cambiar el código, vuelve a ejecutar:
  ./scripts/install-local.sh

Los perfiles, fondos y modelos se guardan fuera del ejecutable y no se eliminan al actualizar.
Si aún no configuraste la cámara virtual, ejecuta una vez:
  sudo ./scripts/install-virtual-camera-autoload.sh
MSG
