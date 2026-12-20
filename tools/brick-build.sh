#!/bin/sh
# From the workspace root on x86_64 Linux: mise exec -- sh tools/brick-build.sh build
# Requires rustup target add aarch64-unknown-linux-gnu, pkg-config, Docker for
# the initial SDK extraction, and qemu-aarch64 for smoke.
set -eu

case ${1:-} in
    build|check|smoke|package|audio) mode=$1 ;;
    *) echo 'Usage: sh tools/brick-build.sh build|check|smoke|package|audio' >&2; exit 2 ;;
esac

out=target/brick
target=aarch64-unknown-linux-gnu
app=retroflux-brick
digest=e8ccd1d9356b796125406b7c8ac76e78ee08e5641b52ce8dec498fba89a908b8
image=ghcr.io/lessui-hq/union-tg5040-toolchain@sha256:$digest
sdk=$PWD/$out/sdk-$digest

# Copy only the relocatable toolchain. Never run the image or mount the checkout.
if [ ! -d "$sdk" ]; then
    mkdir -p "$out"
    (
        tmp=$(mktemp -d "$out/sdk.XXXXXXXX")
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
    app=brick-audio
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
cargo rustc "$@" -- -C "link-arg=-B$PWD/$out/linker" -C strip=symbols
cp "$out/cargo/$target/release/$binary" "$out/$app"
echo "$out/$app"

if [ "$mode" = package ]; then
    # Only stage a shell entry point and the stripped binary. Never package
    # the simulated card, game data, SDK libraries or machine-specific paths.
    pak=Tools/tg5040/Retroflux.pak
    mkdir -p "$out/$pak"
    install -m 755 apps/retroflux-brick/launch.sh "$out/$pak/launch.sh"
    install -m 755 "$out/$app" "$out/$pak/$app"
    echo "$out/$pak"
fi

if [ "$mode" = smoke ]; then
    # Prefer the loader's glibc 2.28 over older glibc fragments beside SDL2 and ALSA.
    exec qemu-aarch64 -cpu cortex-a53 -L "$sysroot" \
        -E LD_LIBRARY_PATH=/lib64:/usr/lib64:/usr/lib -E LD_BIND_NOW=1 -E ALSA_CONFIG_PATH=/dev/null "$out/$app" --smoke
fi
