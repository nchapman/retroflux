# What to study in Mesen for the SDK and Lab

Mesen gives developers a familiar debugger on machines as different as the
NES and Game Boy Advance. Can we give each new Retroflux port the same head
start while keeping independent Rust workspaces and libretro exports?
This is a research note, not a proposed API or a choice of oracle.

Start with Mesen 2.1.1's [console interface](https://github.com/SourMesen/Mesen2/blob/2.1.1/Core/Shared/Interfaces/IConsole.h),
[shared debugger](https://github.com/SourMesen/Mesen2/tree/2.1.1/Core/Debugger)
and [NES-specific tools](https://github.com/SourMesen/Mesen2/tree/2.1.1/Core/NES/Debugger).
[Community Edition](https://github.com/nesdev-org/MesenCE) continues that lineage.
Study the boundaries, not the implementation. Follow the [clean-room policy](clean-room.md).

## SDK: what can a machine expose safely?

- **Execution and clocks.** Keep [session stepping](architecture.md#workspace-boundaries)
  independent of debugging. Can an optional observer identify a processor,
  its clock and the order of events within a step? A frame number alone can't
  order a CPU write and a video fetch. Leave device scheduling to the port.
- **Memory.** Distinguish a CPU address from the backing region, bank and
  offset it maps to at that instant. A debugger peek must not acknowledge an
  interrupt, advance a device or change the bus. Report an unavailable peek
  rather than performing a live read. Save RAM is not a substitute for work RAM.
- **Observation cost.** Compare builds with instrumentation absent, disabled
  and enabled. Check identical output under replay, then measure throughput
  and trace volume. Don't require every core to emit a callback per cycle.

## Lab: what should a second port get for free?

- **Trace comparison.** Reuse streaming, indexing and first-difference reporting
  from [the Game Boy tools](traces.md). Keep registers, instruction decoding
  and bus semantics with each machine. Preserve existing trace readers.
- **Breakpoints and profiling.** Try one useful question first: which instruction
  last wrote this byte before the first bad frame? Resolve banked addresses at
  capture time. Attribute cost in emulated clocks separately from host time.
- **Symbols and automation.** Let optional, local symbol files annotate the
  same events in CLI and machine-readable reports. Replaying a reviewed route
  must still work without a debugger, source tree or symbols.

## First experiment

Take one SM83 write and one NES write to a banked address. Specify the minimum
facts needed to find both in a replay, including a bank switch and two writes
in one step. Prototype the query offline before extending the SDK. Promote only
what both ports need. An ordinary third-party libretro core may expose no
instruction events at all; keep [observable comparisons](diff.md) usable and
never silently weaken a requested comparison.
