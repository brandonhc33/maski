#!/usr/bin/env bash
set -euo pipefail

if lsmod | grep -q '^v4l2loopback'; then
  modprobe -r v4l2loopback
  echo "v4l2loopback descargado."
else
  echo "v4l2loopback no estaba cargado."
fi
