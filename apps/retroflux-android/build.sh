#!/bin/sh
# Package the host with the bundled emulators. A core passed as an argument
# replaces the bundled one with the same name.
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
platform=$sdk/platforms/${ANDROID_PLATFORM:-android-31}/android.jar
bin=$ndk/toolchains/llvm/prebuilt/$host/bin
export CC_aarch64_linux_android="$bin/$target"26-clang
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS='-C link-arg=-Wl,-z,max-page-size=16384'

if [ "${1:-}" = check ]; then
    [ "$#" -eq 1 ] || { echo 'Usage: build.sh check' >&2; exit 1; }
    cargo clippy --locked --target "$target" --release -p retroflux-android -- -D warnings
    exec python3 -B tools/sdk_cargo.py clippy --locked --target "$target" --release \
        -p retroflux-pulse-libretro -- -D warnings
fi

# Use a fresh staging directory: a previous build never authorizes a core.
mkdir -p "$out"
stage=$(mktemp -d "$out/apk.XXXXXX")
trap 'rm -rf "$stage"' EXIT
libs=$stage/lib/arm64-v8a
mkdir -p "$libs"
check_libraries() {
    if "$strict"; then set -- --require-16k "$@"; fi
    python3 -B tools/check_android_libraries.py "$@"
}
add_core() {
    core=$1
    name=${core##*/}
    case "$name" in
        lib*_libretro.so) ;;
        *_libretro_android.so) name=lib${name%_android.so}.so ;;
        *) echo "Expected an Android libretro core, got: $core" >&2; exit 1 ;;
    esac
    case "$name" in
        *[!a-z0-9_.]*|libretroflux_pulse_libretro.so) echo "Invalid or reserved core: $name" >&2; exit 1 ;;
    esac
    if [ -e "$libs/$name" ]; then
        [ "${2:-}" != bundled ] || return 0
        echo "Duplicate core: $name" >&2; exit 1
    fi
    cp "$core" "$libs/$name"
    check_libraries "$libs/$name"
}
strict=false
unsigned=
vendored=false
if [ "${1:-}" = --vendored-release ]; then
    vendored=true
    shift
    set -- --unsigned-release "$@"
fi
if [ "${1:-}" = --unsigned-release ]; then
    [ "$#" -eq 4 ] && [ -n "$4" ] || { echo 'Use mise run android:release' >&2; exit 1; }
    strict=true
    version=$2
    code=$3
    unsigned=$4
    shift 4
elif [ "${1:-}" = --require-16k ]; then
    strict=true
    shift
fi
for core do add_core "$core"; done
sh tools/fetch-bundled-cores.sh android-arm64 "$stage/bundled"
for core in "$stage"/bundled/*; do add_core "$core" bundled; done

cargo build --locked --release --target "$target" -p retroflux-android
if "$vendored"; then
    # The source archive contains the complete SDK workspace alongside vendor/.
    cargo build --frozen --manifest-path sdk/Cargo.toml --target-dir "${CARGO_TARGET_DIR:-target}" \
        --release --target "$target" -p retroflux-pulse-libretro
else
    python3 -B tools/sdk_cargo.py build --locked --release --target "$target" -p retroflux-pulse-libretro
fi
for lib in libretroflux_android.so libretroflux_pulse_libretro.so; do
    "$bin/llvm-strip" -o "$libs/$lib" "${CARGO_TARGET_DIR:-target}/$target/release/$lib"
done
check_libraries "$libs/libretroflux_android.so" "$libs/libretroflux_pulse_libretro.so"
aapt2 compile --dir "$app/res" -o "$stage/resources.zip"
set --
if [ -n "$unsigned" ]; then
    set -- --replace-version --version-name "$version" --version-code "$code"
fi
aapt2 link --manifest "$app/AndroidManifest.xml" -I "$platform" "$@" \
    -o "$stage/base.apk" "$stage/resources.zip"
mkdir "$stage/classes"
javac -Xlint:-options --release 8 -d "$stage/classes" -classpath "$platform" \
    "$app"/java/org/retroflux/handheld/*.java
d8 --release --min-api 26 --lib "$platform" --output "$stage" "$stage"/classes/org/retroflux/handheld/*.class
jar uf "$stage/base.apk" -C "$stage" lib -C "$stage" classes.dex
if [ -n "$unsigned" ]; then
    zipalign -P 16 4 "$stage/base.apk" "$unsigned"
    exit 0
fi
zipalign -f 4 "$stage/base.apk" "$stage/aligned.apk"

# Local development only. Keep a stable signing identity across cargo clean.
keys=${XDG_DATA_HOME:-$HOME/.local/share}/retroflux
key=$keys/android-debug.p12
if [ ! -f "$key" ]; then
    (umask 077; mkdir -p "$keys"; keytool -genkeypair -keystore "$key" -storetype PKCS12 \
        -alias androiddebugkey -storepass android -keyalg RSA -keysize 2048 \
        -validity 10000 -dname 'CN=Retroflux Local Development')
fi
apksigner sign --ks "$key" --ks-pass pass:android --out "$out/retroflux.apk" "$stage/aligned.apk"
apksigner verify "$out/retroflux.apk"
echo "$out/retroflux.apk"
