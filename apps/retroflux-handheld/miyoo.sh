#!/bin/sh
# LessUI supplies the panel variant, paths and model-specific audio setup.
set -eu
if [ "${LESSUI_PLATFORM:-}" != miyoomini ]; then
    echo 'Retroflux requires the LessUI miyoomini platform.' >&2
    exit 1
fi
export GFX_FLIPWAIT=1 GFX_BLOCKING=1 SDL_HIDE_BATTERY=1
cd "$(dirname "$0")"
exec ./retroflux-miyoo --lessui
