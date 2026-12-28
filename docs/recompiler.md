# Recompiler design

[retroflux-recompiler](../crates/retroflux-recompiler/README.md) turns blocks
of guest instructions into host code. It knows no console. Its README shows how
to add a CPU. This page records what the crate decides, what a core decides,
and what we left out until a guest needs it.

The first user is PSX, where the engine was developed. Dreamcast (SH-4) is
expected next, and N64 later. A core keeps its interpreter: it is the
reference in tests, runs whatever the recorder declines, and is all there is on
hosts without generated code.

## Who decides what

| The crate | The core |
|---|---|
| Finding, linking, running and discarding blocks | Where a block starts, and its longest length |
| Register allocation, constant folding, code for each host | What an instruction computes, written once over `Int` |
| Plain memory, and noticing writes to code | Devices, address translation, faults |
| Stopping at a deadline, and exact state on every way out | Cycle costs, event scheduling, exceptions |
| Branch slots | Pipelines and load delays |
| Comparing with an interpreter | Making programs worth comparing |

A block belongs to an address and a **context**, one word whose meaning is up
to the core. Put in it whatever changes the meaning of instructions but
seldom changes. A mode switch then selects other blocks and discards none.

There is **one way out of a block**: registers in place, an exact address,
context and cycle, and what to do next (`Run`, `Interpret` or `Finish`). An
access that the machine refuses, and a store to the running block, leave
before they change anything. The exception is a store outside the code region
that the machine itself turns into a write to the running block. That one is
interpreted again after it happened.

### How guests fit

These are sketches from the instruction sets, not tested ports, except PSX.

| Guest | Context | Notes |
|---|---|---|
| PSX (R3000A) | GTE enabled | Uses the `Builder` directly, for load delays and instruction cache timing. Accepts late events |
| Dreamcast (SH-4) | FPSCR `PR`, `SZ`, `FR`, and the privilege and register bank bits of SR | 16-bit instructions, branch slots. RAM and its mirrors fit one masked region. Store queues and devices go through `Machine`. Double precision needs `call` at first |
| N64 CPU (VR4300) | Address width, FPU mode | Needs 64-bit values. Branch-likely skips its slot, which `Flow` does not have yet. A TLB would need a page table |
| N64 RSP | None | 32-bit scalar part fits. Vector part needs 128-bit values. Instruction memory is small and often replaced, where reuse by content would help |

## Hosts

ARM64, x86-64 and 32-bit ARM (ARMv7 with NEON) generate code. Everything else,
iOS included, gets `None` from `Compiler::new`.

32-bit ARM exists for PSX on small handhelds. Other cores target 64-bit hosts.
These rules keep it from holding the rest back:

- Each host is a module behind one `Assembler` interface. Shared code never
  asks which host it is on.
- A value never spans two host registers. When 64-bit values arrive, 32-bit ARM
  will not have them.
- A host that lacks an operation says so in one place, and those instructions
  go to the interpreter. Today every host has every operation, so there is no
  such mechanism. The first 64-bit value should add it.
- If 32-bit ARM ever costs a 64-bit host speed or a feature, it loses.

## Not built yet

Each needs a guest to test it, or a measurement that asks for it.

| What | When |
|---|---|
| Doubles, 64-bit and vector values | With the first guest that uses them. Extend `Sym` with a type, not `u32` pairs |
| Memory through a page table | When two masked regions plus `Machine` are measurably too slow, or a TLB needs it. Compare on whole frames. Masks should stay the fast path |
| Big-endian memory | With N64 |
| Keeping blocks for code that is swapped in and out | When `Compiler::stats` shows the same blocks generated again. Until then, a core can leave out `CodeMap::wrote` if a write changes nothing |
| Catching memory faults instead of checking addresses | Not planned. It needs signal handlers in a library that other frontends load |

## Checking a change

`mise run recompiler:check` tests the crate on this host. The
[workflow](../.github/workflows/recompiler.yml) repeats it on ARM64 and x86-64,
and runs the 32-bit ARM code under emulation. Emulation shows that code is
right, not that it is fast.

Tests compare random operations and random programs with a plain
interpreter. Before trusting a new test, plant a mistake and see that it fails.
Changes to the generated code also need a guest: compare digests and frame
times of whole games, against a second copy of the old build to see the noise.

### Accepted cost

Contexts, exact exits and refused stores cost PSX 2 to 3% of frame time on
Crash Bandicoot and 1.7% on Spyro, against the engine as imported (macOS ARM64,
600 frames, 3 to 4 trials, identical digests, 0.5% between two copies of the
same build). Whole frames still run 2.3 to 6.4 times as fast as with the
interpreter, measured before that change. Checking the code map before looking
for a store in its own block did not help.
