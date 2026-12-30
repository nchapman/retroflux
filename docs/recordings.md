# Record and replay gameplay inputs

An **input recording** stores the virtual controller state for every emulation step.
It isn't a video or a save state. One session can become a repeatable way to
reach a bug without playing through the game again.

**Making recordings for a port?** Use the port's suite tasks or
[Lab `suite generate`](suites.md#record-a-new-route) to create verified recordings
automatically. The desktop library doesn't capture or play recording files.

## Record, replay and compare

After `mise run build`, set `CORE` and `GAME` to a trusted libretro library
and a game you can use. Omit `"$GAME"` for a no-content core like Pulse.
For an existing gameplay route, skip `--record-input` and use its path
instead of `target/route.rfr`. Set `OTHER_CORE` to a second trusted build
for the comparison.

```sh
rf=target/debug/retroflux
lab=target/debug/retroflux-lab

# Record 900 neutral steps, without reading a keyboard or gamepad.
"$rf" run --headless --core "$CORE" --frames 900 --record-input target/route.rfr "$GAME"

# Replay without a display. Add --frames N to stop earlier.
"$rf" run --headless --core "$CORE" --replay-input target/route.rfr "$GAME"

# Feed the full recording to two builds (Unix).
"$lab" diff --reference "$CORE" --candidate "$OTHER_CORE" \
  --replay-input target/route.rfr "$GAME"
```

- **Starts at power-on.** Recording and replay use a fresh temporary save
  directory, no user save RAM, RTC restore, state slots or saved preferences.
  Your regular game progress is neither loaded nor updated. Controller types
  stay at core defaults unless Lab pinned them with `--single-pad` or
  [per-side assignments](playtest.md#two-controllers). The frontend applies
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
  Start by [comparing a build against itself](diff.md).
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
For Game Boy ports, pass the same recording to [CPU tracing](traces.md#trace-a-gameplay-recording)
with `--from-frame N` to inspect a short section of the run. A trace adapter
advances the real emulated machine from power-on; the recording does not contain
sub-frame timing or checkpoints.

## Inspect without a game or emulator

```sh
"$lab" recording info target/route.rfr
"$lab" recording verify target/route.rfr --json
"$lab" recording inspect target/route.rfr --frames 1-120
"$lab" recording convert old.rfm --output target/converted.rfr
```

Every command verifies the entire input before reporting results, even for a
short range. Exit 0 means the file passed integrity checks, **not** that the
game boots, the route reaches its goal or a port matches the oracle. Errors
exit 2. Add `--json` to any command for machine-readable output.

- **info** identifies the content and logical input, counts steps and shows
  stored versus raw input bytes. Active players have at least one non-neutral
  input. Analog means a stick axis was nonzero at least once. Duration depends
  on the game and core, so the file doesn't assume a frame rate.
- **verify** checks structure and checksum without loading a game. To check
  content identity and behavior, actually replay the recording.
- **inspect** shows all four pads at the first selected step, then just changes,
  including releases. Ranges are one-based and inclusive. Omit `--frames` for
  the full timeline. Stick coordinates are signed; `-` means no buttons held.
- **convert** writes a new `.rfr`, verifies that the logical checksum and step
  count match the source, and never replaces an existing file. Replay detects
  the format by header, not filename. Renaming alone doesn't convert a file.
  Use `.rfr` for new work. An explicit `.rfm` output requests legacy raw input.

## Version a recording

Keep trials in an ignored workspace. In this repository only reviewed,
shareable controller inputs in `regressions/<system>/recordings/` belong in
Git. See [shared gameplay and boot regressions](regressions.md) for promotion and replay.

For a port's permanent collection:

1. Watch the route, confirm its goal, verify it and review its input timeline.
   Only publish inputs you have permission to share. A name or password typed
   with a virtual keyboard can be reconstructed from the controls. The content
   hash can also identify a particular game revision.
2. Follow the [port's suite layout](port-verification.md#organize-suites-by-purpose).
   For a private corpus, keep approved files in ignored storage such as
   `.retroflux/gameplay/<lock>/recordings/` and commit the plan and checksums.
   For shareable inputs, the port can track `recordings/<game>/<route>.rfr`
   directly. In either case, use a portable plan with a relative `recording` path,
   goal, tags and review notes. Use a separate directory per platform when
   sharing a collection. Don't embed an emulator choice in the recording.
3. Keep games, firmware, binaries, saves, private paths, screenshots, traces,
   generated locks and reports outside Git. [Freeze and verify](suites.md#review-then-freeze)
   with the exact local content and pinned reference. Prefer new paths for new
   routes rather than overwriting reviewed ones.

For readable local Git diffs, put `*.rfr -text diff=retroflux` in the port's
`.gitattributes` and, with a trusted Lab executable on PATH, run:

```sh
git config --local diff.retroflux.textconv 'retroflux-lab recording inspect'
```

This renders **inputs** only. Use `recording info` to compare content IDs and
checksums. GitHub still treats recordings as binary files.

## Wire format

Both executables use [`retroflux-recording`](../crates/retroflux-recording).
The format is platform-independent. Game Boy button mapping for
[SM83 traces](traces.md) belongs to the trace consumer.

Integers are little-endian. One step is 40 bytes: for each of four players,
a u16 joypad mask (libretro IDs 0–15), then four i16 axes (left X, left Y,
right X, right Y). Positive is right/down. Analog button queries return 32767
when pressed and zero otherwise.

The **content ID** is BLAKE3 of byte `1` followed by the loaded content bytes,
or BLAKE3 of the empty string for no content. The **v1 logical checksum** is
BLAKE3 of ASCII `RFXINPT`, byte `1`, the content ID and all uncompressed steps
in order. It is independent of compression, filenames and file metadata.
This is an integrity check on the inputs, not a signature or a file hash.

### Retroflux Recording v1 (.rfr)

1. ASCII `RFXRECD`, version byte `1`, 32-byte content ID, codec byte `1` (Zstd).
2. Blocks of 4096 steps, with only the last block allowed to be shorter.
   Each block is a u32 compressed length (1–196608), then exactly one Zstd
   frame without an external dictionary. The writer uses compression level 3.
3. A u64 total step count (1–16,777,216), then the 32-byte logical checksum.

Readers validate the exact block sizes and reject trailing data. The step
limit bounds decompression work; it allows over 77 hours at 60 steps/s.
Encoding and replay use bounded buffers independent of route length.
Run `mise run recording:bench` to compare sizes and timings on synthetic
one-hour digital, automated, multiplayer and analog inputs.

### Retroflux Recording v2 (.rfr, pinned devices only)

Same as v1 with version byte `2` and a layout byte after the codec. The only
supported layout is `1`: set libretro port 0 to JOYPAD (1), then port 1 to
NONE (0) after content load, leaving any other ports untouched. The checksum
uses `RFXINPT`, byte `2`, content ID, layout byte and all uncompressed steps.
Older readers reject these files. Native workloads, seeks and SM83 traces
cannot apply this libretro setup and reject it too. Unpinned writers still
emit v1; conversion preserves the layout.

### Retroflux Recording v3 (.rfr, explicit controllers)

Same as v1 with version byte `3`. After the codec, encode reference then
candidate. Each side has a one-byte port mask (bit 0 for P1 through bit 3
for P4, upper bits zero), then one little-endian u32 libretro device ID per
set bit in ascending port order. Zero disconnects; a clear bit means no
override. At least one assignment is required. The logical checksum covers
`RFXINPT`, byte `3`, content ID, both encoded layouts and uncompressed steps.
Conversion preserves both layouts. This pins input devices, **not** startup
options or output channels such as rumble.

### Legacy v1 (.rfm)

ASCII `RFXINPT`, version byte `1`, content ID, one or more raw steps, then
the logical checksum. At 60 steps/s this uses 8.64 MB/hour before Git packing.
New recordings in either format are limited to 16,777,216 steps. Longer
legacy recordings can still be replayed but cannot be converted to v1 .rfr.
Existing traces and suite pins keep the same input identity after conversion.
A frozen lock also pins paths; convert into a new plan and review it before
freezing again rather than editing an existing lock.
