#!/bin/sh
set -eu

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
stage() {
    if [ "$platform" = tg5040 ]; then
        sh tools/handheld-package.sh "$out" >/dev/null
    else
        sh tools/handheld-package.sh "$out" "$platform" >/dev/null
    fi
}

reject() {
    if stage 2>"$out/error"; then
        echo "Unexpectedly packaged $1" >&2
        exit 1
    fi
    grep -q 'Retroflux.pak' "$out/error"
}

check_miyoo_launcher() {
    # Exercise the real launcher with a stand-in for the ARM binary.
    cat >"$out/$app" <<'EOF'
#!/bin/sh
set -eu
[ "$#" = 1 ] && [ "$1" = --lessui ] || exit 1
[ "$GFX_FLIPWAIT:$GFX_BLOCKING:$SDL_HIDE_BATTERY" = 1:1:1 ]
[ "$LESSUI_VARIANT:$USERDATA_PATH" = '560p:/card/user data' ]
EOF
    stage
    export LESSUI_VARIANT=560p USERDATA_PATH='/card/user data'
    if LESSUI_PLATFORM=tg5040 "$pak/launch.sh" 2>/dev/null; then
        echo 'Unexpectedly launched Miyoo package on tg5040' >&2
        exit 1
    fi
    LESSUI_PLATFORM=miyoomini "$pak/launch.sh"
}

check_package() {
    platform=$1
    app=$2
    launcher=$3
    pak=$out/Tools/$platform/Retroflux.pak
    printf old >"$out/$app"
    stage
    printf new >"$out/$app"
    stage
    cmp "apps/retroflux-handheld/$launcher" "$pak/launch.sh"
    cmp "$out/$app" "$pak/$app"
    test -x "$pak/launch.sh"
    grep -Fxq "exec ./$app --lessui" "$pak/launch.sh"
    test -x "$pak/$app"
    test "$(find "$pak" -mindepth 1 | wc -l)" -eq 2
    if [ "$platform" = miyoomini ]; then
        check_miyoo_launcher
    fi

    cp "$out/$app" "$out/previous"
    printf pending >"$out/$app"
    for extra in external.so .private; do
        printf keep >"$pak/$extra"
        reject "$extra"
        printf keep | cmp - "$pak/$extra"
        cmp "$out/previous" "$pak/$app"
        rm "$pak/$extra"
    done

    mv "$pak" "$out/other"
    ln -s "$out/other" "$pak"
    reject 'symlinked pak'
    rm "$pak"
    rmdir "$out/Tools/$platform"
    ln -s "$out/other" "$out/Tools/$platform"
    reject 'symlinked platform directory'
    test ! -e "$out/other/Retroflux.pak"
    rm "$out/Tools/$platform"
    rm -r "$out/other"
}

check_package tg5040 retroflux-handheld launch.sh
check_package miyoomini retroflux-miyoo miyoo.sh
