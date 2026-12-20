#!/bin/sh
set -eu

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
pak=$out/Tools/tg5040/Retroflux.pak
stage() { sh tools/brick-package.sh "$out" >/dev/null; }

printf old >"$out/retroflux-brick"
stage
printf new >"$out/retroflux-brick"
stage
cmp apps/retroflux-brick/launch.sh "$pak/launch.sh"
cmp "$out/retroflux-brick" "$pak/retroflux-brick"
test -x "$pak/launch.sh"
test -x "$pak/retroflux-brick"

reject() {
    if stage 2>"$out/error"; then
        echo "Unexpectedly packaged $1" >&2
        exit 1
    fi
    grep -q 'Retroflux.pak' "$out/error"
}

cp "$out/retroflux-brick" "$out/previous"
printf pending >"$out/retroflux-brick"
for extra in external.so .private; do
    printf keep >"$pak/$extra"
    reject "$extra"
    printf keep | cmp - "$pak/$extra"
    cmp "$out/previous" "$pak/retroflux-brick"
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
