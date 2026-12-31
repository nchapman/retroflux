#!/bin/sh
# Caller holds the graphics lock. Exercise the compiled player with GLES-only Pulse.
set -eu
export MESA_GLES_VERSION_OVERRIDE=2.0
python3 -B tools/sdk_cargo.py build --release --locked -p retroflux-pulse-libretro --features gles
timeout -k 5s 600s cargo test --release --locked -p retroflux --test hardware_bench \
    compiled_pulse_linux_gles -- --ignored --exact --nocapture
