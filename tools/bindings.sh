#!/bin/sh
set -eu
cd crates/retroflux-libretro-sys
expected=469b0fbe2919ca9f5372b48a94ff8af51f70ee00c364798ec70670ecf6b7f9da
if command -v sha256sum >/dev/null; then
    printf '%s  libretro.h\n' "$expected" | sha256sum -c -
else
    printf '%s  libretro.h\n' "$expected" | shasum -a 256 -c -
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
bindgen libretro.h --allowlist-function 'retro_.*' --allowlist-var RETRO_API_VERSION --allowlist-var RETRO_MEMORY_SAVE_RAM \
    --allowlist-type 'retro_core_option(s_intl|s_v2_intl|_display)' --allowlist-var RETRO_NUM_CORE_OPTION_VALUES_MAX \
    --allowlist-var 'RETRO_ENVIRONMENT_(GET_CORE_OPTIONS_VERSION|SET_CORE_OPTIONS(_INTL|_V2|_V2_INTL|_DISPLAY)?|SET_VARIABLE)' \
    --allowlist-type 'retro_(variable|pixel_format)' --no-prepend-enum-name \
    --allowlist-var 'RETRO_ENVIRONMENT_(GET_CAN_DUPE|SHUTDOWN|SET_PERFORMANCE_LEVEL|GET_SYSTEM_DIRECTORY|SET_PIXEL_FORMAT|GET_VARIABLE|SET_VARIABLES|GET_VARIABLE_UPDATE|SET_SUPPORT_NO_GAME|GET_SAVE_DIRECTORY|SET_SYSTEM_AV_INFO|SET_GEOMETRY)' \
    --allowlist-var 'RETRO_ENVIRONMENT_SET_SERIALIZATION_QUIRKS(_2)?' --allowlist-var 'RETRO_SERIALIZATION_QUIRK_.*' \
    --allowlist-var 'RETRO_DEVICE_(JOYPAD|MOUSE|KEYBOARD|LIGHTGUN|ANALOG|POINTER)' \
    --no-layout-tests --no-doc-comments --rust-target 1.85 --rust-edition 2024 \
    --dynamic-loading Exports --dynamic-link-require-all --output "$tmp/raw.rs"

# Keep bindgen's signatures, not its loader: the adapter owns the handle and errors.
awk '
    /^impl Exports / { found = 1; exit }
    /__library: ::libloading::Library,/ { next }
    { print }
    END { if (!found) exit 1 }
' "$tmp/raw.rs" > "$tmp/bindings.rs"

case "${1:-}" in
    generate) cp "$tmp/bindings.rs" src/bindings.rs ;;
    check)
        diff -u src/bindings.rs "$tmp/bindings.rs"
        "${CC:-cc}" -std=c11 -I. layout.c -o "$tmp/layout"
        "$tmp/layout" > "$tmp/assertions.rs"
        rustc --edition=2024 --crate-type lib --emit metadata "$tmp/assertions.rs" -o "$tmp/layout.rmeta"
        ;;
    *) echo 'expected generate or check' >&2; exit 1 ;;
esac
