#!/usr/bin/env bash
set -euo pipefail

printf '\n==> Instalando dependencias de Maski para CachyOS/Arch\n'

sudo pacman -S --needed \
  base-devel \
  webkit2gtk-4.1 \
  curl \
  wget \
  file \
  openssl \
  appmenu-gtk-module \
  libappindicator-gtk3 \
  librsvg \
  libpipewire \
  v4l2loopback-dkms \
  v4l-utils \
  ffmpeg \
  jq \
  clang \
  cmake \
  pkgconf

kernel_release="$(uname -r)"
if [[ "$kernel_release" == *cachyos* ]]; then
  printf '\n==> Verifica que los headers coincidan con tu kernel: %s\n' "$kernel_release"
  printf '    Paquetes habituales: linux-cachyos-headers o linux-cachyos-lts-headers\n'
fi

cat <<'MSG'

Dependencias instaladas.

Siguiente:
  mise install
  npm install
  sudo ./scripts/load-virtual-camera.sh
  npm run tauri:dev
MSG
