#!/bin/sh
# Run the real host against stock AArch64 ALSA, without any sound device.
set -eu
runtime=$PWD/target/rg40xxv/runtime
app=${1:?expected an AArch64 executable}
sdl=${2:?expected the SDK SDL2 library}
pulse=${3:?expected the AArch64 Pulse library}

# A bare null PCM accepts float, bypassing the format discovery that failed
# on stock firmware. Force integer negotiation before discarding samples.
config=$(mktemp)
trap 'rm -f "$config"' EXIT
printf '%s\n' 'pcm.!default { type linear slave { pcm { type null } format S16_LE } }' >"$config"
status=0
output=$(timeout 45s bwrap --unshare-all --die-with-parent --new-session --clearenv --chdir / \
    --ro-bind /usr/lib /usr/lib --ro-bind /lib64 /lib64 --ro-bind "$(command -v qemu-aarch64)" /qemu \
    --ro-bind "$runtime" /arm --ro-bind "$sdl" /sdl/libSDL2-2.0.so.0 \
    --tmpfs /tmp --dev /dev --proc /proc --ro-bind "$config" /alsa.conf --ro-bind "$app" /app \
    --ro-bind "$pulse" /Cores/retroflux_pulse_libretro.so \
    --ro-bind "$runtime/ld-linux-aarch64.so.1" /lib/ld-linux-aarch64.so.1 \
    /qemu -cpu cortex-a53 -E LD_BIND_NOW=1 -E RETROFLUX_LAUNCH_LOG=1 -E ALSA_CONFIG_PATH=/alsa.conf \
    -E LD_LIBRARY_PATH=/arm:/sdl /app --smoke 2>&1) || status=$?
printf '%s\n' "$output"
[ "$status" -eq 0 ] || exit "$status"
# --smoke deliberately succeeds when audio is unavailable.
case $output in
    *'audio unavailable'*|*'audio failed'*) exit 1 ;;
    *'audio ready'*) ;;
    *) echo 'No audio startup diagnostic' >&2; exit 1 ;;
esac
