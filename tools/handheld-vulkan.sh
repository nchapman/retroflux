#!/bin/sh
# Exercise the installed-core lookup without replacing a developer's staged core.
set -eu
out=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')/release
cargo build --release --locked -p retroflux-handheld --features handheld
tmp=$(mktemp -d "$out/handheld.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/Cores"
RETROFLUX_RENDERER=vulkan cargo test --locked --release -p retroflux-handheld --features parity \
    restore_prefers_the_actual_library -- --ignored --nocapture
# Older loaders only honor VK_ICD_FILENAMES.
VK_ICD_FILENAMES="$tmp/missing.json" VK_DRIVER_FILES="$tmp/missing.json" RETROFLUX_RENDERER=vulkan \
    cargo test --locked --release -p retroflux-handheld --features parity \
    fallback_updates_launch_preference -- --ignored --nocapture
cp "$out/retroflux-handheld" "$tmp/"

stage() {
    python3 -B tools/sdk_cargo.py build --release --locked -p retroflux-pulse-libretro --features "$1"
    cp "$out/libretroflux_pulse_libretro.so" "$tmp/Cores/retroflux_pulse_libretro.so"
}

probe() {
    echo "Library: $1; expected session: $2"
    log=$tmp/session.log
    RETROFLUX_RENDERER=$1 "$tmp/retroflux-handheld" "${3:---probe}" 2>"$log" || { cat "$log" >&2; exit 1; }
    cat "$log" >&2
    grep -qx "Retroflux session: $2" "$log"
    grep -qx 'Retroflux: library driver restored' "$log"
    grep -qx "Retroflux library: $1" "$log"
}

# Opposite preferences exercise both kinds of switch. Without an ICD the
# Vulkan-only build must be allowed to supply pixels instead of hardware.
stage gles
probe vulkan 'shared GLES'
probe gles 'offscreen GLES' --probe-offscreen
stage vulkan
probe gles 'native Vulkan'
VK_ICD_FILENAMES="$tmp/missing.json" VK_DRIVER_FILES="$tmp/missing.json" probe gles software --probe-software
stage gles,vulkan
probe gles 'shared GLES'
probe vulkan 'native Vulkan'
stage ''
probe vulkan software --probe-software
