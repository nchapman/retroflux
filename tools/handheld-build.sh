#!/bin/sh
# From the workspace root on x86_64 Linux: mise run handheld:build -- brick
# Requires rustup target add aarch64-unknown-linux-gnu, pkg-config, Docker for
# the initial SDK extraction, and qemu-aarch64 for smoke.
set -eu

usage() {
    echo 'Usage: sh tools/handheld-build.sh build <brick|alsa> | check | smoke | package | audio' >&2
    exit 2
}

mode=${1:-}
case $mode in
    build)
        [ "$#" -eq 2 ] || usage
        case $2 in brick|alsa) variant=$2 ;; *) usage ;; esac
        ;;
    check|smoke|package|audio)
        [ "$#" -eq 1 ] || usage
        variant=brick
        ;;
    *) usage ;;
esac

# Keep Cargo outputs separate: the builds require different ALSA imports.
out=target/$variant
target=aarch64-unknown-linux-gnu
app=retroflux-handheld
digest=e8ccd1d9356b796125406b7c8ac76e78ee08e5641b52ce8dec498fba89a908b8
image=ghcr.io/lessui-hq/union-tg5040-toolchain@sha256:$digest
sdk=$PWD/target/brick/sdk-$digest
if [ "$variant" = alsa ]; then
    runtime=${RETROFLUX_ALSA_RUNTIME-"$PWD/$out/runtime"}
    case $runtime in
        /*) ;;
        *) echo 'RETROFLUX_ALSA_RUNTIME must be an absolute directory path' >&2; exit 1 ;;
    esac
    for tool in bwrap qemu-aarch64 timeout readelf; do
        command -v "$tool" >/dev/null || { echo "Missing $tool for versioned ALSA build" >&2; exit 1; }
    done
    for lib in libasound.so.2 libc.so.6 libm.so.6 ld-linux-aarch64.so.1 libpthread.so.0 libdl.so.2 libgcc_s.so.1; do
        if ! LC_ALL=C readelf -h "$runtime/$lib" | grep -q 'Machine:.*AArch64'; then
            echo "Expected AArch64 runtime file $runtime/$lib (see docs/handheld.md)" >&2
            exit 1
        fi
    done
fi

# Copy only the relocatable toolchain. Never run the image or mount the checkout.
if [ ! -d "$sdk" ]; then
    mkdir -p "${sdk%/*}"
    (
        tmp=$(mktemp -d "${sdk%/*}/sdk.XXXXXXXX")
        container=
        trap 'rm -rf "$tmp"; if [ -n "$container" ]; then docker rm "$container" >/dev/null; fi' EXIT
        container=$(docker create --platform linux/amd64 "$image" /bin/true)
        docker cp "$container:/opt/aarch64-linux-gnu/." "$tmp"
        mv -T "$tmp" "$sdk"
    )
fi

prefix=$sdk/bin/aarch64-linux-gnu
sysroot=$("$prefix-gcc" -print-sysroot)
export CC_aarch64_unknown_linux_gnu="$prefix-gcc"
export AR_aarch64_unknown_linux_gnu="$prefix-ar"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$prefix-gcc"
export PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu="$sysroot"
export PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu="$sysroot/usr/lib/pkgconfig"
export PKG_CONFIG_PATH_aarch64_unknown_linux_gnu=''

set -- --locked --release --target "$target" --target-dir "$out/cargo"
if [ "$mode" = audio ]; then
    app=handheld-audio
    set -- "$@" -p retroflux-audio --example "$app"
    binary=examples/$app
else
    set -- "$@" -p "$app" --features handheld
    if [ "$mode" = check ]; then
        exec cargo clippy "$@" --all-targets -- -D warnings
    fi
    set -- "$@" --bin "$app"
    binary=$app
fi

# The SDK's old GNU ld doesn't understand Rust's AArch64 GNU property notes.
# Keep GCC's sysroot and startup files, but have it invoke Rust's bundled LLD.
mkdir -p "$out/linker"
ln -sf "$(rustc --print target-libdir)/../bin/rust-lld" "$out/linker/ld"
set -- "$@" -- -C "link-arg=-B$PWD/$out/linker" -C strip=symbols
if [ "$mode" != audio ]; then
    python3 -B tools/sdk_cargo.py rustc --locked --release --target "$target" --target-dir "$PWD/$out/cargo" \
        -p retroflux-pulse-libretro --features gles,vulkan --lib -- -C "link-arg=-B$PWD/$out/linker" -C strip=symbols
    sh tools/handheld-cores.sh "$out" "$out/cargo/$target/release/libretroflux_pulse_libretro.so"
fi
if [ "$variant" = alsa ]; then
    # Unversioned imports can bind to legacy ALSA functions. Link against
    # the target ABI, with no runtime search path in the app.
    link=$(mktemp -d "$out/link.XXXXXXXX")
    trap 'rm -rf "$link"' EXIT
    ln -s "$runtime/libasound.so.2" "$link/libasound.so"
    # ALSA itself may depend on a newer glibc than the SDK. Check transitive
    # symbols with the real loader and LD_BIND_NOW below, not the SDK libc.
    cargo rustc "$@" -L "native=$PWD/$link" -C link-arg=-Wl,--allow-shlib-undefined
    exe=$out/cargo/$target/release/$binary
    if ! "$prefix-readelf" -W --dyn-syms "$exe" | grep -q 'snd_pcm_hw_params_get_channels_min@ALSA_0\.9\.0rc4 '; then
        echo 'Expected versioned ALSA channel queries in the AArch64 executable' >&2
        exit 1
    fi
    sh tools/test-alsa-audio.sh "$exe" "$sysroot/usr/lib/libSDL2-2.0.so.0" "$out/Cores/retroflux_pulse_libretro.so" "$runtime"
else
    cargo rustc "$@"
fi
cp "$out/cargo/$target/release/$binary" "$out/$app"
echo "$out/$app"

if [ "$mode" = package ]; then
    exec sh tools/handheld-package.sh "$out"
fi

if [ "$mode" = smoke ]; then
    # Prefer the loader's glibc 2.28 over older glibc fragments beside SDL2 and ALSA.
    exec qemu-aarch64 -cpu cortex-a53 -L "$sysroot" \
        -E LD_LIBRARY_PATH=/lib64:/usr/lib64:/usr/lib -E LD_BIND_NOW=1 -E ALSA_CONFIG_PATH=/dev/null "$out/$app" --smoke
fi
