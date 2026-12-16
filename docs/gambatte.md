# Gambatte port handoff

Gambatte is our first native Rust emulator port and our first real test of the
[SDK](../CORE_SDK.md). The goal is a Game Boy / Game Boy Color core that works
natively and through the libretro exporter. Choose the implementation approach
and first milestone. **If the SDK gets in the way, show us where and suggest a
better interface.** A small example from the port is more useful than a list of
hypothetical requirements.

Before adopting emulator code, establish the upstream revision, license and
attribution requirements. Follow the [clean-room policy](clean-room.md) for
frontend work. Don't commit game images, firmware, binaries or raw captures.

## What to match

[Match upstream Gambatte first](design.md#match-the-oracle-first). Pin the
model and options for each comparison. The port need only implement the
selected behavior, not Gambatte's full option set. Native and exported Rust
paths must agree, but both can share a porting error.
[Compare the export with the pinned upstream build](diff.md#establish-port-parity)
on generated cartridges and [recorded gameplay](movies.md). Use [instruction
and bus traces](traces.md) to find where execution first diverges when the
adapter reproduces the chosen configuration. It doesn't inherit `diff` options.
Establish parity before changing behavior, even to correct a suspected
upstream bug.

## Useful starting points

- [Pulse](../cores/pulse) and its [wrapper](../cores/pulse-libretro) demonstrate
  the two entry points. The [parity test](../apps/retroflux/tests/pulse.rs)
  compares native and exported output under the same inputs.
- The [generated MBC3 cartridge](../apps/retroflux/tests/compatibility.rs) tests
  boot, input, a running counter and persistent clock data without a boot ROM.
  `mise run compatibility` runs **pinned external binaries** on macOS ARM64,
  not the new port. The [observed results](compatibility.md#phase-8-gambatte-cartridge-probe)
  are a starting point. Compare deterministic observations, not opaque
  state files or wall-clock values.
- In particular, the pinned build starts RAM at `0xff` and restores RAM from
  snapshots. The SDK defaults to zero unless a core supplies power-on bytes,
  and keeps battery RAM and RTC separate from snapshots. Check that a fresh
  load retains saved progress and that restoring a snapshot resumes the machine
  without silently replacing newer persistent data. Use a distinct core name
  or isolated save directory to avoid mixing incompatible files.
