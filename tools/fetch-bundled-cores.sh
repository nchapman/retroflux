#!/bin/sh
# Fetch every emulator that ships in an app: Retroflux's own from their latest
# releases and the rest from libretro's nightly builds. Nightlies move, so two
# builds of the app can contain different ones. The hashes printed say which.
set -eu

usage='Usage: fetch-bundled-cores.sh android-arm64|macos-arm64 NEW_DIRECTORY'
target=${1:?$usage}
out=${2:?$usage}
case $target in
    android-arm64) nightly=android/latest/arm64-v8a suffix=_libretro_android.so ;;
    macos-arm64) nightly=apple/osx/arm64/latest suffix=_libretro.dylib ;;
    *) echo "No bundled emulators for $target. $usage" >&2; exit 1 ;;
esac
own='gb gba genesis nes p8 psx snes'
others=$(cat crates/retroflux-frontend/src/emulators/third_party.txt)
mkdir "$out"
tmp=$(mktemp -d "$out/.fetch.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

get() {
    curl -fsSL --retry 3 --connect-timeout 20 -o "$2" "$1" || { echo "Cannot fetch $1" >&2; return 1; }
}
own() {
    releases=https://github.com/nchapman/retroflux-$1/releases/latest/download
    dir=$tmp/own-$1
    mkdir "$dir"
    get "$releases/SHA256SUMS" "$dir/SHA256SUMS" || return 1
    line=$(grep -- "-$target\.zip\$" "$dir/SHA256SUMS") || { echo "No $target build of $1" >&2; return 1; }
    get "$releases/${line##* }" "$dir/${line##* }" || return 1
    (cd "$dir" && printf '%s\n' "$line" | shasum -a 256 -c - >/dev/null) || return 1
    unzip -qoj "$dir/${line##* }" "*$suffix" -d "$out"
}
other() {
    get "https://buildbot.libretro.com/nightly/$nightly/$1$suffix.zip" "$tmp/$1.zip" || return 1
    unzip -qoj "$tmp/$1.zip" "$1$suffix" -d "$out"
}

jobs=
for id in $own; do own "$id" & jobs="$jobs $!"; done
for id in $others; do other "$id" & jobs="$jobs $!"; done
failed=
for job in $jobs; do wait "$job" || failed=1; done
[ -z "$failed" ] || { echo 'Some emulators are missing; the app was not built' >&2; exit 1; }
(cd "$out" && shasum -a 256 -- *"$suffix")
