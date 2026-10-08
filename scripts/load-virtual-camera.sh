#!/usr/bin/env bash
set -euo pipefail

video_nr="${MASKI_VIDEO_NR:-10}"
label="${MASKI_VIRTUAL_CAMERA_LABEL:-Maski Virtual Camera}"
reload=false
if [[ "${1:-}" == "--reload" ]]; then
  reload=true
fi

# Maski publica sólo en el dispositivo cuyo nombre coincide exactamente.
find_device() {
  local name
  for name in /sys/class/video4linux/video*/name; do
    [[ -e "$name" ]] || continue
    if [[ "$(<"$name")" == "$label" ]]; then
      echo "/dev/$(basename "$(dirname "$name")")"
      return 0
    fi
  done
  return 1
}

if lsmod | grep -q '^v4l2loopback'; then
  if $reload; then
    # Elimina también las demás cámaras de v4l2loopback (OBS u otras).
    if ! modprobe -r v4l2loopback; then
      echo "No se pudo descargar v4l2loopback: cierra las aplicaciones que usan cámaras virtuales." >&2
      exit 1
    fi
  elif device="$(find_device)"; then
    echo "v4l2loopback ya está cargado con ${device} (${label})."
  else
    echo "v4l2loopback está cargado sin «${label}» (otra aplicación lo cargó con otras opciones)." >&2
    echo "Ejecuta: sudo $0 --reload  (elimina también las demás cámaras de v4l2loopback)" >&2
    exit 1
  fi
fi

if ! lsmod | grep -q '^v4l2loopback'; then
  modprobe v4l2loopback \
    devices=1 \
    exclusive_caps=1 \
    max_buffers=4 \
    video_nr="$video_nr" \
    card_label="$label"
  sleep 0.5
fi

if ! device="$(find_device)"; then
  echo "No apareció «${label}». Revisa los headers del kernel y DKMS." >&2
  exit 1
fi
echo "Cámara virtual lista: ${device} (${label})"

# Con exclusive_caps=1 nunca se anuncian captura y salida a la vez; Chrome,
# Meet y Discord ignoran la cámara si las anuncia juntas.
caps="$(v4l2-ctl --device="$device" --info 2>/dev/null | sed -n '/Device Caps/,$p' || true)"
if grep -q 'Video Capture' <<<"$caps" && grep -q 'Video Output' <<<"$caps"; then
  echo "Aviso: ${device} no usa exclusive_caps=1; los navegadores no la mostrarán." >&2
  echo "Ejecuta: sudo $0 --reload" >&2
  exit 1
fi
