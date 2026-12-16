# Gambatte port handoff

Retroflux GB is our first native emulator port. Start with `../retroflux-gb/PLAN.md`
for current coverage, test commands, known differences and open work. The
sibling repository already has a DMG/CGB machine in `src/` and a thin
`libretro/` export of the same Rust core. Keep the machine independent of C,
frontend devices and reference executables. If the [SDK](../CORE_SDK.md) gets
in the way, bring back a small example and a suggested interface change.

The [clean-room policy](clean-room.md) governs the frontend. Retroflux GB is
an attributed `GPL-2.0-only` port of [Gambatte at c29be25](https://github.com/libretro/gambatte-libretro/tree/c29be25df4e65241cb91830f138e2ef93a4cbdbd).
Follow the port's license and attribution rules. Translate behavior into safe,
idiomatic Rust, not the C++ class structure. Don't commit ROMs, firmware,
binaries or raw captures.

## What to match

Keep three questions separate:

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

The GB plan already reports additional Mooneye passes and a HuC3 handshake
absent from Gambatte. Track these differences explicitly with their evidence
and tests. Identify the last matching revision for each affected workload if
one exists. Otherwise record the parity gap rather than claiming a baseline
or reverting a hardware-backed fix just to make the comparison pass.

## Compare a run

In `retroflux-gb`, `mise run check` is ROM-free. See its plan for the opt-in
`mise run verify` prerequisites, including the local game sample. In this
repository, `mise run compatibility` checks **external binaries**, not the port.
The [generated MBC3 probe](compatibility.md#phase-8-gambatte-cartridge-probe)
provides a repeatable starting point for input, battery and clock checks.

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
