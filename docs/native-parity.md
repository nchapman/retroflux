# Replay frozen routes against a packaged export

This checks the SDK-to-libretro boundary, **not accuracy against a reference
emulator**. It uses existing local recordings without generating gameplay,
contacting a service or loading a reference library. Only use a trusted
guest checkout, stable local files and an explicitly trusted library from the
package under test. The worker executes native code; it is not a sandbox.

## Run offline

Use Python 3.11+ and a release build. From this checkout, set `guest` to the
corresponding guest project and `export` to its unpacked library, not the
package archive or a reference core:

```sh
cargo build --locked --offline --release -p retroflux-native --features nintendo --example native_parity
python3 tools/native_parity.py "$guest" "$export"
```

Run once per project. The public `nintendo` build covers GB, GBA, NES and SNES.
In a staged private build with the corresponding features, use `sega` for
Genesis (including SMS and Game Gear), `playstation` for PSX. Pass `--worker`
to use a different build of `native_parity`. PSX needs the pinned BIOS mapped
in `[paths.firmware]` in the guest's `retroflux.local.toml` (or `--local FILE`);
relative firmware paths are relative to the guest root.

- Default: every frozen suite in `retroflux.toml`, including compatibility
  and diagnostics. Live suites such as GB RTC are listed but excluded.
- Filter with `--suite NAME` and optionally `--case ID`. A filtered success
  establishes parity only for the selection. `--jobs N` runs up to N isolated
  workers concurrently (one by default). Use one for timing comparisons.
- Keep `--private-errors` stderr local: it can contain paths, filenames and
  emulator messages. Do not commit private evidence or share worker stdin.

## Evidence and coverage

The driver checks the suite SHA-256 manifests, requiring both the plan and
lock. It verifies the route roster and input mappings, and takes **candidate**
options from the project mode. It reads these fields directly because
[Lab workload v1](native-workloads.md) cannot carry firmware or single-pad
recordings. This isn't a replacement for Lab project validation. The worker
checks the recording checksum, frame count, controller layout, content identity
and firmware sizes and BLAKE3 pins. Cartridges use the loader's bounded ZIP
selection by core extension. PSX uses the same full CHD path on both sides and
an isolated copy of the verified firmware. Don't use this for multi-file discs:
a descriptor digest alone would not establish track identity.

Inventory of the local frozen evidence used to size this check (not pass counts):

| Guest | Frozen suites | Routes | Recorded steps |
| --- | ---: | ---: | ---: |
| GB | 8 | 68 | 532,990 |
| GBA | 2 | 55 | 229,480 |
| NES | 3 | 58 | 311,076 |
| SNES | 3 | 54 | 184,860 |
| Genesis | 3 | 100 | 214,720 |
| PSX | 2 | 20 | 114,720 |
| Total | 21 | 355 | 1,587,846 |

JSON lines on stdout identify the two binaries by SHA-256, then report each
route and a final project total. Check both exit status and the final `ok`.
Missing or stale evidence, unsupported features, early shutdown, crashes,
timeouts, differences and empty selections cannot pass. `selected` and
`expected_frames` count routes from verified manifests only. An unverifiable
suite appears by name in `gaps`; route failures appear as `suite/id`. Totals
credit only complete matched routes. Check the roster before claiming full
coverage. A binary hash identifies what was run; verify its provenance and
revision separately.

## What is measured

From fresh power-on, compare load (frame 0) and every recorded step, including
all pad and analog inputs. The worker uses the [parity harness's normalized
capture and difference functions](native-comparison.md#test-a-native-core-against-its-export)
with separate step clocks: presentation count, last visible RGBA image and
size, ordered stereo samples, and current AV geometry and rates. SNES uses the
frontend's nominal-width `Core`. PSX advertises a fixed 320×240 viewport in
`8f711b9` (`libretro/src/lib.rs`); the worker projects only native AV base
width and height to that viewport. Raster dimensions, pixels, aspect ratio
and timing still have to match. No RAM, snapshots, saves or frontend rendering
are compared. `video_steps` counts steps with presentations; `stereo_samples`
counts pairs. Equal skipped frames or empty audio can match.

`native_ns` and `export_ns` sum unpaced `Session::step` times. Native runs first
at each step. These include host callbacks and capture sinks, not loading,
recording reads, final capture normalization or byte comparison. Divide each
sum by matched `frames` for mean nanoseconds per step. Repeat serially on an
idle machine with the same inputs and builds. This measures replay cost, not
frontend throughput, a pure ABI overhead or a substitute for the [dedicated
native benchmarks](native-bench.md).
