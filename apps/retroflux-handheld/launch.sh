#!/bin/sh
# LessUI supplies paths, device identification and log redirection.
set -eu
if [ "${LESSUI_DEVICE:-}" != brick ]; then
    echo 'Retroflux requires a TrimUI Brick.' >&2
    exit 1
fi
cd "$(dirname "$0")"
exec ./retroflux-handheld --lessui
