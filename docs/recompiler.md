# Recompiler design

[retroflux-recompiler](../crates/retroflux-recompiler/README.md) turns blocks
of guest instructions into host code. It knows no console. Its README shows how
to add a CPU. This page records what the crate decides, what a core decides,
and what we left out until a guest needs it.

The first user is PSX, where the engine was developed. Dreamcast (SH-4) is
the second, and N64 may follow. A core keeps its interpreter: it is the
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

These are sketches from the instruction sets, not tested ports, except PSX and Dreamcast.

| Guest | Context | Notes |
|---|---|---|
| PSX (R3000A) | GTE enabled | Uses the `Builder` directly, for load delays and instruction cache timing. Accepts late events |
| Dreamcast (SH-4) | FPSCR `PR`, `SZ`, `FR`, `DN`, `RM`; SR `FD` and its privilege and register bank bits | 16-bit instructions, branch slots. RAM and its mirrors fit one masked region, and the store queues the other. Pairing starts afresh in each block. Double precision needs `call` at first |
| N64 CPU (VR4300) | Address width, FPU mode | Needs 64-bit values, and all four rounding modes in `FloatMode`. Branch-likely is an `exit_if` past the slot, then a `Jump` with it. A TLB would need a page table |
| N64 RSP | None | 32-bit scalar part fits. Vector part needs 128-bit values. Instruction memory is small and often replaced, where reuse by content would help |

A sketch of single-precision SH-4 on the public interface agreed with its own
interpreter on random programs. What it needed, for the real one:

- Instructions with two accesses, such as `MAC.L`, repeat both if the second is
  refused. Interpret them unless the first is sure to reach plain memory.
- A slot that uses `PR` goes to the interpreter if the core sets `PR` after the
  slot. `Flow` has nothing that happens after a slot.
- An instruction that sets FPSCR can guess the next context and interpret if the
  guess is wrong. One that can let an interrupt in has to stop the clock with
  `Clock::stop` and end the block.
- `Subject::events` lets the core raise interrupts between runs and shorten the
  deadline to the next event. A block that skips an idle loop can read
  `Clock::remaining()`; the interpreter should still take one turn at a time.
- SH-4 DMA can wrap to the start of RAM. Call `CodeMap::wrote_range` once for
  each side of the wrap, using offsets in RAM, not bus addresses.
- The [SH-4 Software Manual](https://www.renesas.com/en/document/mas/sh-4-software-manual)
  (rev. 6.00, §6.2.2) specifies `7fbfffff` for a single-precision NaN result,
  also what [Flycast in strict mode](https://github.com/flyinghead/flycast/blob/fbe185a064750d94dea8d6a81657a1a89b49d1a9/core/hw/sh4/sh4_core.h)
  produces. The [Dreamcast interpreter](https://github.com/nchapman/retroflux-dc/blob/38ff2e778cbc7281ff65fb2f6d57a0b8f334f431/src/sh4/fpu.rs)
  and the recompiler agree on `7fc00000`, not the hardware value. Change them
  together if the port adopts the hardware convention. SH-4 only needs nearest
  and toward zero; leave the other rounding modes for N64.

## Hosts

The [build script](../crates/retroflux-recompiler/build.rs) selects a generator
for supported ARM64, x86-64 and 32-bit ARM (ARMv7 with NEON) targets.
`Compiler::new` returns `None` on other targets, including iOS, or when the
host won't allow executable memory. The core can still interpret.

32-bit ARM exists for PSX on small handhelds. Other cores target 64-bit hosts.
These rules keep it from holding the rest back:

- Each host is a module behind one `Assembler` interface. Shared code never
  asks which host it is on.
- A value never spans two host registers. When 64-bit values arrive, 32-bit ARM
  will not have them.
- A host that lacks an operation says so in one place, and those instructions
  go to the interpreter. Today every host can do every operation, some of them
  with a call, so there is no such mechanism. The first 64-bit value should add
  it. 32-bit ARM does not check nearby accesses together or keep bursts.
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

## JIT preflight

The portable [processor tests](../crates/retroflux-recompiler/tests/processor.rs)
skip lockstep comparisons when no compiler is available. On a host where you
expect generated code, run this from the workspace instead of inferring JIT
coverage from a passing test suite:

```sh
cargo test --locked --release -p retroflux-recompiler --test processor -- --ignored --exact jit_preflight --nocapture
```

The preflight fails if it cannot create a compiler. It compares the first
1,000 seeded programs with the interpreter and prints `Compiler::stats` for
each deadline mode. Each must have `runs > 0`: entries from Rust into
generated code. `blocks` counts blocks generated, even if never entered. A
single entry can run several linked blocks, so `runs` isn't an instruction
count or a percentage of the program.

This proves execution only for the test processor in this process. Selecting a
recompiler option in a core or [Lab suite](suites.md#port-integration-and-shortcut-tests)
requests an engine. It does not show that the core entered generated code.
For that, check the increase in `runs` on the core's own compiler over the
workload in the host you are testing. Counters are cumulative, even across
`Compiler::clear`. Without that observation, report the request and leave
coverage unknown.

## Checking a change

`mise run recompiler:check` tests the crate on this host. The
[workflow](../.github/workflows/recompiler.yml) repeats it on ARM64 and x86-64,
and runs the 32-bit ARM code under emulation. Emulation shows that code is
right, not that it is fast. Do not test x86-64 that way: QEMU 10 decides before
rounding whether to flush a result, and processors after it.

Tests compare random operations and random programs with a plain
interpreter. Before trusting a new test, plant a mistake and see that it fails.

For a timing shortcut, compare each charge using
[`retroflux_test_host::cost::check`](../crates/retroflux-test-host/src/cost.rs).
Keep independent, identically initialized state for the exact and fast paths.
To reproduce a failure, reset both and the input generator, then rerun the
first `difference.trial + 1` operations. A previous access may have changed
the cost of the failing operand.

`mise run recompiler:bench -- --base <known-good>` shows what a change costs. It
builds both versions with today's [cases](../crates/retroflux-recompiler/examples/recompiler_bench.rs),
small guest programs that each stress a few paths: memory that hits or misses,
calls, bursts, jumps, generating code and so on. It fails if a guest ends in
another state, if a case takes 10% more host instructions (`--limit`), or if all
of them together take 2% more (`--mean-limit`). It names cases that got more
than 2% slower, which a change should explain.

Instructions repeat where times do not: two copies of one build differ by less
than 1% on a quiet Mac, except in the smallest cases (3%), and not at all on
Linux, which needs Valgrind. The workflow compares each pull request with its
target, and each push with what was there before, on Linux ARM64, Linux x86-64
and 32-bit ARM. Windows and macOS share those code generators, and are not
counted there. Many small steps can still add up, so compare with the last
release before the next one.

If the old version cannot build today's cases, it runs its own. Give a case
another name when you change what it does, so that the two are not compared.

No case covers a full code cache, accesses that take any address
(`Builder::retry` with `rounds`), or x86-64 processors without fused
multiply-add.

That finds large regressions, not all of them. It does not see caches, branch
prediction or how often a game takes each path. So changes to the generated code
also need a guest: compare digests and frame times of whole games, against a
second copy of the old build to see the noise. If you add a path, add a case.

### Accepted cost

Contexts, exact exits and refused stores cost PSX about 1% of frame time on
Tekken 3 and 3 to 4% on Crash Bandicoot, Wipeout and Spyro, against the engine as
imported (macOS ARM64, 600 frames, 2 trials, identical digests, 0.5% between two
copies of the same build). Whole frames still run 2.3 to 6.4 times as fast as with the
interpreter, measured before that change. Checking the code map before looking
for a store in its own block did not help.

The changes for Dreamcast moved PSX by -0.5% to +0.9% in host instructions, in six
games with identical digests (macOS ARM64, 300 frames, 2 trials, both builds with
one codegen unit). Generating a block takes longer, and accesses that were
checked together but miss take a longer way. Compare such builds with one
codegen unit: otherwise the compiler divides the core differently, which alone
moved these games by about 1%.

Simple loads and stores skip burst delivery and clock handling, but still check
the addresses and lengths that generated code relies on. Omitting those checks
lets a safe `Machine` implementation invalidate live pointers. Compared with
that unchecked version (`9e0dc73`), checking costs 34% more instructions in
`misses-simple` and 48% in `foreseen-simple` on macOS ARM64. Both still cost
less than the corresponding full callbacks (`misses-near`, `foreseen-near`).
