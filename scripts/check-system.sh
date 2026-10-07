#!/usr/bin/env bash
set -u

ok='[OK]'
warn='[--]'
fail='[X]'

check_command() {
  local command="$1"
  local label="$2"
  local missing="${3:-$fail}"
  if command -v "$command" >/dev/null 2>&1; then
    printf '%s %-22s %s\n' "$ok" "$label" "$(command -v "$command")"
  else
    printf '%s %-22s no encontrado\n' "$missing" "$label"
  fi
}

echo "Maski system check"
echo "Kernel: $(uname -r)"
echo

check_command node "Node.js"
check_command npm "npm"
check_command rustc "Rust"
check_command cargo "Cargo"
check_command v4l2-ctl "v4l-utils"
check_command ffmpeg "FFmpeg (opcional)" "$warn"
check_command nvidia-smi "NVIDIA"

cuda_libraries="$(ldconfig -p 2>/dev/null || true)"
if [[ "$cuda_libraries" == *libcudart.so* && "$cuda_libraries" == *libcublas.so* && "$cuda_libraries" == *libcudnn.so* ]]; then
  echo "$ok CUDA para ONNX Runtime disponible"
elif command -v nvidia-smi >/dev/null 2>&1; then
  echo "$warn GPU NVIDIA detectada, pero faltan CUDA Toolkit/cuBLAS/cuDNN; Maski usará CPU"
fi

echo
if lsmod | grep -q '^v4l2loopback'; then
  echo "$ok v4l2loopback cargado"
else
  echo "$warn v4l2loopback no está cargado"
fi

if [[ -d /sys/class/video4linux ]]; then
  echo
  echo "Dispositivos V4L2:"
  for path in /sys/class/video4linux/video*; do
    [[ -e "$path" ]] || continue
    id="$(basename "$path")"
    name="$(cat "$path/name" 2>/dev/null || echo desconocido)"
    echo "  /dev/$id — $name"
  done
else
  echo "$warn no existen dispositivos V4L2"
fi

echo
if [[ -f models/model.onnx ]]; then
  echo "$ok Modelo: models/model.onnx"
else
  echo "$warn Falta models/model.onnx"
fi

if [[ -x scripts/manage-models.sh ]]; then
  echo
  scripts/manage-models.sh verify
fi
