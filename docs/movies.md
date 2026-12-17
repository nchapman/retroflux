# Record and replay gameplay inputs

An **input movie** records the virtual controllers for every emulation step.
It isn't a video or a save state. One session can become a repeatable way to
reach a bug without playing through the game again.

**Making recordings for a port?** Use the port's suite tasks or
[Lab `suite generate`](suites.md#record-a-new-route) to create verified movies
automatically. The steps below capture a human session.

## Record, watch, compare

After `mise run build`, set `CORE` and `GAME` to a trusted libretro library
and a game you can use. Omit `"$GAME"` for a no-content core like Pulse.

```sh
rf=target/debug/retroflux
lab=target/debug/retroflux-lab

# Play normally. Press Esc to finish recording.
"$rf" run --core "$CORE" --record-input target/route.rfm "$GAME"

# Watch the same inputs, or replay the first 900 steps without a window.
"$rf" run --core "$CORE" --replay-input target/route.rfm "$GAME"
"$rf" run --core "$CORE" --replay-input target/route.rfm --headless --frames 900 "$GAME"

# Feed the full movie to two builds (Unix).
"$lab" diff --reference "$CORE" --candidate "$OTHER_CORE" \
  --replay-input target/route.rfm "$GAME"
```

- **Starts at power-on.** Recording and replay use a fresh temporary save
  directory, no user save RAM, RTC restore, state slots or saved preferences.
  Your regular game progress is neither loaded nor updated. Controller types
  stay at core defaults. `--set-option KEY=VALUE` is per-run in these modes;
  repeat it on replay and use the corresponding side options for `diff`.
- **One step, one snapshot.** Recording includes four players' mapped joypad
  buttons and both sticks, after bindings, focus changes and gamepad sampling.
  Holds and releases are recorded even when a core skips a poll or doesn't
  submit video. A second poll never advances the movie. `--headless` recording
  supplies neutral input. Windowed replay ignores physical game controls;
  Esc, P (pause/resume), K (single step) and F (fullscreen) still work.
- **Bounded playback.** Replay stops at the last recorded step, core shutdown
  or an earlier `--frames` cap. There's no implicit neutral tail. `diff` accepts
  a movie *instead of* `--press` and gives both workers the same snapshots.
  Start by [comparing a build against itself](diff.md).
- **File safety.** Use a new output path in an existing directory. Only a
  nonempty recording with successful core teardown is published. Quit cleanly
  rather than killing the process. Keep `.rfm` files local and unchanged during
  replay. The frontend checks the checksum and selected content, including the
  actual member loaded from an archive, before the first step.

The movie supplies **inputs**, not guaranteed machine state. It deliberately
contains no plugin path, ROM, firmware, option values, wall-clock time or
opaque serialized core state. Keep the core revisions, option choices and
firmware consistent and record them separately. Core frame-time callbacks
use reference intervals, but a core can still consult the clock or initialize
memory differently. A frontend step isn't necessarily one hardware refresh.
For Game Boy ports, pass the same movie to [CPU tracing](traces.md#trace-a-gameplay-recording)
with `--from-frame N` to inspect a short section of the run. A trace adapter
advances the real emulated machine from power-on; the movie does not contain
sub-frame timing or checkpoints.

## `.rfm` v1

Both executables use [`retroflux-movie`](../crates/retroflux-movie) to record
and replay the same controller `Frame` format. Game Boy button mapping for
[SM83 traces](traces.md) lives in `retroflux-trace`.

All integers are little-endian. The file streams in constant memory and takes
about 8.6 MB per hour at 60 steps/s.

1. ASCII `RFXINPT`, version byte `1`, then a 32-byte BLAKE3 digest of byte
   `1` followed by the loaded content bytes. For no content, hash the empty
   byte string instead.
2. One or more 40-byte frames. For each of four players in order: a u16
   joypad mask (libretro button IDs 0–15), then four i16 values: left X,
   left Y, right X, right Y. Positive axes point right/down. Analog button
   queries use 32767 for a pressed button and zero otherwise, as in live play.
3. A 32-byte BLAKE3 checksum of all preceding bytes, including the header.
