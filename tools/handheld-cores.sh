#!/bin/sh
# Install only the build's Pulse and explicitly supplied compatible libraries.
# A pak must not silently pick up other files from a previous build.
set -eu

out=${1:?expected the directory containing the executable}
pulse=retroflux_pulse_libretro.so
source=${2:-$out/lib$pulse}
mode=${3:-build}
dest=$out/Cores
fail() {
    echo "Refusing to stage $dest: $1" >&2
    exit 1
}
[ -f "$source" ] && [ ! -L "$source" ] || fail "missing or symlinked Pulse: $source"
[ ! -L "$dest" ] || fail 'symlinked directory'
mkdir -p "$dest"
set --
if [ -n "${RETROFLUX_HANDHELD_CORES:-}" ]; then
    [ -d "$RETROFLUX_HANDHELD_CORES" ] || fail 'invalid RETROFLUX_HANDHELD_CORES directory'
    for id in gb gba nes snes genesis psx pico; do
        name=retroflux_${id}_libretro.so
        file=$RETROFLUX_HANDHELD_CORES/$name
        [ ! -L "$file" ] || fail "symlinked core: $file"
        if [ -f "$file" ]; then
            set -- "$@" "$name"
        fi
    done
fi
if [ "$mode" = package ]; then
    # Refuse unrequested files (including dotfiles), subdirectories and symlinks.
    for file in "$dest"/* "$dest"/.[!.]* "$dest"/..?*; do
        [ ! -L "$file" ] || fail "symlinked destination: $file"
        [ -e "$file" ] || continue
        [ -f "$file" ] || fail "unexpected directory or special file: $file"
        for name in "$pulse" "$@"; do
            [ "$file" != "$dest/$name" ] || continue 2
        done
        fail 'move the existing pak aside and retry'
    done
fi
install -T -m 755 "$source" "$dest/$pulse"
for name in "$@"; do
    install -T -m 755 "$RETROFLUX_HANDHELD_CORES/$name" "$dest/$name"
done
