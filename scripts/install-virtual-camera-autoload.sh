#!/usr/bin/env bash
set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
  echo "Ejecuta con sudo: sudo $0" >&2
  exit 1
fi

video_nr="${MASKI_VIDEO_NR:-10}"
label="${MASKI_VIRTUAL_CAMERA_LABEL:-Maski Virtual Camera}"

cat > /etc/modules-load.d/maski.conf <<CONF
v4l2loopback
CONF

cat > /etc/modprobe.d/maski.conf <<CONF
options v4l2loopback devices=1 exclusive_caps=1 max_buffers=4 video_nr=${video_nr} card_label="${label}"
CONF

owner="${SUDO_USER:-}"
if [[ -n "$owner" ]] && getent group video >/dev/null 2>&1; then
  usermod -aG video "$owner"
  echo "Usuario $owner agregado al grupo video. Debe cerrar sesión y volver a entrar."
fi

modprobe -r v4l2loopback 2>/dev/null || true
modprobe v4l2loopback

echo "Autocarga instalada. Cámara esperada: /dev/video${video_nr}"
