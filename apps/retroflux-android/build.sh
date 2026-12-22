#!/bin/sh
# NativeActivity needs only a manifest, resources and the Rust shared library.
set -eu

app=apps/retroflux-android
out=target/android
target=aarch64-linux-android
sdk=${ANDROID_HOME:?Set ANDROID_HOME to an Android SDK}
ndk=${ANDROID_NDK_HOME:-$sdk/ndk/26.1.10909125}
case $(uname -s) in
    Linux) host=linux-x86_64 ;;
    Darwin) host=darwin-x86_64 ;;
    *) echo 'Use Linux or macOS to build the Android app' >&2; exit 1 ;;
esac
bin=$ndk/toolchains/llvm/prebuilt/$host/bin
export CC_aarch64_linux_android="$bin/$target"26-clang
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS='-C link-arg=-Wl,-z,max-page-size=16384'

# Usage: build.sh [check] [nintendo]. Never opt in via an ambient setting.
check=false
if [ "${1:-}" = check ]; then
    check=true
    shift
fi
case "$#:${1:-}" in
    0:) ;;
    1:nintendo|1:full) set -- --features "$1" ;; # full exists only in private archives
    *) echo 'Usage: build.sh [check] [nintendo]' >&2; exit 1 ;;
esac
if "$check"; then
    exec cargo clippy --locked --target "$target" --release -p retroflux-android "$@" -- -D warnings
fi
cargo build --locked --release --target "$target" -p retroflux-android "$@"
mkdir -p "$out/lib/arm64-v8a"
lib=libretroflux_android.so
"$bin/llvm-strip" -o "$out/lib/arm64-v8a/$lib" "${CARGO_TARGET_DIR:-target}/$target/release/$lib"
aapt2 compile --dir "$app/res" -o "$out/resources.zip"
aapt2 link --manifest "$app/AndroidManifest.xml" -I "$sdk/platforms/${ANDROID_PLATFORM:-android-31}/android.jar" \
    -o "$out/base.apk" "$out/resources.zip"
jar uf "$out/base.apk" -C "$out" "lib/arm64-v8a/$lib"
zipalign -f 4 "$out/base.apk" "$out/aligned.apk"

# Local development only. Keep a stable signing identity across cargo clean.
keys=${XDG_DATA_HOME:-$HOME/.local/share}/retroflux
key=$keys/android-debug.p12
if [ ! -f "$key" ]; then
    (umask 077; mkdir -p "$keys"; keytool -genkeypair -keystore "$key" -storetype PKCS12 \
        -alias androiddebugkey -storepass android -keyalg RSA -keysize 2048 \
        -validity 10000 -dname 'CN=Retroflux Local Development')
fi
apksigner sign --ks "$key" --ks-pass pass:android --out "$out/retroflux.apk" "$out/aligned.apk"
apksigner verify "$out/retroflux.apk"
echo "$out/retroflux.apk"
