#!/usr/bin/env bash
set -euo pipefail

video_nr="${MASKI_VIDEO_NR:-10}"
label="${MASKI_VIRTUAL_CAMERA_LABEL:-Maski Virtual Camera}"

if lsmod | grep -q '^v4l2loopback'; then
  echo "v4l2loopback ya está cargado."
else
  modprobe v4l2loopback \
    devices=1 \
    exclusive_caps=1 \
    max_buffers=4 \
    video_nr="$video_nr" \
    card_label="$label"
fi

sleep 0.5

if [[ -e "/dev/video${video_nr}" ]]; then
  echo "Cámara virtual lista: /dev/video${video_nr} (${label})"
  v4l2-ctl --device="/dev/video${video_nr}" --all 2>/dev/null | head -n 20 || true
else
  echo "No apareció /dev/video${video_nr}. Revisa los headers del kernel y DKMS." >&2
  exit 1
fi
