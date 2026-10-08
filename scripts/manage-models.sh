#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
registry="$repo_dir/models/registry.json"
action="${1:-list}"
model_id="${2:-}"

# RVM se publica bajo GPL-3.0 y requiere aceptación explícita.
require_license_acceptance() {
  if [[ "$(model_field license)" == GPL-* && "${MASKI_ACCEPT_RVM_GPL:-0}" != "1" ]]; then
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

# Archivos instalados: el ONNX o, en modelos publicados como ZIP, cada
# archivo declarado. Columnas: ruta en el ZIP, archivo, tamaño, SHA-256.
installed_files() {
  jq -r --arg id "$1" '.models[] | select(.id == $id)
    | if .archive then .archive.files[] | [.path, .file, (.sizeBytes | tostring), .sha256]
      else ["-", .file, (.sizeBytes | tostring), .sha256] end | @tsv' "$registry"
}

check_file() {
  local path="$1" expected_size="$2" expected_sha256="$3"
  [[ -f "$path" && "$(stat -c '%s' "$path")" == "$expected_size" \
    && "$(sha256sum "$path" | awk '{print $1}')" == "$expected_sha256" ]]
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
    if [[ "$(jq -r --arg id "$model_id" '.models[] | select(.id == $id) | has("archive")' "$registry")" == "true" ]]; then
      extract_dir="$(mktemp -d)"
      trap 'rm -rf "$extract_dir"' EXIT
      unzip -q "$temporary" -d "$extract_dir"
      rm -f "$temporary"
      while IFS=$'\t' read -r archive_path file expected_size expected_sha256; do
        if ! check_file "$extract_dir/$archive_path" "$expected_size" "$expected_sha256"; then
          echo "SHA-256 o tamaño inválido para $archive_path" >&2
          exit 1
        fi
      done < <(installed_files "$model_id")
      while IFS=$'\t' read -r archive_path file _ _; do
        mv "$extract_dir/$archive_path" "$repo_dir/models/$file"
      done < <(installed_files "$model_id")
    else
      mv "$temporary" "$destination"
    fi
    echo "Descargado: $destination"
    ;;
  activate)
    require_license_acceptance
    filename="$(model_field file)"
    while IFS=$'\t' read -r _ file _ _; do
      if [[ ! -f "$repo_dir/models/$file" ]]; then
        echo "Primero descarga el modelo: ./scripts/manage-models.sh download $model_id" >&2
        exit 1
      fi
    done < <(installed_files "$model_id")
    ln -sfn "$filename" "$repo_dir/models/model.onnx"
    jq --arg id "$model_id" '.models[] | select(.id == $id)' "$registry" > "$repo_dir/models/model.json"
    echo "Modelo activo: $model_id"
    ;;
  verify)
    failed=0
    for id in $(jq -r '.models[].id' "$registry"); do
      while IFS=$'\t' read -r _ filename expected_size expected_sha256; do
        path="$repo_dir/models/$filename"
        if [[ ! -f "$path" ]]; then
          printf 'FALTA\t%s\t%s\n' "$id" "$filename"
        elif ! check_file "$path" "$expected_size" "$expected_sha256"; then
          printf 'INVÁLIDO\t%s\t%s\n' "$id" "$filename"
          failed=1
        else
          printf 'OK\t%s\t%s\n' "$id" "$filename"
        fi
      done < <(installed_files "$id")
    done
    exit "$failed"
    ;;
  *)
    echo "Uso: $0 list | download <id> | activate <id> | verify" >&2
    exit 2
    ;;
esac
