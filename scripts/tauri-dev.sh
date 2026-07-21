#!/usr/bin/env bash
set -euo pipefail

# WebKitGTK can hit a Wayland protocol error on KDE/KWin. Use the available
# XWayland backend there and disable DMA-BUF rendering, which also avoids GBM
# buffer allocation failures on affected drivers.
if [[ "${XDG_SESSION_TYPE:-}" == "wayland" && "${XDG_CURRENT_DESKTOP:-}" == *KDE* ]]; then
  export GDK_BACKEND="${GDK_BACKEND:-x11}"
  export WEBKIT_DISABLE_DMABUF_RENDERER="${WEBKIT_DISABLE_DMABUF_RENDERER:-1}"
fi

exec tauri dev "$@"
