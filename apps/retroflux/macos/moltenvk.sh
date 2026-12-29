#!/bin/sh
# Stage only the public-API dylib and its notices, before signing the app.
set -eu
stage=${1:?Expected a fresh app staging directory}
contents=$stage/Retroflux.app/Contents
archive=$stage/MoltenVK-macos.tar
version=v1.4.2
sha256=f95765a6229cb7b915990a2890ce12ebe36a730b021545d3d52ae69ce4c4024e
curl -fsSL --retry 3 --connect-timeout 20 -o "$archive" \
    "https://github.com/KhronosGroup/MoltenVK/releases/download/$version/MoltenVK-macos.tar"
printf '%s  %s\n' "$sha256" "$archive" | shasum -a 256 -c -

lib=$contents/Frameworks/libMoltenVK.dylib
notices=$contents/Resources/MoltenVK.txt
tar -xOf "$archive" MoltenVK/MoltenVK/dynamic/dylib/macOS/libMoltenVK.dylib > "$lib"
lipo "$lib" -verify_arch "$(uname -m)"
cp apps/retroflux/macos/MoltenVK-notices.txt "$notices"
tar -xOf "$archive" MoltenVK/LICENSE >> "$notices"
