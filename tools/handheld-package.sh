#!/bin/sh
# Stage the launcher, executable and trusted cores only. Never package
# the simulated card, game data, SDK libraries or machine-specific paths.
set -eu

out=$1
platform=${2-tg5040}
case $platform in
    tg5040) app=retroflux-handheld; launcher=launch.sh ;;
    miyoomini) app=retroflux-miyoo; launcher=miyoo.sh ;;
    *) echo "Unknown package platform: $platform" >&2; exit 2 ;;
esac
pak=$out/Tools/$platform/Retroflux.pak
for dir in "$out/Tools" "$out/Tools/$platform" "$pak"; do
    if [ -L "$dir" ]; then
        echo "Refusing to package $pak through symlink $dir." >&2
        exit 1
    fi
done
mkdir -p "$pak"
# Refuse to overwrite or redistribute local additions, including hidden files.
unexpected=$(find "$pak" -mindepth 1 -maxdepth 1 \
    ! \( -type f \( -name launch.sh -o -name "$app" \) \) ! \( -type d -name Cores \) -print)
if [ -n "$unexpected" ]; then
    echo "Refusing to package $pak: move the existing pak aside and retry." >&2
    exit 1
fi
sh tools/handheld-cores.sh "$pak" "$out/Cores/retroflux_pulse_libretro.so" package
install -m 755 "apps/retroflux-handheld/$launcher" "$pak/launch.sh"
install -m 755 "$out/$app" "$pak/$app"
echo "$pak"
