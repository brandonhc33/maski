#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
registry="$repo_dir/models/registry.json"
action="${1:-list}"
model_id="${2:-}"

require_license_acceptance() {
  if [[ "${MASKI_ACCEPT_RVM_GPL:-0}" != "1" ]]; then
    printf '%s\n' \
      "Los modelos RVM se publican bajo GPL-3.0." \
      "Lee docs/MODELS.md y vuelve a ejecutar con:" \
      "  MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh $action $model_id" >&2
    exit 2
  fi
}

model_field() {
  jq -er --arg id "$model_id" '.models[] | select(.id == $id) | .'"$1" "$registry"
}

case "$action" in
  list)
    jq -r '.models[] | [.id, .recommendedFor, .file] | @tsv' "$registry"
    ;;
  download)
    require_license_acceptance
    filename="$(model_field file)"
    url="$(model_field downloadUrl)"
    expected_size="$(model_field sizeBytes)"
    expected_sha256="$(model_field sha256)"
    mkdir -p "$repo_dir/models"
    destination="$repo_dir/models/$filename"
    temporary="$destination.part"
    curl --fail --location --progress-bar "$url" --output "$temporary"
    actual_size="$(stat -c '%s' "$temporary")"
    if [[ "$actual_size" != "$expected_size" ]]; then
      rm -f "$temporary"
      echo "Tamaño inesperado para $filename: $actual_size (esperado $expected_size)" >&2
      exit 1
    fi
    actual_sha256="$(sha256sum "$temporary" | awk '{print $1}')"
    if [[ "$actual_sha256" != "$expected_sha256" ]]; then
      rm -f "$temporary"
      echo "SHA-256 inválido para $filename" >&2
      exit 1
    fi
    mv "$temporary" "$destination"
    echo "Descargado: $destination"
    ;;
  activate)
    require_license_acceptance
    filename="$(model_field file)"
    if [[ ! -f "$repo_dir/models/$filename" ]]; then
      echo "Primero descarga el modelo: ./scripts/manage-models.sh download $model_id" >&2
      exit 1
    fi
    ln -sfn "$filename" "$repo_dir/models/model.onnx"
    jq --arg id "$model_id" '.models[] | select(.id == $id)' "$registry" > "$repo_dir/models/model.json"
    echo "Modelo activo: $model_id"
    ;;
  verify)
    failed=0
    while IFS=$'\t' read -r id filename expected_size expected_sha256; do
      path="$repo_dir/models/$filename"
      if [[ ! -f "$path" ]]; then
        printf 'FALTA\t%s\t%s\n' "$id" "$filename"
      elif [[ "$(stat -c '%s' "$path")" != "$expected_size" ]]; then
        printf 'INVÁLIDO\t%s\t%s\n' "$id" "$filename"
        failed=1
      elif [[ "$(sha256sum "$path" | awk '{print $1}')" != "$expected_sha256" ]]; then
        printf 'SHA-256 INVÁLIDO\t%s\t%s\n' "$id" "$filename"
        failed=1
      else
        printf 'OK\t%s\t%s\n' "$id" "$filename"
      fi
    done < <(jq -r '.models[] | [.id, .file, (.sizeBytes | tostring), .sha256] | @tsv' "$registry")
    exit "$failed"
    ;;
  *)
    echo "Uso: $0 list | download <id> | activate <id> | verify" >&2
    exit 2
    ;;
esac
