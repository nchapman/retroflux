#!/bin/sh
# Only stage a shell entry point and the stripped binary. Never package
# the simulated card, game data, SDK libraries or machine-specific paths.
set -eu

out=$1
app=retroflux-handheld
pak=$out/Tools/tg5040/Retroflux.pak
for dir in "$out/Tools" "$out/Tools/tg5040" "$pak"; do
    if [ -L "$dir" ]; then
        echo "Refusing to package $pak through symlink $dir." >&2
        exit 1
    fi
done
mkdir -p "$pak"
# Refuse to overwrite or redistribute local additions, including hidden files.
unexpected=$(find "$pak" -mindepth 1 -maxdepth 1 \
    ! \( -type f \( -name launch.sh -o -name "$app" \) \) -print)
if [ -n "$unexpected" ]; then
    echo "Refusing to package $pak: move the existing pak aside and retry." >&2
    exit 1
fi
install -m 755 apps/retroflux-handheld/launch.sh "$pak/launch.sh"
install -m 755 "$out/$app" "$pak/$app"
echo "$pak"
