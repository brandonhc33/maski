#!/usr/bin/env bash
set -euo pipefail

purge=false
assume_yes=false

usage() {
  cat <<'EOF'
Uso: ./scripts/uninstall-local.sh [--purge] [--yes]

Desinstala la copia local de Maski instalada con install-local.sh.

  --purge  Elimina también perfiles, fondos importados y modelos descargados.
  --yes    Confirma --purge sin preguntar (útil para automatización).
  -h       Muestra esta ayuda.

Sin --purge, los datos personales de Maski se conservan.
EOF
}

while (($# > 0)); do
  case "$1" in
    --purge)
      purge=true
      ;;
    --yes)
      assume_yes=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'Opción desconocida: %s\n\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

if [[ -z "${HOME:-}" || "$HOME" == "/" ]]; then
  echo "No se pudo determinar un HOME seguro; no se eliminó nada." >&2
  exit 1
fi

data_home="${XDG_DATA_HOME:-${HOME}/.local/share}"
config_home="${XDG_CONFIG_HOME:-${HOME}/.config}"
install_dir="${data_home}/maski"
installed_binary="${install_dir}/maski"
command_path="${HOME}/.local/bin/maski"
desktop_file="${data_home}/applications/maski.desktop"
icon_file="${data_home}/icons/hicolor/128x128/apps/maski.png"
app_data_dir="${data_home}/cl.brandonhc.maski"
app_config_dir="${config_home}/cl.brandonhc.maski"
autostart_file="${config_home}/autostart/maski.desktop"

# Sólo quitamos el enlace si aún apunta a la instalación que administra este script.
if [[ -L "$command_path" ]]; then
  command_target="$(readlink -f -- "$command_path" 2>/dev/null || true)"
  if [[ "$command_target" == "$installed_binary" ]]; then
    rm -f -- "$command_path"
  else
    echo "Aviso: $command_path apunta a otra ubicación; se conservó."
  fi
elif [[ -e "$command_path" ]]; then
  echo "Aviso: $command_path no es un enlace administrado por Maski; se conservó."
fi

# El autoarranque sólo se quita si abre esta instalación, como lo escribe Maski.
if [[ -f "$autostart_file" ]]; then
  if grep -qxF -- "Exec=\"${installed_binary}\" --bandeja" "$autostart_file"; then
    rm -f -- "$autostart_file"
  else
    echo "Aviso: $autostart_file abre otro ejecutable de Maski; se conservó."
  fi
fi

rm -f -- "$installed_binary" "$desktop_file" "$icon_file"
rmdir -- "$install_dir" 2>/dev/null || true

command -v update-desktop-database >/dev/null 2>&1 \
  && update-desktop-database "${data_home}/applications" >/dev/null 2>&1 \
  || true

if [[ "$purge" == true ]]; then
  if [[ "$assume_yes" != true ]]; then
    if [[ ! -t 0 ]]; then
      echo "--purge necesita confirmación interactiva o la opción --yes." >&2
      exit 1
    fi

    cat <<EOF

Esto eliminará definitivamente:
  $app_data_dir
  $app_config_dir

Incluye perfiles, fondos importados, preferencias y modelos descargados.
EOF
    read -r -p 'Escribe ELIMINAR para continuar: ' confirmation
    if [[ "$confirmation" != "ELIMINAR" ]]; then
      echo "Los datos se conservaron."
      purge=false
    fi
  fi

  if [[ "$purge" == true ]]; then
    for target in "$app_data_dir" "$app_config_dir"; do
      case "$target" in
        "${data_home}/cl.brandonhc.maski"|"${config_home}/cl.brandonhc.maski")
          rm -rf -- "$target"
          ;;
        *)
          echo "Ruta de datos inesperada; se canceló el borrado: $target" >&2
          exit 1
          ;;
      esac
    done
    echo "Maski y sus datos locales fueron eliminados."
  fi
else
  echo "Maski fue desinstalado. Los perfiles, fondos y modelos se conservaron."
fi

if [[ -e /etc/modules-load.d/maski.conf || -e /etc/modprobe.d/maski.conf ]]; then
  cat <<EOF

La configuración del dispositivo de cámara virtual sigue instalada.
Para quitarla también, ejecuta desde el repositorio:
  sudo ./scripts/uninstall-virtual-camera-autoload.sh
EOF
fi
