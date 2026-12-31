# Record and replay gameplay inputs

An **input recording** stores the virtual controller state for every emulation step.
It isn't a video or a save state. One session can become a repeatable way to
reach a bug without playing through the game again.

**Making recordings for a port?** Use the port's suite tasks or
[Lab `suite generate`](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/suites.md#record-a-new-route) to create verified recordings
automatically. The desktop library doesn't capture or play recording files.

## Record, replay and compare

After `mise run build`, set `CORE` and `GAME` to a trusted libretro library
and a game you can use. Omit `"$GAME"` for a no-content core like Pulse.
For an existing gameplay route, skip `--record-input` and use its path
instead of `target/route.rfr`.

```sh
rf=target/debug/retroflux

# Record 900 neutral steps, without reading a keyboard or gamepad.
"$rf" run --headless --core "$CORE" --frames 900 --record-input target/route.rfr "$GAME"

# Replay without a display. Add --frames N to stop earlier.
"$rf" run --headless --core "$CORE" --replay-input target/route.rfr "$GAME"
```

- **Starts at power-on.** Recording and replay use a fresh temporary save
  directory, no user save RAM, RTC restore, state slots or saved preferences.
  Your regular game progress is neither loaded nor updated. Controller types
  stay at core defaults unless Lab pinned them with `--single-pad` or
  [per-side assignments](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/playtest.md#two-controllers). The frontend applies
  the reference layout; Lab diff applies each side's own layout automatically.
  Check `recording info` for the layout.
  `--set-option KEY=VALUE` is per-run in these modes;
  repeat it on replay and use the corresponding side options for `diff`.
- **One step, one snapshot.** Each step stores four players' virtual joypad
  buttons and both sticks, even when a core skips a poll or doesn't submit
  video. A second poll never advances the recording.
- **Bounded playback.** Replay stops at the last recorded step, core shutdown
  or an earlier `--frames` cap. There's no implicit neutral tail. `diff` accepts
  a recording *instead of* `--press` and gives both workers the same snapshots.
  Start by [comparing a build against itself](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/diff.md).
- **File safety.** Use a new output path in an existing directory. Only a
  nonempty recording with successful core teardown is published. Quit cleanly
  rather than killing the process. Keep recordings unchanged during
  replay. The frontend checks the checksum and selected content, including the
  actual member loaded from an archive, before the first step.

The recording supplies **inputs**, not guaranteed machine state. It deliberately
contains no plugin path, ROM, firmware, option values, wall-clock time or
opaque serialized core state. Keep the core revisions, option choices and
firmware consistent and record them separately. Core frame-time callbacks
use reference intervals, but a core can still consult the clock or initialize
memory differently. A frontend step isn't necessarily one hardware refresh.

For offline [inspection and conversion](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/recordings.md#inspect-without-a-game-or-emulator),
[wire formats](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/recordings.md#wire-format)
and [comparing two builds](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/docs/diff.md), use Retroflux Lab in the SDK checkout.
