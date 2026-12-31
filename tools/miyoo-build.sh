#!/bin/sh
# Linux host: rustup target add armv7-unknown-linux-gnueabihf, Clang/LLD,
# llvm-ar, Docker for initial SDK extraction, qemu-arm for smoke. Only
# smoke --compare also needs the host SDL 1.2 development package.
set -eu

usage() {
    echo 'Usage: sh tools/miyoo-build.sh sdk | build | smoke [--compare] | package' >&2
    exit 2
}

mode=${1:-}
case $mode in sdk|build|package|smoke) ;; *) usage ;; esac
compare=false
if [ "$mode" = smoke ] && [ "$#" -eq 2 ] && [ "$2" = --compare ]; then
    compare=true
else
    [ "$#" -eq 1 ] || usage
fi

out=target/miyoo
target=armv7-unknown-linux-gnueabihf
app=retroflux-miyoo
digest=5cb41af18e558c3098153c12e677cb3f23966c037a8414e20923cab6877e8b4b
image=ghcr.io/lessui-hq/union-miyoomini-toolchain@sha256:$digest
sdk=$PWD/$out/sdk-$digest
sysroot=$sdk/arm-linux-gnueabihf/libc

# The image contains an AArch64-hosted GCC. Extract its libraries and
# headers without running the image or mounting the checkout.
if [ ! -d "$sdk" ]; then
    mkdir -p "$out"
    (
        tmp=$(mktemp -d "$out/sdk.XXXXXXXX")
        container=
        trap 'rm -rf "$tmp"; if [ -n "$container" ]; then docker rm "$container" >/dev/null; fi' EXIT
        container=$(docker create --platform linux/arm64 "$image" /bin/true)
        docker cp "$container:/opt/miyoomini-toolchain/." "$tmp"
        mv -T "$tmp" "$sdk"
    )
fi

if [ "$mode" = sdk ]; then
    printf '%s\n' "$sdk"
    exit 0
fi

export CC_armv7_unknown_linux_gnueabihf=clang
export AR_armv7_unknown_linux_gnueabihf=llvm-ar
export CFLAGS_armv7_unknown_linux_gnueabihf="--sysroot=$sysroot -mcpu=cortex-a7"
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=clang
export CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUSTFLAGS="-C target-cpu=cortex-a7 -C strip=symbols \
-C link-arg=--target=arm-linux-gnueabihf -C link-arg=--sysroot=$sysroot \
-C link-arg=--gcc-toolchain=$sdk -C link-arg=-fuse-ld=lld"

set -- --locked --release -p retroflux-handheld --bin "$app" --features miyoo --target-dir "$out/cargo"
cargo build "$@" --target "$target"
python3 -B tools/sdk_cargo.py build --locked --release -p retroflux-pulse-libretro --target-dir "$PWD/$out/cargo" --target "$target"
sh tools/handheld-cores.sh "$out" "$out/cargo/$target/release/libretroflux_pulse_libretro.so"
cp "$out/cargo/$target/release/$app" "$out/$app"
echo "$out/$app"
[ "$mode" != build ] || exit 0

pak=$(sh tools/handheld-package.sh "$out" miyoomini)
echo "$pak"
[ "$mode" = smoke ] || exit 0

if "$compare"; then
    cargo build "$@"
    python3 -B tools/sdk_cargo.py build --locked --release -p retroflux-pulse-libretro --target-dir "$PWD/$out/cargo"
    RETROFLUX_HANDHELD_CORES='' sh tools/handheld-cores.sh "$out/cargo/release"
    captures=$(mktemp -d "$PWD/$out/captures.XXXXXXXX")
    trap 'rm -rf "$captures"' EXIT
fi

export SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy LD_BIND_NOW=1
clang --target=arm-linux-gnueabihf --sysroot="$sysroot" --gcc-toolchain="$sdk" \
    -mcpu=cortex-a7 -fuse-ld=lld -rdynamic -Wall -Werror \
    apps/retroflux-handheld/src/miyoo/video_test.c -o "$out/video-test" -lSDL -ldl
for scenario in focus close flip; do
    qemu-arm -cpu cortex-a7 -L "$sysroot" -E LD_LIBRARY_PATH=/lib:/usr/lib "$out/video-test" "$scenario"
done
for flag in --smoke --smoke-560p --smoke-onion; do
    if "$compare"; then
        export RETROFLUX_CAPTURE="$captures/arm$flag.raw"
    fi
    qemu-arm -cpu cortex-a7 -L "$sysroot" -E LD_LIBRARY_PATH=/lib:/usr/lib "$pak/$app" "$flag"
    if "$compare"; then
        native=$captures/native$flag.raw
        RETROFLUX_CAPTURE="$native" "$out/cargo/release/$app" "$flag"
        if [ ! -s "$RETROFLUX_CAPTURE" ] || [ ! -s "$native" ]; then
            echo "Missing or empty $flag capture" >&2
            exit 1
        fi
        cmp "$RETROFLUX_CAPTURE" "$native"
        echo "$flag: ARM and native captures match"
    fi
done
