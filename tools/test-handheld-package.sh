#!/bin/sh
set -eu

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
pak=$out/Tools/tg5040/Retroflux.pak
stage() { sh tools/handheld-package.sh "$out" >/dev/null; }

printf old >"$out/retroflux-handheld"
stage
printf new >"$out/retroflux-handheld"
stage
cmp apps/retroflux-handheld/launch.sh "$pak/launch.sh"
cmp "$out/retroflux-handheld" "$pak/retroflux-handheld"
test -x "$pak/launch.sh"
grep -Fxq 'exec ./retroflux-handheld --lessui' "$pak/launch.sh"
test -x "$pak/retroflux-handheld"

reject() {
    if stage 2>"$out/error"; then
        echo "Unexpectedly packaged $1" >&2
        exit 1
    fi
    grep -q 'Retroflux.pak' "$out/error"
}

cp "$out/retroflux-handheld" "$out/previous"
printf pending >"$out/retroflux-handheld"
for extra in external.so .private; do
    printf keep >"$pak/$extra"
    reject "$extra"
    printf keep | cmp - "$pak/$extra"
    cmp "$out/previous" "$pak/retroflux-handheld"
    rm "$pak/$extra"
done

mv "$pak" "$out/other"
ln -s "$out/other" "$pak"
reject 'symlinked pak'
rm "$pak"
rmdir "$out/Tools/tg5040"
ln -s "$out/other" "$out/Tools/tg5040"
reject 'symlinked platform directory'
test ! -e "$out/other/Retroflux.pak"
