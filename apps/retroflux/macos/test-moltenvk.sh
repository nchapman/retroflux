#!/bin/sh
# Cargo runner: test the real CLI and window harness in a relocatable app layout,
# without signing, third-party cores or a developer's Vulkan environment.
set -eu
built=$(dirname "$(dirname "$1")")
cd "$(dirname "$0")/../../.."
stage=$(mktemp -d "$built/bundle.XXXXXX")
trap 'rm -rf "$stage"' EXIT
contents=$stage/Retroflux.app/Contents
mkdir -p "$contents/MacOS" "$contents/Resources" "$contents/Frameworks/Cores" "$stage/home"
sh apps/retroflux/macos/moltenvk.sh "$stage"
grep -q 'END OF TERMS AND CONDITIONS' "$contents/Resources/MoltenVK.txt"
grep -q 'Randolph Voorhies' "$contents/Resources/MoltenVK.txt"
cp "$built/retroflux" "$contents/MacOS/retroflux"
core=$contents/Frameworks/Cores/retroflux_pulse_libretro.dylib
cp "$built/libretroflux_pulse_libretro.dylib" "$core"
run() {
    env -i PATH=/usr/bin:/bin HOME="$stage/home" "$contents/MacOS/retroflux" run \
        --headless --core "$core" --frames 3 --hw-render vulkan --compatibility-report
}
run > "$stage/report" 2>&1 || { cat "$stage/report" >&2; exit 1; }
grep -F 'GET_HW_RENDER_INTERFACE (0x10029): true=1 false=0' "$stage/report"
grep -F 'Transfer: 0 GPU frames, 3 readbacks,' "$stage/report"

cp "$1" "$contents/MacOS/hardware_macos"
shift
env -i PATH=/usr/bin:/bin HOME="$stage/home" "$contents/MacOS/hardware_macos" "$@"

# A working system install must not mask a broken bundled driver. Replace the
# file, not its contents: dyld can still have the original mapped.
rm "$contents/Frameworks/libMoltenVK.dylib"
printf 'invalid\n' > "$contents/Frameworks/libMoltenVK.dylib"
run > "$stage/report" 2>&1 || :
grep -qF 'loading bundled Vulkan' "$stage/report"
grep -F 'SET_HW_RENDER (0xe): true=0 false=1' "$stage/report"
