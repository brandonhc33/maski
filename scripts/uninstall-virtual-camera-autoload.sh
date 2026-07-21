#!/usr/bin/env bash
set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
  echo "Ejecuta con sudo: sudo $0" >&2
  exit 1
fi

rm -f /etc/modules-load.d/maski.conf /etc/modprobe.d/maski.conf
modprobe -r v4l2loopback 2>/dev/null || true
echo "Configuración de autocarga eliminada."
