#!/bin/sh
# Stage the official universal release privately. Never install or launch it.
set -eu
if [ "$(uname -sm)" != 'Darwin arm64' ]; then
    echo 'Oracle capture requires macOS ARM64' >&2
    exit 1
fi
out=target/oracle
mkdir -p "$out"
cd "$out"
verify() {
    printf '%s  %s\n' ed90b54434a2899de0ddbfed59f335255fb462c8691bd970a1a761ebb5656d65 "$1/Contents/MacOS/RetroArch" | shasum -a 256 -c -
    codesign --verify --strict --deep "$1"
    lipo -verify_arch arm64 "$1/Contents/MacOS/RetroArch"
}
if [ -e RetroArch.app ]; then
    verify RetroArch.app
    exit 0
fi
stage=$(mktemp -d "$PWD/fetch.XXXXXX")
mount=$stage/image
mkdir "$mount"
cleanup() {
    # Never traverse a mounted image on a failed detach.
    if [ -n "${mounted:-}" ]; then hdiutil detach "$mount" || return; fi
    rm -rf "$stage"
}
trap cleanup EXIT
curl -q -fsSL --proto '=https' --connect-timeout 15 --max-time 600 \
    -o "$stage/release.dmg" \
    https://buildbot.libretro.com/stable/1.22.2/apple/osx/universal/RetroArch_Metal.dmg
printf '%s  %s\n' 81b79121ba26d539064ae13b4d0419a120c3d165afbe656cf5f5412b15fdb434 "$stage/release.dmg" | shasum -a 256 -c -
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$stage/release.dmg"
mounted=yes
ditto "$mount/RetroArch.app" "$stage/RetroArch.app"
verify "$stage/RetroArch.app"
mv "$stage/RetroArch.app" RetroArch.app
