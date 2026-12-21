#!/usr/bin/env bash
# Headless ES-DE gamelist and media differential (Linux).
set -euo pipefail
: "${ESDE:?set ESDE to the ES-DE source checkout}"
: "${PUGIXML:?set PUGIXML to the pugixml source checkout}"
cd "$(dirname "$0")/../.."
python3 -B tools/generate_library_systems.py --check "$ESDE"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
git -C "$ESDE" archive 0b2897d7d266607cf239138e0a374a4f69a814ed \
    es-app/src es-core/src external/glm/glm external/utfcpp/source \
    resources/systems/unix/es_systems.xml | tar -x -C "$tmp"
git -C "$PUGIXML" archive ee86beb30e4973f5feffe3ce63bfa4fbadf72f38 src | tar -x -C "$tmp"
app="$tmp/es-app/src"
core="$tmp/es-core/src"
cflags=$(pkg-config --cflags freetype2 harfbuzz sdl2 icu-i18n icu-uc)
ldflags=$(pkg-config --libs icu-i18n icu-uc)
read -r -a flags <<< "$cflags"
read -r -a libs <<< "$ldflags"
# Compile these definitions verbatim without the rest of SystemData.cpp (UI,
# theme loading and emulator configuration). No local copy of the scanner.
sed -n '/^bool SystemData::populateFolder(/,/^}/p;
        /^std::vector<std::string> readList(/,/^}/p;
        /^std::string SystemData::getGamelistPath(/,/^}/p' "$app/SystemData.cpp" > "$tmp/discovery.inc"
# The app headers include UI types. Drop unused code rather than linking SDL.
"${CXX:-c++}" -std=c++17 -include tools/library-oracle/headless.h -O1 -ffunction-sections -fdata-sections \
    -I"$tmp" -I"$app" -I"$core" -I"$tmp/external/glm" -I"$tmp/external/utfcpp/source" -I"$tmp/src" "${flags[@]}" \
    tools/library-oracle/main.cpp "$app"/{FileData,FileSorts,GamelistFileParser,MetaData}.cpp \
    "$core"/{Log,utils/{FileSystemUtil,StringUtil}}.cpp "$tmp/src/pugixml.cpp" \
    -Wl,--gc-sections "${libs[@]}" -o "$tmp/oracle"
ESDE_LIBRARY_SYSTEMS="$tmp/resources/systems/unix/es_systems.xml" \
ESDE_LIBRARY_ORACLE="$tmp/oracle" cargo test --locked --release -p retroflux-library \
    --test oracle -- --ignored --nocapture
