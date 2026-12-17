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

Keep four questions separate:

- **Does the export preserve native behavior?** In `retroflux-gb`,
  `tests/headless.rs` exercises the SDK and persistence. `libretro/tests/parity.rs`
  compares native and exported frames, audio and state, including cross-restore.
  Both paths can share an emulation bug.
- **Does the port match Gambatte?** [Pin the upstream build, model and selected
  options](design.md#match-the-oracle-first) and establish exact behavioral
  parity before introducing changes. The port needn't implement the whole
  option menu. Record what matched and where coverage or differences remain.
- **Does it match hardware?** Compare both machines against independent tests
  such as Mooneye and Blargg. Passing every case Gambatte passes is a useful
  regression check, not proof of identical execution or audio samples.
- **Can it sustain playback?** [Benchmark the frozen routes](suites.md#benchmark-a-frozen-route)
  separately from correctness. Report output differences alongside timing.

The GB plan already reports additional Mooneye passes and a HuC3 handshake
absent from Gambatte. Track these differences explicitly with their evidence
and tests. Identify the last matching revision for each affected workload if
one exists. Otherwise record the parity gap rather than claiming a baseline
or reverting a hardware-backed fix just to make the comparison pass.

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

From the **retroflux-gb** root on macOS ARM64, read `suites/gameplay/README.md`
and use the port's tasks. They choose the presets and pinned reference.
Don't write controller scripts or record by hand. Build the sibling tools
and fetch the pinned core with
`(cd ../retroflux && mise run build && mise run gambatte:fetch)`.
Set `RETROFLUX_GB_ROMS` to the parent of the system collections. For Color,
confirm permission and set [the trusted decision endpoint](playtest.md#ask-a-local-decision-model)
in the exported `DECISION_URL` variable. The GB wrapper reads this name before
launching Lab; Lab's `--env-file` doesn't configure the wrapper. If unavailable,
report that blocker; don't switch players.

```sh
# Use a fresh cgb- name for each trial. Never target v1 or cgb-v1.
(
  set -e
  export GB_SUITE=cgb-trial-01 GB_PLAYER=model
  mise run suite:generate
  mise run suite:inspect
)
```

For a single Color pilot use `mise run suite:generate -- mario-deluxe`
instead of generating the batch. Remove unrecorded entries from the private
`.retroflux/gameplay/<name>/plan.json` before inspecting a subset. For offline
DMG generation use a fresh name like `trial-01` and `GB_PLAYER=novelty`.

[Watch the recordings](suites.md#review-then-freeze), edit only the trial
plan and mark observed events. With the same trial name exported again,
run `mise run suite:freeze`, then `mise run suite:full`. Don't replace approved
inputs. At GB revision `780b833`, DMG matched 6/6 while Color differed on
5/5 with none blocked. See the sibling gameplay log for current results;
matching one mode doesn't establish parity in another.

## Compare a run

In `retroflux-gb`, `mise run check` is ROM-free. See its plan for the opt-in
`mise run verify` prerequisites, including the local game sample. In this
repository, `mise run compatibility` checks **external binaries**, not the port.
The [generated MBC3 probe](compatibility.md#phase-8-gambatte-cartridge-probe)
provides a repeatable starting point for input, battery and clock checks.

The port owns the gameplay plans, player presets and private corpus. In
`retroflux-gb`, see `suites/gameplay/README.md` and use `mise run suite:fast`
for iteration or `mise run suite:full` for the [full comparison](suites.md#run-on-a-port).
Neither needs a player or decision server. Leave `GB_SUITE` unset for reviewed
DMG or use `GB_SUITE=cgb-v1 mise run suite:full` for reviewed Color. Override
the Lab executable with `RETROFLUX_LAB` if needed. Use `retroflux` for playback.

1. [Compare the exported port with the pinned libretro build](diff.md#establish-port-parity)
   on the same content and [recorded inputs](movies.md). Record option values
   separately; the movie doesn't store them.
2. For a mismatch, [trace the same movie](traces.md#trace-a-gameplay-recording)
   when the adapter reproduces the selected configuration. It doesn't inherit
   `diff` options. The GB `examples/trace.rs` prints text; `diff-trace` needs
   matching binary records from the [native trace writer](traces.md#emit-a-native-rust-trace).
3. Compare deterministic observations, not wall-clock readings or opaque
   state files across emulators. The pinned Gambatte build restores battery
   RAM from snapshots. The port keeps SDK-managed battery RAM separate so
   restoring a snapshot doesn't roll back newer saves. Use isolated save
   directories when testing persistence.
