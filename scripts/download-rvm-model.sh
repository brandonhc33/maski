#!/usr/bin/env bash
set -euo pipefail

variant="${1:-fp32}"
case "$variant" in
  fp32) model_id="rvm-mobilenetv3-fp32" ;;
  fp16) model_id="rvm-mobilenetv3-fp16" ;;
  *)
    echo "Uso: $0 [fp16|fp32]" >&2
    exit 2
    ;;
esac

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
"$script_dir/manage-models.sh" download "$model_id"
"$script_dir/manage-models.sh" activate "$model_id"
