#!/bin/sh
# Install only the build's Pulse and explicitly supplied compatible libraries.
# Neither a direct build nor a pak may inherit cores from a previous build.
set -eu

out=${1:?expected the directory containing the executable}
pulse=retroflux_pulse_libretro.so
source=${2:-$out/lib$pulse}
dest=$out/Cores
fail() {
    echo "Refusing to stage $dest: $1" >&2
    exit 1
}
# macOS install uses -T for metadata tags, not for a file destination.
# All existing destinations are checked as regular files before installation.
case $(uname -s) in
    Darwin)
        links() { /usr/bin/stat -f %l "$1"; }
        stage() (
            # Publish by rename. Never open a destination through a symlink.
            tmp=$(mktemp -d "$dest/.stage.XXXXXX")
            trap 'rm -rf "$tmp"' EXIT
            /usr/bin/install -m 755 "$1" "$tmp/core"
            [ ! -L "$2" ] && [ ! -d "$2" ] || fail "invalid destination: $2"
            /bin/mv -fh "$tmp/core" "$2"
        )
        ;;
    *)
        links() { stat -c %h "$1"; }
        stage() { install -T -m 755 "$1" "$2"; }
        ;;
esac
[ -f "$source" ] && [ ! -L "$source" ] || fail "missing or symlinked Pulse: $source"
[ ! -L "$dest" ] || fail 'symlinked directory'
mkdir -p "$dest"
set --
if [ -n "${RETROFLUX_HANDHELD_CORES:-}" ]; then
    [ -d "$RETROFLUX_HANDHELD_CORES" ] || fail 'invalid RETROFLUX_HANDHELD_CORES directory'
    for id in gb gba nes snes md genesis psx p8 pico; do
        name=retroflux_${id}_libretro.so
        file=$RETROFLUX_HANDHELD_CORES/$name
        [ ! -L "$file" ] || fail "symlinked core: $file"
        if [ -f "$file" ]; then
            set -- "$@" "$name"
        fi
    done
fi
# Refuse unrequested files (including dotfiles), subdirectories and symlinks.
for file in "$dest"/* "$dest"/.[!.]* "$dest"/..?*; do
    [ ! -L "$file" ] || fail "symlinked destination: $file"
    [ -e "$file" ] || continue
    [ -f "$file" ] || fail "unexpected directory or special file: $file"
    [ "$(links "$file")" = 1 ] || fail "hard-linked destination: $file"
    for name in "$pulse" "$@"; do
        [ "$file" != "$dest/$name" ] || continue 2
    done
    fail "unexpected file: $file; set aside the output directory and retry"
done
stage "$source" "$dest/$pulse"
for name in "$@"; do
    stage "$RETROFLUX_HANDHELD_CORES/$name" "$dest/$name"
done
