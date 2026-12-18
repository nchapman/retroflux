# Gambatte port handoff

Retroflux GB is our first native emulator port. Start with `../retroflux-gb/PLAN.md`
for current coverage, test commands, known differences and open work. The
sibling repository already has a DMG/CGB machine in `src/` and a thin
`libretro/` export of the same Rust core. Keep the machine independent of C,
frontend devices and reference executables. If the [SDK](../CORE_SDK.md) gets
in the way, bring back a small example and a suggested interface change.

The [compatibility research policy](clean-room.md) governs the frontend. Retroflux GB is
an attributed `GPL-2.0-only` port of [Gambatte at c29be25](https://github.com/libretro/gambatte-libretro/tree/c29be25df4e65241cb91830f138e2ef93a4cbdbd).
Follow the port's license and attribution rules. Translate behavior into safe,
idiomatic Rust, not the C++ class structure. Don't commit ROMs, firmware,
binaries or raw captures.

## What to match

**Match pinned Gambatte.** Use its [selected build, model and options](design.md#match-the-oracle-first)
to set expected behavior for each route. Record the first differing step and
channel even for known differences. External hardware suites are out of scope.

Keep two other checks separate:

- **Does the export preserve native behavior?** In `retroflux-gb`,
  `tests/headless.rs` exercises the SDK and persistence. `libretro/tests/parity.rs`
  compares native and exported frames, audio and state, including cross-restore.
  Both paths can share an emulation bug.
- **Can it sustain playback?** [Benchmark the frozen routes](suites.md#benchmark-a-frozen-route)
  separately from correctness. Report output differences alongside timing.

## Gambatte memory layout

With the [pinned macOS ARM64 build](compatibility.md#gambatte-game-boy-and-game-boy-color)
and default options, use `--compare system` to compare **all physical WRAM**.
The standard libretro blocks at load and after 32 steps were:

| Cartridge | `system` | `vram` |
| --- | --- | --- |
| DMG | 8,192 bytes: banks 0 and 1 | Unavailable |
| CGB-only | 32,768 bytes: banks 0 through 7 | Unavailable |

Expose 4 KiB banks in ascending order, with no extra copies for echo RAM.
Bank 0 corresponds to CPU addresses `C000–CFFF`. The `D000–DFFF` window
maps to bank 1 on DMG or the selected bank on CGB. A diff offset is
`bank * 0x1000 + offset within bank`: CGB bank 3's `D456` is at `0x3456`,
not `0x1456`. Don't expose just the two currently mapped banks. Compare
rendered pixels with `video`; comparing VRAM itself needs another observer.

`mise run compatibility` runs [two generated cartridges](../apps/retroflux/tests/compatibility/ram.rs)
in separate processes. They fill each bank with a distinct byte, leave
bank 3 selected on CGB, then write through both echo windows. The test
checks every exported byte, including the two writes, and verifies that
the core reports size zero for video RAM. These are observations of this
build and configuration, not a guarantee for other cores.

## Record new gameplay

From **retroflux-gb**, follow the [port setup guide](https://github.com/nchapman/retroflux-gb/blob/main/suites/gameplay/setup.md)
to provision Gambatte and Lab. Use a reviewed, ignored `retroflux.local.toml`
with a collection root for generation. The replay task uses a different paths file.

For new gameplay on either model, obtain permission to send goals, actions
and screen previews to the approved model. Set `DECISION_URL` to its endpoint.
Stop if unavailable. Use a fresh [project trial](projects.md#prepare-a-new-trial):

```sh
lab=${RETROFLUX_LAB:-../retroflux/target/release/retroflux-lab}
"$lab" --local retroflux.local.toml suite generate --mode cgb --trial color-pilot \
  --case mario-deluxe --player model --endpoint "$DECISION_URL"
```

[Watch the recording](suites.md#review-then-freeze) and label observed
milestones in the private trial plan. Inspect the trial and review the
report before freezing. Freezing a trial doesn't change acceptance.

## Compare a run

In `retroflux-gb`, `mise run check` is ROM-free. Use the frozen gameplay
suites below for oracle parity. In this repository, `mise run compatibility`
checks **external binaries**, not the port.
The [generated MBC3 probe](compatibility.md#phase-8-gambatte-cartridge-probe)
provides a repeatable starting point for input, battery and clock checks.

The port owns its [suite groups](port-verification.md#organize-suites-by-purpose),
player presets and private corpus. From `retroflux-gb` on Apple Silicon:

```sh
mise run lab -- suite list
mise run lab -- suite run --fast                 # acceptance subset
mise run lab -- verify                           # both acceptance locks
mise run lab -- suite run --group compatibility  # 48 additional frozen routes
mise run lab -- suite run --suite rtc            # Gold and Crystal, live clocks
mise run verify:tas                              # optional TAS diagnostics only
```

Select a specific lock when a game appears more than once. For example,
`mise run lab -- suite run --suite cgb-v2 --case mario-golf` runs the
compatibility recording. See the [port's replay guide](https://github.com/nchapman/retroflux-gb/blob/main/suites/gameplay/README.md)
for setup, lifecycle checks and the distinction between live and frozen cases.

1. [Compare the exported port with the pinned libretro build](diff.md#establish-port-parity)
   on the same content and [recorded inputs](recordings.md). Record option values
   separately; the recording doesn't store them.
2. For a mismatch, [trace the same recording](traces.md#trace-a-gameplay-recording)
   when the adapter reproduces the selected configuration. It doesn't inherit
   `diff` options. The GB `examples/trace.rs` prints text; `diff-trace` needs
   matching binary records from the [native trace writer](traces.md#emit-a-native-rust-trace).
3. Compare deterministic observations, not wall-clock readings or opaque
   state files across emulators. The pinned Gambatte build restores battery
   RAM from snapshots. The port keeps SDK-managed battery RAM separate so
   restoring a snapshot doesn't roll back newer saves. Use isolated save
   directories when testing persistence.
