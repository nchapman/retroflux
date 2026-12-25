#!/bin/sh
# Caller holds the graphics lock. Only load the release artifacts built here.
set -eu
out=${CARGO_TARGET_DIR:-target}/release
core=$out/libretroflux_pulse_libretro.so
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo build --release --locked -p retroflux-lab -p retroflux-pulse-libretro
cp "$core" "$work/software.so"
for tier in 2.0 3.0 3.1 3.2 mixed; do
    unset MESA_GLES_VERSION_OVERRIDE
    case "$tier" in
        2.0) features=gles ;;
        3.0) features=gles30 ;;
        3.1) features=gles31 ;;
        3.2) features=gles32 ;;
        mixed) features=gl,vulkan,gles30,gles31,gles32 ;;
    esac
    # Restrict Mesa to each minimum in turn, never force a higher version.
    case "$tier" in
        2.0|3.0|3.1) export MESA_GLES_VERSION_OVERRIDE=$tier ;;
    esac
    cargo build --release --locked -p retroflux-pulse-libretro --features "$features"
    timeout -k 5s 600s cargo test --release --locked -p retroflux-pulse-libretro --features "$features" \
        --test graphics -- --ignored --nocapture --test-threads=1
    if test "$tier" = mixed; then continue; fi
    timeout -k 5s 600s cargo test --release --locked -p retroflux-libretro --features gles --lib \
        gles::tests -- --include-ignored --nocapture --test-threads=1
    # This runs two real Lab workers. A perfect pixel match alone could be a
    # software fallback, so also require Pulse's actual GLES renderer at reset.
    if ! timeout -k 5s 60s "$out/retroflux-lab" diff --reference "$work/software.so" --candidate "$core" \
        --frames 20 --compare video,audio,av,save 2>"$work/worker.log"; then
        tail -40 "$work/worker.log" >&2
        exit 1
    fi
    grep -F "Pulse GLES $tier: actual $tier," "$work/worker.log"
    if test "$tier" = 2.0; then
        MESA_GL_VERSION_OVERRIDE=2.1 VK_DRIVER_FILES=/dev/null \
            timeout -k 5s 600s cargo test --release --locked -p retroflux-libretro --features gles --lib \
            auto_prefers_available_gles -- --ignored --nocapture
        timeout -k 5s 600s cargo test --release --locked -p retroflux --test hardware_bench \
            compiled_pulse_linux_gles -- --ignored --exact --nocapture
    fi
done
