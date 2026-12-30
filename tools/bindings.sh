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
bindgen libretro.h --allowlist-function 'retro_.*' --allowlist-var RETRO_API_VERSION \
    --allowlist-var 'RETRO_MEMORY_(SAVE_RAM|RTC|SYSTEM_RAM|VIDEO_RAM)' --allowlist-var 'RETRO_REGION_.*' \
    --allowlist-var 'RETRO_DEVICE_(NONE|MASK|ID_JOYPAD_MASK|JOYPAD|MOUSE|KEYBOARD|LIGHTGUN|ANALOG|POINTER)' \
    --allowlist-var 'RETRO_ENVIRONMENT_.*' --allowlist-var 'RETRO_SERIALIZATION_QUIRK_.*' \
    --allowlist-type 'retro_core_option(s_intl|s_v2_intl|_display|s_update_display_callback)' --allowlist-var RETRO_NUM_CORE_OPTION_VALUES_MAX \
    --allowlist-type 'retro_(variable|pixel_format|av_enable_flags|savestate_context|language|message|message_ext|log_callback|log_level)' \
    --allowlist-type 'retro_(frame_time_callback|input_descriptor|controller_description|controller_info|rumble_interface)' \
    --allowlist-type 'retro_(audio_buffer_status_callback|game_info_ext|system_content_info_override)' \
    --allowlist-type 'retro_memory_map' --allowlist-var 'RETRO_MEMDESC_.*' \
    --allowlist-type 'retro_subsystem_info' \
    --allowlist-type 'retro_disk_control(_ext)?_callback' \
    --allowlist-type 'retro_(perf_callback|throttle_state|execution_phase)' --allowlist-var 'RETRO_(SIMD|THROTTLE)_.*' \
    --allowlist-type 'retro_hw_render_callback' \
    --no-prepend-enum-name --no-layout-tests --no-doc-comments --rust-target 1.85 --rust-edition 2024 \
    --dynamic-loading Exports --dynamic-link-require-all --output "$tmp/raw.rs"

# Keep bindgen's signatures, not its loader: the adapter owns the handle and errors.
awk '
    /^impl Exports / { found = 1; exit }
    /__library: ::libloading::Library,/ { next }
    { print }
    END { if (!found) exit 1 }
' "$tmp/raw.rs" > "$tmp/bindings.rs"

# Match the full command, including the experimental bit. For equal values,
# the header lists the deprecated directory alias before its replacement.
cat >> "$tmp/bindings.rs" <<'EOF'

/// Returns the public constant name without `RETRO_ENVIRONMENT_`.
pub fn environment_name(cmd: u32) -> Option<&'static str> {
    match cmd {
EOF
awk '
    /^pub const RETRO_ENVIRONMENT_/ {
        if ($4 != "u32" || $6 !~ /^[0-9]+;$/) exit 1
        if (!($6 in names)) values[++count] = $6
        sub(/:$/, "", $3)
        names[$6] = $3
    }
    END {
        if (!count) exit 1
        for (i = 1; i <= count; i++) {
            name = names[values[i]]
            short_name = name
            sub(/^RETRO_ENVIRONMENT_/, "", short_name)
            printf "        %s => Some(\"%s\"),\n", name, short_name
        }
        print "        _ => None,\n    }\n}"
    }
' "$tmp/raw.rs" >> "$tmp/bindings.rs"
rustfmt --edition 2024 "$tmp/bindings.rs"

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
