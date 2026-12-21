# CPU toolkit adoption plan

**Decision:** Adopt [`retroflux-cpu`](../crates/retroflux-cpu/src/lib.rs) as the single CPU implementation framework for eight CPUs across six emulator repositories. Commit to the architecture, not the current API. Develop the API by porting the same substantial slice across all eight CPUs, reviewing the results together, then improving the framework **and** its callers before starting the next slice.

**Status:** Six slices completed locally on `feature/cpu-toolkit` in Retroflux and the six guest repositories. See [adoption results](cpu-toolkit-results.md) for revisions, checks and remaining performance gaps. Do not merge to `main` or push. **Pico is out of scope.**

## Starting point

At the start, the SM83 and Z80 pilots had complete opt-in interpreters. The R3000A pilot covered only part of the instruction set. The other ports brought existing implementations, not blank slates. Use what is already correct; replacing a decoder does not require rewriting the machine.

At shared revision `a13f4ae`, the refined Game Boy and Sega pilots matched all 159 frozen routes (504,383 frames). Of the 109 routes with completed paired timings, 105 were faster than stock and none exceeded +2%. The 50 Genesis routes passed correctness replay but their refined timings were not saved. Two Game Boy synthetic busy loops still exceeded +2%. These are pilot results, not qualification of the other ports or a promise of uniform speedups.

The decision is to optimize one path, not keep two until every benchmark favors the new one. Preserve historical comparisons in Git and evidence in the port docs. Do not keep an old interpreter as an execution option, fallback, test oracle or benchmark-only copy.

## Ownership

One engineering agent owns each CPU for a round. The coordinating maintainer owns the shared [library](../crates/retroflux-cpu/src/lib.rs), [decoder macros](../crates/retroflux-cpu-macros/src/lib.rs), common repository files, integration and final review. Give agents sharing a repository disjoint module boundaries; route cross-cutting edits through the maintainer.

| Agent | Repository | CPU and starting area | What it tests in the API |
| --- | --- | --- | --- |
| 1 | `retroflux-gb` | SM83 · `src/cpu/` | Compact families, flags, cycle-sensitive retirement |
| 2 | `retroflux-genesis` | Z80 · `src/z80.rs`, `src/z80/` | Prefixes, indexed operands, irregular instructions |
| 3 | `retroflux-genesis` | 68000 · `src/m68k.rs`, `src/m68k/` | Effective addresses, variable lengths, operand sizes |
| 4 | `retroflux-nes` | Ricoh 2A03 · `src/cpu.rs`, `src/cpu/` | Unofficial instructions and bus-visible addressing |
| 5 | `retroflux-snes` | 65C816 · `src/cpu/` | Variable register widths, banked addressing, mode changes |
| 6 | `retroflux-snes` | SPC700 · `src/apu/smp.rs` and its tests | Irregular byte encodings, memory-to-memory operations |
| 7 | `retroflux-gba` | ARM7TDMI · `src/arm/` | ARM and Thumb, conditions, shifter, pipeline behavior |
| 8 | `retroflux-psx` | R3000A · `src/cpu.rs`, `src/cpu/` | Fixed-width RISC, delay slots, exceptions, pending loads |

The maintainer handles manifests, lockfiles, Lab pins, feature removal, shared task definitions and changes spanning agents’ files. Coordinate builds and verification per repository. Do not run competing performance measurements in parallel.

## Architecture rules

**The framework owns mechanical complexity. The emulator owns architectural complexity.**

- Keep one authoritative implementation per CPU. Remove selection flags, dispatch switches, duplicate handlers and obsolete test infrastructure as their replacements land. Retain useful machine helpers and behavior tests. Git is the archive.
- Keep instruction definitions close to ordinary Rust. Prefer explicit guest code over a configurable abstraction that is harder to read. No universal CPU superclass, bus interface or instruction lifecycle.
- Direct execution must not require a runtime instruction IR, allocation by the toolkit, recording, a compiler, a JIT or a production dependency on Lab. Keep the shared toolkit safe Rust. Symbolic evaluation is optional, not a second interpreter.
- Preserve observable fetch order, memory effects, timing, faults, interrupts and state compatibility. Never hide a bus access behind an abstraction that changes when or how often it occurs.
- Follow [port verification](port-verification.md#first-session) and each port’s instructions. Read the pinned upstream source. Record revision, license, attribution and file-specific notices. Keep guest-specific licensed implementations in their guests; only independently useful, appropriately licensed machinery belongs in the MIT toolkit.
- Use trusted builds and approved frozen inputs. Keep ROMs, firmware, saves, recordings, endpoints, private configuration and credentials out of Git. No new gameplay recording is required by this plan.

## How every round works

1. **Define the slice.** Inspect branch tips and working trees. Record the common SDK revision, affected modules, observable behavior, verification commands and known gaps. Give every agent the same framework revision, the relevant port instructions and a clear ownership boundary. Each slice must leave runnable CPUs, not scaffolding.
2. **Implement in parallel.** Agents use the existing public API and change their assigned guest code and tests. They may introduce a small local helper to demonstrate a missing capability. They must not fork or edit the shared framework, change common pins, silently weaken checks or retain an alternate interpreter. Report blockers rather than burying them in workarounds.
3. **Review across CPUs.** The maintainer reads the actual diffs, not just summaries. Compare similar operations side by side. Look for repeated extraction, casts, flag math, awkward borrowing, duplicated dispatch, missed timing boundaries and compiler tricks. Ask which implementation a new author would prefer to maintain.
4. **Refine the API centrally.** Choose the smallest change justified by the evidence. Add focused tests and examples in Retroflux. Breaking changes are acceptable on these branches. Validate and commit the shared changes before pinning guests to that revision.
5. **Fix the implementations.** The maintainer revises the agents’ work to use the improved API, propagates good patterns across ports, removes temporary helpers and updates affected tests and docs. Reconcile shared files once per repository. Do not leave earlier guests on an older idiom.
6. **Verify and commit.** Run the [appropriate checks](#verification-and-feedback-time), review integrated changes, fix material findings and re-run affected checks. Commit verified changes locally in each repository. End the round with all six guests on the same shared revision and a short record of results, blockers and decisions for the next round.

### Required agent handoff

Each agent reports the files changed, behavior covered and checks actually run, plus answers to these questions:

- What was straightforward? What required boilerplate, workarounds or compiler knowledge?
- Where did the API make it easy to express incorrect behavior? Give a concrete example.
- Which local helper might work for another CPU? Which behavior must remain guest-specific?
- What would a better call site look like? Show a small before/after example rather than designing a private framework.
- What changed in performance, generated code or code size? Distinguish measurements from hypotheses. What remains unverified?

### How to decide what becomes shared

| Evidence | Maintainer response |
| --- | --- |
| Several agents independently implement the same operation | Compare semantics and extract the common part if it simplifies the callers. |
| One CPU needs a broadly useful mathematical primitive | Consider sharing it with explicit width and boundary tests. |
| Similar names hide different hardware behavior | Keep the distinction visible in the guests. For example, one CB selector means SWAP on SM83 and SLL on Z80. |
| A helper needs extensive configuration or is harder than plain Rust | Simplify it, keep it local or remove it. |
| Several guests depend on the same inlining or code-generation trick | Investigate the generator and measure the result across architectures. |
| A feature costs more to maintain than it saves | Remove it and migrate all callers in the same round. |

## Slice 1: Instruction definitions and dispatch

**Can every architecture express its complete instruction set naturally?** Replace classification and dispatch first. Existing semantic helpers may remain where they implement behavior rather than a second decoder. A checked outer match that delegates the whole instruction set to the old dispatcher is not a migration.

| CPU | Deliverable |
| --- | --- |
| SM83 | Make the checked base and CB paths permanent. Remove handwritten dispatch, feature selection and stock-only handlers. Preserve illegal-byte timing and whole-step specialization. |
| Z80 | Make the checked base, CB and ED families permanent. Consolidate index selection and repeated and indexed prefixes without changing fetches or refresh. |
| 68000 | Define the full family map, nested classifications, illegal encodings and extension-word boundaries. |
| 2A03 | Cover all 256 bytes, including unofficial instructions, and keep timing data consistent with dispatch. |
| 65C816 | Replace the local opcode-definition machinery with checked definitions. Preserve mode-dependent instruction lengths. |
| SPC700 | Express all opcode and operand classifications without maintaining a parallel table of instruction meanings. |
| ARM7TDMI | Define both ARM and Thumb maps. Resolve overlapping patterns and exceptional encodings explicitly; test ambiguous boundaries. |
| R3000A | Finish primary, SPECIAL, REGIMM and coprocessor spaces. Eliminate partial-handler fallback and preserve reserved-instruction behavior. |

**API review:** Nested and sparse spaces, typed fields, sign extension, register indices, encoding exceptions, coverage diagnostics and automatic specialization. Compare ARM and 68000 needs against the byte-oriented pilots. Avoid silent priority rules and giant literal expansions for wide words.

**Exit:** One authoritative instruction map per CPU, with explicit behavior for holes. No old decoder, fallback or framework selection flag. Preserve independent behavior expectations before deleting differential tests that require the old engine.

## Slice 2: Arithmetic, flags and bit manipulation

**Can authors express arithmetic once without re-deriving the same mathematics?** Compare concrete Rust and reusable `Word` operations. Share calculations, not architectural flag layouts.

| CPU | Deliverable |
| --- | --- |
| SM83 | Consolidate arithmetic, decimal adjustment, rotates, shifts and bit operations. |
| Z80 | Cover parity, signed overflow, carry chains, undocumented flags and 16-bit operations. |
| 68000 | Handle multiple widths, extend-bit operations, comparisons, shifts, rotates and BCD. |
| 2A03 | Express ADC/SBC, comparisons, shifts, rotates and composite unofficial operations with 2A03-specific decimal behavior. |
| 65C816 | Handle width-dependent binary and decimal arithmetic, transfers and comparisons. |
| SPC700 | Consolidate byte and word arithmetic, carry operations, bit manipulation and decimal adjustment. |
| ARM7TDMI | Cover data processing, barrel-shifter edge cases, carry-out, multiplication and condition flags. |
| R3000A | Express integer operations, overflow traps, shifts, comparisons, multiplication and division. |

**API review:** Compare named results with tuples, signed overflow with unsigned carry, configurable intermediate carries and borrows, outgoing shift bits, rotate-through-carry, extraction, insertion, truncation and predicates. Decide which operations benefit from symbolic operands and which are clearer as ordinary integers.

An illustrative call site, **not a proposed signature to implement in advance**:

```rust
let result = lhs.add_with_carry(rhs, carry);
self.a = result.value;
self.flags.carry = result.carry;
self.flags.zero = result.zero();
self.flags.overflow = result.overflow;
```

**Exit:** Common arithmetic is tested, efficient and easier to read than the duplicated forms. The guest still decides which flags to preserve, whether to write a result and when to trap.

## Slice 3: Operands, addressing modes and memory access

**Can we reduce operand plumbing without obscuring the order of bus traffic?** Use the 68000 and 65C816 to challenge assumptions drawn from register machines.

| CPU | Deliverable |
| --- | --- |
| SM83 | Register-or-memory operands, pairs, indirect transfers, immediates and high-memory addressing. |
| Z80 | Register selection, index substitution, displacement addressing and indexed CB operations. |
| 68000 | Effective addresses, predecrement, postincrement, extension words and size-dependent accesses. |
| 2A03 | All addressing modes, page crossings, dummy accesses and read-modify-write sequencing. |
| 65C816 | Direct page, bank-relative, long, indirect, indexed and stack-relative accesses. |
| SPC700 | Direct-page selection, indirect addressing, memory-to-memory instructions and word accesses. |
| ARM7TDMI | Single and multiple transfers, pre/post-indexing, writeback, unaligned behavior and Thumb equivalents. |
| R3000A | Loads, stores, alignment faults, unaligned merging and delayed loads. |

**API review:** Typed selectors, immediate decoding, reusable address calculations, read/write patterns, borrow lifetimes, evaluation order and compile-time elimination of redundant selection. Compare what an abstraction saves against what the reader must infer about side effects.

**Exit:** Address calculations and access order are easy to audit. Verify ordered bus events, including exceptional paths. No new runtime indirection or universal memory interface.

## Slice 4: Control flow, execution boundaries and timing

**Which execution patterns can be made systematic without imposing one timing model?** Keep retirement, pipeline behavior and machine synchronization explicit.

| CPU | Deliverable |
| --- | --- |
| SM83 | Branches, calls, returns, interrupt arbitration, EI delay, HALT bug and STOP. |
| Z80 | Conditional and repeating operations, interrupt modes, HALT and prefix boundaries. |
| 68000 | Branches, traps, exceptions, supervisor transitions, stack sequencing and STOP. |
| 2A03 | Branch penalties, interrupts, BRK, stack sequencing and interrupt polling boundaries. |
| 65C816 | Native/emulation transitions, interrupts, block moves, WAI and STP. |
| SPC700 | Branches, calls, sleep/stop behavior and synchronization with the rest of the machine. |
| ARM7TDMI | Conditions, pipeline refill, ARM/Thumb transitions, exceptions and visible PC semantics. |
| R3000A | Branch delay slots, pending loads, precise exceptions, coprocessor boundaries and PC advancement. |

**API review:** Predicates, explicit outcomes, ordinary completion versus control-flow changes, timed memory operations, cycle accounting and whole-step specialization. Do not make PSX delay slots and SM83 interrupt retirement fit an invented common lifecycle.

**Exit:** Each CPU has one coherent execution loop. Tests cover observable boundaries across consecutive instructions, including interrupted, halted and faulting paths.

## Slice 5: Shared verification and semantic reuse

**Can the toolkit make a new CPU easier to validate than a handwritten interpreter?** Every agent audits their complete implementation, not just the arithmetic changed in Slice 2.

- Check encoding coverage, illegal instructions and field boundaries against independent expectations. Enumerating the decoder’s own output is not proof that its definitions are right.
- Consolidate exhaustive byte tests, practical word-space enumeration and boundary/property cases for wider values. Check flags, preserved state and failure paths.
- Verify memory ordering, processor mode changes and exceptional behavior. Keep focused regression cases for earlier divergences.
- Exercise selected real instruction calculations with both concrete and recorded inputs. Rebind inputs and compare results, not just expression shapes. Do not require recording in ordinary builds.
- Remove redundant local test infrastructure. Improve first-divergence reports so they identify the instruction, state and relevant bus events.

**API review:** Reusable input generation, field enumeration, flag assertions, lightweight probes, symbolic evaluation and diagnostics derived from instruction definitions. Keep the independent expected behavior separate from generated metadata.

**Exit:** Shared tests and helpers reduce real guest effort. Use pinned references, frozen gameplay, architectural expectations and preserved fixtures instead of retaining old interpreters. Verification must already run in earlier slices; this round consolidates it.

## Slice 6: Optimization, API consolidation and authoring guidance

**Would we choose to write the ninth CPU this way?** Profile and polish the sole maintained implementation of every CPU.

Each agent identifies expensive dispatch, repeated classification, redundant register selection, excessive expansion, temporary values, forced inlining, flag calculations and unnecessary memory operations. Report code-size and whole-machine tradeoffs as well as isolated speedups. Preserve all hardware-visible accesses.

The maintainer compares results across ports, improves generated code where warranted, removes competing idioms, reduces annotations and improves diagnostics and examples. Propagate the clearest solutions to earlier ports. Evaluate which semantics could support future compilation without adding a production compiler dependency. Update [authoring guidance](authoring-patterns.md), [port verification](port-verification.md) and [scaffolding](scaffold.md) so the toolkit is the standard starting point.

**Exit:** Eight idiomatic examples on a common revision, one execution path each, documented performance and a clear route for a ninth CPU. A new author should be able to define encodings, describe operands, write semantics, integrate timing and memory, and obtain useful compile-time and runtime checks without inventing a decoder or learning compiler tricks.

### Future experiment: dynamic recompilation

A dynamic recompiler (JIT) translates a block of guest instructions into native code at runtime and caches it for reuse. A hot loop could avoid repeated decoding and dispatch, and keep intermediate values in host registers. This is a research direction, not a change to the single-interpreter plan. Direct execution stays safe Rust and needs no compiler.

**Share the compiler machinery, not the guest architecture.** Reuse `#[decoder]` encodings and generic `Word` arithmetic where possible. The [expression recorder](../crates/retroflux-cpu/src/record.rs) handles short, pure computations only. Don't chain its trees across instructions. Instead, try a bounded, flat intermediate representation (IR) that separates arithmetic from ordered effects such as bus reads, faults and retirement.

The guest decides where a block can run and when it must stop. On PSX, the instruction after a load can still see the old register value. A block must also preserve branch delay slots, respect device deadlines and match what the instruction cache would fetch, not just what's currently in RAM.

1. Evaluate short integer blocks in safe Rust. From identical starting states, compare registers, pending operations, cycles and ordered bus effects against the current interpreter at each exit.
2. If that works, trial an optional native backend such as Cranelift outside the toolkit. Review generated memory accesses, executable memory and calls into generated code as a separate safety boundary.
3. Verify frozen replays and save-state restores. Measure compilation cost, warm execution and end-to-end elapsed time separately. Faster dispatch won't accelerate GPU or audio work.

## Verification and feedback time

Separate fast feedback, correctness and performance characterization. A full repeated benchmark campaign is not the inner loop. The time budgets below are goals to measure, not reasons to skip required checks.

| When | Evidence |
| --- | --- |
| During implementation | Focused instruction, arithmetic and bus tests, small benchmarks and representative gameplay samples. Aim for feedback in under 30 seconds. |
| End of each slice | Run `mise run check` in each changed repository, the full automated suite if not included, applicable release tests, targeted benchmarks and representative frozen gameplay. Aim for routine validation in minutes, not a repeated full campaign. |
| Major execution changes | Run full [frozen correctness replay](port-verification.md) for affected systems, including applicable reset, state, save and native/export checks. Slice 1 affects every participating CPU. |
| Final consolidation | Characterize all systems with digest-checked workloads, repeated paired measurements where needed, lifecycle checks and fresh holdouts if available and approved. Distinguish measured results, known gaps and blocked checks. |

Use [native workloads](native-workloads.md) and [paired comparisons](bench-compare.md) on an otherwise idle machine. Compare against a pinned historical build from Git when useful. Start with one paired pass, repeat noisy or regressing cases and reserve broad repetitions for final characterization. Keep correctness checks independent of timing; account for existing benchmark runners that replay each trial again to verify the digest. Do not silently remove verification to improve elapsed time.

Run long campaigns in manageable batches. Save results per completed batch, report progress and elapsed time, and make interruptions resumable. Record build revisions, workload identity, host, flags, pair counts, digest agreement, per-route outliers and the aggregation method. Track whether the fast subset actually predicts full-suite regressions. Treat a slowdown as work on the new path, not a reason to restore the old one.

For each round, record **what changed, why the API changed or stayed put, what passed, what failed, what was not run and what the next round should address**. Never report a missing measurement as a pass or reference self-replay as candidate parity.
