#!/usr/bin/env bash
set -euo pipefail

printf '\n==> Instalando dependencias de Maski para Ubuntu/Debian\n'

sudo apt update
sudo apt install -y \
  libwebkit2gtk-4.1-dev \
  build-essential \
  curl \
  wget \
  file \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libpipewire-0.3-dev \
  libspa-0.2-dev \
  v4l2loopback-dkms \
  v4l-utils \
  ffmpeg \
  jq \
  clang \
  cmake \
  pkg-config

cat <<'MSG'

Dependencias instaladas.

Siguiente:
  mise install
  npm install
  sudo ./scripts/load-virtual-camera.sh
  npm run tauri:dev
MSG
