# What to study in Mesen for the SDK and Lab

Mesen gives developers a familiar debugger on machines as different as the
NES and Game Boy Advance. Can we give each new Retroflux port the same head
start while keeping independent Rust workspaces and libretro exports?
This is a research note, not a proposed API or a choice of oracle.

Start with Mesen 2.1.1's [console interface](https://github.com/SourMesen/Mesen2/blob/2.1.1/Core/Shared/Interfaces/IConsole.h),
[shared debugger](https://github.com/SourMesen/Mesen2/tree/2.1.1/Core/Debugger)
and [NES-specific tools](https://github.com/SourMesen/Mesen2/tree/2.1.1/Core/NES/Debugger).
[Community Edition](https://github.com/nesdev-org/MesenCE) continues that lineage.
Read the implementation to understand how those boundaries work, then
evaluate the tradeoffs for Retroflux. See [source research](clean-room.md).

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

## First consumer: an agent investigating emulator differences

Optimize for a coding agent comparing two emulators, not for a human debugging
a game. Start with a short, versioned answer: did the machines differ, where,
on which fields, and what evidence is still missing? Keep the original indices
and replay identity so the agent can ask a narrower follow-up without parsing
a terminal log. Report observations, not guessed causes. A difference in
controller mapping, for instance, isn't proof of a faulty CPU instruction.

[The first GB experiment](traces.md#investigate-a-divergence) uses two distinct
paths. A native [SDK memory view](../crates/retroflux-sdk/src/memory.rs) can
resolve the bank **now**. For offline work the [comparison engine](../crates/retroflux-trace/src/investigate.rs)
accepts a byte-wide bus stream per machine, with an optional physical location
at each event. Adapters own the decoding, clock units and address mapping.
The SM83 adapter preserves existing captures, which lack switched-bank metadata.
No SDK observation callbacks are installed in normal playback.

Next, establish capture-time bank identity and distinguish bus writes from
committed storage changes before attempting automatic writer attribution.
Keep the GB proof reproducible before adding a second processor adapter. An
ordinary third-party libretro core may expose no instruction events at all;
keep [observable comparisons](diff.md) usable and never silently weaken a
requested comparison.
