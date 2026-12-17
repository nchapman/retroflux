#!/bin/sh
# From the repository root; see docs/playtest.md for setup and review targets.
set -eu

usage() {
    echo "Usage: CORE=... DECISION_URL=... sh $0 PRESET ROM NEW_MOVIE" >&2
    echo 'Presets: tetris, super-mario-land, pac-man, kirbys-dream-land, pokemon-red' >&2
    exit 2
}

[ "$#" -eq 3 ] || usage
rom=$2
movie=$3

play() {
    hold=$1
    goal=$2
    shift 2
    exec "${RETROFLUX:-target/release/retroflux}" playtest \
        --core "${CORE:?Set CORE to a trusted Game Boy libretro core}" \
        --player model --endpoint "${DECISION_URL:?Set DECISION_URL to a trusted local decision endpoint}" \
        --goal "$goal" --decisions 64 --hold "$hold" "$@" \
        --record-input "$movie" -- "$rom"
}

case $1 in
    tetris)
        play 24 'Start: menus only; it pauses play. A rotates. Left/right slide. Down drops faster. Complete a horizontal line. Release buttons between presses.' \
            --choice left --choice right --choice down --choice a --choice idle --choice start
        ;;
    super-mario-land)
        play 18 'Start: title only. Arrows move. A jumps. Release A between jumps. Explore the level, avoid enemies and collect coins.' \
            --choice left --choice right --choice a --choice right+a --choice idle --choice start
        ;;
    pac-man)
        play 16 'Start: begin play. Steer through the maze with the arrows. Eat dots and avoid ghosts.' \
            --choice left --choice right --choice up --choice down --choice start
        ;;
    kirbys-dream-land)
        play 22 'Start: title only. Arrows move. A jumps, Up flies, B inhales or spits. Explore the stage and get past enemies and obstacles.' \
            --choice left --choice right --choice up --choice a --choice b --choice right+a --choice right+b --choice start
        ;;
    pokemon-red)
        play 60 'Start a new game. A confirms and advances text. Release A between presses. Arrows move and select. Explore the town.' \
            --choice left --choice right --choice up --choice down --choice a --choice idle --choice start
        ;;
    *) usage ;;
esac
