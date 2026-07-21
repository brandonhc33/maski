#!/usr/bin/env bash
set -euo pipefail

if command -v mise >/dev/null 2>&1; then
  exec mise exec -- npm run tauri:dev
fi

exec npm run tauri:dev
