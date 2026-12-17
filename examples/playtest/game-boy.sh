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
    objective="Always choose the outcome that advances the action or story toward your goal. Progress means getting further in the game, not simply moving, changing the screen, or repeating an action that isn't working."
    warning='NEVER press Start during gameplay: it pauses or opens a menu. Use Start only for setup or to resume an existing pause.'
    goal="$objective $2 $warning"
    shift 2
    exec "${RETROFLUX:-target/release/retroflux}" playtest \
        --core "${CORE:?Set CORE to a trusted Game Boy libretro core}" \
        --player model --endpoint "${DECISION_URL:?Set DECISION_URL to a trusted local decision endpoint}" \
        --goal "$goal" --decisions 128 --hold "$hold" "$@" \
        --record-input "$movie" -- "$rom"
}

hazards='Watch for obstacles and enemies that could block your progress. Choose an outcome that gets you past them safely.'
case $1 in
    tetris)
        play 24 'A rotates. Left/right slide. Down drops faster. Complete a horizontal line. Release buttons between presses.' \
            --choice left --choice right --choice down --choice a --choice idle --choice start
        ;;
    super-mario-land)
        play 18 "Arrows move. A jumps. Release A between jumps. Explore the level, avoid enemies and collect coins. $hazards" \
            --choice left --choice right --choice a --choice right+a --choice idle --choice start
        ;;
    pac-man)
        play 16 "Steer through the maze with the arrows. Eat dots and avoid ghosts. $hazards" \
            --choice left --choice right --choice up --choice down --choice start
        ;;
    kirbys-dream-land)
        play 22 "Arrows move. A jumps, Up flies, B inhales or spits. Explore the stage and get past enemies and obstacles. $hazards" \
            --choice left --choice right --choice up --choice a --choice b --choice right+a --choice right+b --choice start
        ;;
    pokemon-red)
        play 60 'Begin a new game. A confirms and advances text. Release A between presses. Arrows move and select. Explore the town.' \
            --choice left --choice right --choice up --choice down --choice a --choice idle --choice start
        ;;
    *) usage ;;
esac
