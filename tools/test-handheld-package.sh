#!/bin/sh
set -eu

unset RETROFLUX_HANDHELD_CORES
pulse=retroflux_pulse_libretro.so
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

reject_build() {
    if sh tools/handheld-cores.sh "$out" 2>"$out/error"; then
        echo "Unexpectedly staged $1" >&2
        exit 1
    fi
    grep -q 'Refusing to stage' "$out/error"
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
    rm -f "$out/Cores/$pulse"
    reject 'missing Pulse'
    printf pulse >"$out/lib$pulse"
    sh tools/handheld-cores.sh "$out"
    stage
    printf new >"$out/$app"
    stage
    cmp "apps/retroflux-handheld/$launcher" "$pak/launch.sh"
    cmp "$out/$app" "$pak/$app"
    test -x "$pak/launch.sh"
    grep -Fxq "exec ./$app --lessui" "$pak/launch.sh"
    test -x "$pak/$app"
    test "$(find "$pak" -mindepth 1 | wc -l)" -eq 4
    cmp "$out/lib$pulse" "$pak/Cores/$pulse"
    if [ "$platform" = miyoomini ]; then
        check_miyoo_launcher
    fi

    # Only a named input directory authorizes additional fixed core IDs.
    gb=retroflux_gb_libretro.so
    pico=retroflux_pico_libretro.so
    printf stale >"$out/Cores/$gb"
    stage
    test ! -e "$pak/Cores/$gb"
    export RETROFLUX_HANDHELD_CORES="$out/custom cores"
    mkdir -p "$RETROFLUX_HANDHELD_CORES"
    printf gb >"$RETROFLUX_HANDHELD_CORES/$gb"
    printf pico >"$RETROFLUX_HANDHELD_CORES/$pico"
    printf other >"$RETROFLUX_HANDHELD_CORES/other_libretro.so"
    printf other >"$RETROFLUX_HANDHELD_CORES/$pulse"
    sh tools/handheld-cores.sh "$out"
    cmp "$RETROFLUX_HANDHELD_CORES/$gb" "$out/Cores/$gb"
    stage
    stage
    cmp "$RETROFLUX_HANDHELD_CORES/$gb" "$pak/Cores/$gb"
    cmp "$RETROFLUX_HANDHELD_CORES/$pico" "$pak/Cores/$pico"
    cmp "$out/lib$pulse" "$pak/Cores/$pulse"
    test ! -e "$pak/Cores/other_libretro.so"
    unset RETROFLUX_HANDHELD_CORES
    reject 'no longer requested core'
    printf replacement >"$out/lib$pulse"
    reject_build 'no longer requested core'
    printf pulse | cmp - "$out/Cores/$pulse"
    printf gb | cmp - "$out/Cores/$gb"
    printf pico | cmp - "$out/Cores/$pico"
    rm "$pak/Cores/$gb" "$out/Cores/$gb" "$pak/Cores/$pico" "$out/Cores/$pico"
    for extra in unknown.so .hidden ..private; do
        printf keep >"$out/Cores/$extra"
        reject_build "$extra"
        printf keep | cmp - "$out/Cores/$extra"
        rm "$out/Cores/$extra"
    done
    mkdir "$out/Cores/unexpected"
    reject_build 'unexpected directory'
    rmdir "$out/Cores/unexpected"
    ln -s missing "$out/Cores/dangling"
    reject_build 'dangling link'
    rm "$out/Cores/dangling"
    rm "$out/Cores/$pulse"
    ln "$out/lib$pulse" "$out/Cores/$pulse"
    reject_build 'hard-linked Pulse'
    test "$out/lib$pulse" -ef "$out/Cores/$pulse"
    rm "$out/Cores/$pulse"
    ln -s "$out/lib$pulse" "$out/Cores/$pulse"
    reject_build 'symlinked Pulse'
    test -L "$out/Cores/$pulse"
    rm "$out/Cores/$pulse"
    sh tools/handheld-cores.sh "$out"
    rm "$pak/Cores/$pulse"
    ln -s "$out/lib$pulse" "$pak/Cores/$pulse"
    reject 'symlinked core file'
    rm "$pak/Cores/$pulse"
    stage
    mv "$pak/Cores" "$out/real-cores"
    ln -s "$out/real-cores" "$pak/Cores"
    reject 'symlinked cores directory'
    rm "$pak/Cores"
    mv "$out/real-cores" "$pak/Cores"
    cp "$out/$app" "$out/previous"
    printf pending >"$out/$app"
    for extra in external.so .private Cores/unknown.so Cores/.hidden; do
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
