#!/usr/bin/env bash
# Build only the pinned parser, its utilities and the host adapter (Linux).
set -euo pipefail
: "${ESDE:?set ESDE to the ES-DE source checkout}"
: "${PUGIXML:?set PUGIXML to the pugixml source checkout}"
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# Export the exact trees. Do not include local edits or untracked headers.
git -C "$ESDE" archive 0b2897d7d266607cf239138e0a374a4f69a814ed \
    es-core/src external/glm/glm external/utfcpp/source themes | tar -x -C "$tmp"
git -C "$PUGIXML" archive ee86beb30e4973f5feffe3ce63bfa4fbadf72f38 src | tar -x -C "$tmp"
core="$tmp/es-core/src"
flags=$(pkg-config --cflags freetype2 harfbuzz sdl2 icu-i18n icu-uc)
libs=$(pkg-config --libs icu-i18n icu-uc)
# Section GC drops unused ES-DE platform/GUI entry points. No app, graphics
# context or emulated content is required, even when inspecting real themes.
"${CXX:-c++}" -std=c++17 -O1 -ffunction-sections -fdata-sections -fno-access-control \
    -I"$core" -I"$tmp/external/glm" -I"$tmp/external/utfcpp/source" -I"$tmp/src" $flags \
    tools/theme-oracle/main.cpp "$core"/{ThemeData,Log,resources/ResourceManager,utils/{FileSystemUtil,StringUtil}}.cpp \
    "$tmp/src/pugixml.cpp" -Wl,--gc-sections $libs -o "$tmp/oracle"
export ESDE_ORACLE="$tmp/oracle"
mkdir "$tmp/schema"
printf '%s' '<themeCapabilities/>' > "$tmp/schema/capabilities.xml"
"$ESDE_ORACLE" --fixture > "$tmp/schema/theme.xml"
for theme in "$tmp/schema" "$tmp"/themes/*-es-de "${THEME:-}"; do
    if [[ -n "$theme" ]]; then
        THEME="$(realpath "$theme")" cargo test --locked --release -p retroflux-theme --lib \
            oracle::differential -- --ignored --exact --nocapture
    fi
done
