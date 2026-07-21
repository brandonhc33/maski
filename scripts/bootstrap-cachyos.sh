#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"
accept_rvm_gpl=0
model_variant="fp32"

usage() {
  cat <<'MSG'
Uso:
  ./scripts/bootstrap-cachyos.sh [--accept-rvm-gpl] [fp16|fp32]

Opciones:
  --accept-rvm-gpl  Acepta GPL-3.0 y descarga Robust Video Matting.
  fp32              Modelo compatible con CPU (predeterminado).
  fp16              Modelo para el backend nativo CUDA.
  -h, --help        Muestra esta ayuda.

Sin --accept-rvm-gpl se instala el entorno, pero no se descarga ningún modelo.
MSG
}

while (($# > 0)); do
  case "$1" in
    --accept-rvm-gpl)
      accept_rvm_gpl=1
      ;;
    fp16|fp32)
      model_variant="$1"
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'Argumento desconocido: %s\n\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

cd "$repo_root"

"${script_dir}/setup-cachyos.sh"

if ! command -v mise >/dev/null 2>&1; then
  cat >&2 <<'MSG'

No se encontró mise. Instálalo y vuelve a ejecutar este script:
  https://mise.jdx.dev/getting-started.html
MSG
  exit 1
fi

printf '\n==> Instalando las versiones de Node.js y Rust\n'
mise install

printf '\n==> Instalando dependencias JavaScript\n'
mise exec -- npm install

if ((accept_rvm_gpl == 1)); then
  printf '\n==> Descargando el modelo RVM %s bajo GPL-3.0\n' "$model_variant"
  MASKI_ACCEPT_RVM_GPL=1 "${script_dir}/download-rvm-model.sh" "$model_variant"
else
  cat <<'MSG'

==> Modelo omitido porque no se aceptó GPL-3.0.
    Para descargar RVM después:
    MASKI_ACCEPT_RVM_GPL=1 ./scripts/download-rvm-model.sh fp32
MSG
fi

printf '\n==> Verificando el entorno\n'
"${script_dir}/check-system.sh"

cat <<'MSG'

Preparación terminada.

Siguiente:
  sudo ./scripts/load-virtual-camera.sh
  npm run tauri:dev
MSG
