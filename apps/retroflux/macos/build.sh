#!/bin/sh
# Package Retroflux.app with explicitly trusted libretro cores.
set -eu

app=apps/retroflux/macos
out=target/macos
[ "$(uname -s)" = Darwin ] || { echo 'Use macOS to build the app' >&2; exit 1; }
arch=$(uname -m)

# A fresh staging directory: a previous build never authorizes a core.
mkdir -p "$out"
stage=$(mktemp -d "$out/app.XXXXXX")
trap 'rm -rf "$stage"' EXIT
contents=$stage/Retroflux.app/Contents
cores=$contents/Frameworks/Cores
mkdir -p "$contents/MacOS" "$contents/Resources" "$cores"
for core do
    name=${core##*/}
    case $name in
        libretroflux_*_libretro.dylib) name=${name#lib} ;;
        retroflux_*_libretro.dylib) ;;
        *) echo "Expected a macOS libretro core, got: $core" >&2; exit 1 ;;
    esac
    case $name in
        *[!a-z0-9_.]*|retroflux_pulse_libretro.dylib) echo "Invalid or reserved core: $name" >&2; exit 1 ;;
    esac
    if [ -e "$cores/$name" ]; then
        echo "Duplicate core: $name" >&2; exit 1
    fi
    if ! lipo "$core" -verify_arch "$arch"; then
        echo "Expected a $arch library: $core" >&2; exit 1
    fi
    cp "$core" "$cores/$name"
done

cargo build --locked --release -p retroflux -p retroflux-pulse-libretro
built=${CARGO_TARGET_DIR:-target}/release
cp "$built/retroflux" "$contents/MacOS/retroflux"
cp "$built/libretroflux_pulse_libretro.dylib" "$cores/retroflux_pulse_libretro.dylib"
cp "$app/AppIcon.icns" "$contents/Resources/"
version=$("$built/retroflux" --version | awk '{ print $2 }')
minimum=$(vtool -show-build "$built/retroflux" | awk '$1 == "minos" { print $2 }')
[ -n "$version" ] && [ -n "$minimum" ] || { echo 'Cannot read the build version' >&2; exit 1; }
sed -e "s/@VERSION@/$version/" -e "s/@MINIMUM@/$minimum/" "$app/Info.plist" > "$contents/Info.plist"
plutil -lint -s "$contents/Info.plist"

# Ad hoc signatures run only where Gatekeeper is told to allow them. Sign inside out.
for core in "$cores"/*.dylib; do
    codesign --force --sign - "$core"
done
codesign --force --sign - "$stage/Retroflux.app"
codesign --verify --deep --strict "$stage/Retroflux.app"
rm -rf "$out/Retroflux.app"
mv "$stage/Retroflux.app" "$out/Retroflux.app"
echo "$out/Retroflux.app"
