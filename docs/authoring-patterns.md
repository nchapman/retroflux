# Optional building blocks for emulator authors

Start with `Emulator` and one trusted native test. Add the pieces that
match the hardware. There is no required scheduler, CPU model, device tree,
state format, clock provider or diagnostic interface. The architectural
lesson from [Mesen](mesen.md) is to share services **across** unlike
machines, not make the internals of those machines alike. Even two CPUs
on one board may need different debuggers.

## Run the pieces together

The synthetic [lamp board](../crates/retroflux-test-host/examples/lamp.rs)
uses a 150 Hz oscillator, 60 Hz refresh and a host-owned meter. The first
three refreshes see 2, 5 and 7 complete oscillator edges. Restoring at the
third refresh must preserve the half-edge or the next frame will be wrong.
The example checks cold replay, restore, reset and observation before writing
one report. No game, external core or project configuration is needed.

```sh
cargo run --locked -qp retroflux-test-host --example lamp > lamp.json
cargo run --locked -qp retroflux-lab -- capabilities lamp.json
cargo run --locked -qp retroflux-lab -- inspect-state lamp.json --component lamp
```

| Need | Choose | Keep in the machine |
|---|---|---|
| CPU execution | [retroflux-cpu](#write-a-cpu) | fetch, state, access order, faults and retirement |
| Generated code for a CPU that is too slow to interpret | [retroflux-recompiler](recompiler.md) | interpreter, decoding, cycle costs, faults, devices and event timing |
| Offload ordered batches (drawing, decoding) | [retroflux-worker](#lend-work-to-a-thread) | backlog, failure recovery and when results become visible |
| CHD, CUE or playlists | [retroflux-disc](../CORE_SDK.md#mount-a-disc-image) | supported formats, guest addressing, drive timing and save identity |
| Stable binary snapshots | [retroflux-state](state-codecs.md) | version policy, valid combinations, commit after validation |
| Banked addresses or persistent transfers | [SDK storage](storage.md) | selection, side effects, ownership boundaries |
| Fractional clocks, epoch, entropy or sampled input | [retroflux-time](time.md) | deadlines, rate changes and external input policy |
| Stereo level transitions | [retroflux-signal](signal.md) | device, mixing law, gain and filtering |
| Fixed-point audio arithmetic or stereo staging | [retroflux-dsp](dsp.md) | quantization points, filter coefficients, history and overflow policy |
| Self-consistency tests | [test-host conformance](conformance.md) | meaningful routes, reset expectations, required observations |
| State and capability queries | SDK `inspection` feature below | selected fields, safe boundaries and supported operations |
| Correlated execution | [trace timelines](timelines.md) | activity IDs and evidence of side effects |

These are independent dependencies. The CPU, math and codec crates don't
require the SDK. Normal playback never requests a diagnostic capture. Use
[native comparison](native-comparison.md) for two implementations, not a
conformance check. None of these replaces a frozen compatibility run.

## Lend work to a thread

Use [retroflux-worker](../crates/retroflux-worker/src/lib.rs) for work that
can overlap emulation, not to schedule the emulated machine. A batch owns its
inputs and reusable buffers. Start with `Mode::Inline`. After verifying the
result, try `Mode::Auto` with a fixed number of batches in circulation.

- **Choose the deadline first.** If a guest read needs the drawing result,
  take back the canvas at that read, even if the host finished earlier.
  Never branch on worker progress unless both paths give the guest the same
  result.
- **Choose what can be lost.** If a worker stops, discard speculative output
  and recompute from retained inputs, or fail the machine if it owned the only
  authoritative copy. Draining the queue does not roll back earlier results.
- **Test the schedule.** Compare inline, early and deliberately delayed runs
  at the same guest deadlines. Check interrupts and state as well as pixels.
  Use [test gates](../crates/retroflux-worker/src/tests.rs), not sleeps.

For CHD reads use the [existing cache](../crates/retroflux-disc/README.md#reading-a-chd)
before adding a worker of your own.

## Write a CPU

Start a new interpreter with [retroflux-cpu](../crates/retroflux-cpu/src/lib.rs).
The toolkit generates ordinary Rust dispatch, not an instruction stream to
allocate or interpret. The same CPU runs in tests, the native emulator and
the export. Keep one map per encoding space. The machine fetches a word
and charges the bus **before** calling the map.

For example, this toy byte ISA has four registers and an explicit reserved
space. Its add instruction reads both registers before writing either, so
aliasing is well defined.

```rust
use retroflux_cpu::{Word, decoder};

#[decoder(8, identify = mnemonic)]
fn execute(op: u8, regs: &mut [u8; 4], carry: &mut bool) -> Result<(), u8> {
    match op {
        Add("0000 dst:r2 src:r2") => {
            let sum = regs[dst].add_flags(regs[src], *carry, 0);
            regs[dst] = sum.value;
            *carry = sum.carry;
            Ok(())
        }
        Nop(0xff) => Ok(()),
        _ => Err(op),
    }
}
```

- Use `rN` for array indices, `bN` for small selectors, `bool` for a flag,
  and `uN` or `sN` for unsigned or sign-extended 32-bit operands. A dot
  ignores a bit. Omit the fallback on complete maps so gaps fail to compile.
  Overlaps include an example word; a gap reports its size and first
  missing word. Use unsuffixed literals for irregular maps, as on the
  65C816. A field binds a local, so give it a distinct name. The macro
  rejects collisions with parameters and preceding `let` bindings,
  including destructured names. It cannot see inside other macros.
- Resolve an operand into a small guest value when reading it has side
  effects. For example, fetch an indexed displacement once, retain the
  address through read-modify-write, and place dummy reads and cycle charges
  where the reference performs them. Don't hold a register borrow across
  a bus call. Delay slots, pending loads, interrupts and suspension belong
  in the guest loop, not in the decoder.
- Select the **word width** before computing flags. The last argument of
  `add_flags` selects a low-bit mask, not the sign bit. For a four-bit
  half carry use `0x0f`. For a trapping ADD or SUB without a carry input,
  use `overflowing_signed_add` or `overflowing_signed_sub`; handle the
  trap before writeback, as on R3000A. Use ordinary integers unless
  a calculation also needs a symbolic test. Only then make the pure part
  generic over `Word` and enable `record` in dev-dependencies.
- Check the map against independent encodings, not just `mnemonic` output.
  Use `byte_cases` for binary byte operations and `operand_cases` with
  chosen boundaries for wider operands. Include mixed status bytes: all
  clear and all set cannot distinguish carry from an adjacent bit.
  In recorded tests, use `Expr::Input(status).wrapping_bit(4)` for bit 4
  rather than calculating a width-dependent shift. Compare the rebound
  calculation **and** a real instruction with an independent expectation.
  The expression does not fetch, charge cycles or commit a result.
  Assert the first differing register, flag, ordered bus event or cycle
  before comparing whole routes.

### Choose a dispatch shape

Start with a direct match. Change the shape only for an architectural
reason or a measured bottleneck. None of these choices is a runtime switch.

| Shape | When to use it | Example |
| --- | --- | --- |
| Direct rows | Bind fields in the handler. Try `specialize` for hot byte maps when constant selectors eliminate inner matches. | NES and Z80 |
| Whole-step specialization | If the common retirement tail dominates, a single `Step("byte:b8")` row with `specialize` can inline execution and retirement for each byte. Check the code-size cost. | SM83 |
| Const table | A `const fn` decoder can build guest-owned handlers when the scheduler can suspend an instruction between bus operations. | SPC700 |
| Nested selectors | Preserve the fetched word, then match a small selector or split families before binding operands. Try `group = 3` on a complete map if every row fixes the top three bits. | R3000A and ARM7TDMI |

**Nested maps are checked separately.** If an outer map consumes a
prefix, don't let an adjacent row silently claim it. For example, Thumb
resolves conditional branches before advancing the pipeline. The inner
map uses `BlockTransfer("1100 load:bool rb:r3 list:b8")` and a separate
`AlreadyIssued("1101 ............")` arm that fails loudly if reached.
Test the boundary through the outer entry point. Use a real guest trap,
not `unreachable!`, for reserved words that can reach the map.

To see which rows execute on a frozen workload, use the
[decoder profiling workflow](profiling.md#profile-a-cpu-decoder).
Count work separately from timing it.

### Match the guest's carry convention

- **Borrow set** (Z80): pass the incoming bit to `sub_flags` and read
  `diff.borrow` directly.
- **Carry means no borrow** (ARM, 2A03): pass `!carry` and write
  `!diff.borrow`. In a generic helper accept `carry: W::Flag`, not a
  status word. A recording can pass `Expr::Input(status).wrapping_bit(29)`
  for ARM C; the same `!` works for concrete and recorded predicates.
- **Complement and add** (SNES): when the reference defines carry through
  the adder, supply the complemented operand at the guest width and use
  the adder's carries. Keep decimal correction local.

See the [adoption results](cpu-toolkit-results.md) for measured examples.

### Updating a pilot

The unused `plan = Type` decoder option was retired after the eight
ports moved to direct dispatch. Match the timed fetch itself; use
`identify` if you need a label without executing anything. This does not
affect `record::Expr`. Custom `Word` implementations now provide
`overflowing_signed_sub` and a flag type supporting logical negation.
Code matching recorded flags should handle `SignedAddOverflow` (formerly
`SignedOverflow`), `SignedSubOverflow` and `Not`. For `add_flags` and
`sub_flags`, `Overflow` shares the same `Chain` as the result, low flag
and full flag. Each output is evaluated independently against the snapshot.

## Load firmware separately from game content

In `Emulator::FIRMWARE`, list `FirmwareRequirement::required("boot.bin", 4096)`
or `FirmwareRequirement::optional("clock.bin", 256)` with exact filenames and
byte sizes. Chain `.blake3(digest)` for a specific revision. The combined size
cannot exceed 64 MiB. In `load`, borrow bytes with `config.firmware("boot.bin")`.
Copy any bytes needed later. Optional absence returns `None`; missing required
files, wrong lengths and mismatched digests fail before construction.
For a repackable arcade BIOS, `FirmwareRequirement::optional("bios.zip", limit)
.archive().beside_content()` accepts nonempty files up to the limit and lets
the export check beside the game before the system directory. Validate the
ROM set yourself. [Path and fallback rules](../CORE_SDK.md#full-path-content-and-firmware)
apply per file.

Use `Load::content(content).options(&choices).firmware(&files)` with
`NativeSession::<MyCore>::load` or `TestHost::<MyCore>::load`. For
[full-path loads](../CORE_SDK.md#full-path-content-and-firmware) start with
`Load::path(&path)` instead. Files are pairs of exact names and byte slices.
The [test host example](../crates/retroflux-test-host/tests/firmware.rs)
shows startup choices and per-machine isolation. The libretro export asks
the frontend for its [system directory](../crates/retroflux-libretro-sys/libretro.h#L866)
on each load. Provide a stable absolute UTF-8 path with regular files
under their exact declared names, not links. No working-directory fallback
is used. [Lab suites](suites.md#pin-firmware) verify and stage those files.

## Discover and inspect a loaded machine

Enable `features = ["inspection"]` on `retroflux-sdk` in the native
diagnostic build. Implement [InspectState](../crates/retroflux-sdk/src/inspection.rs).
Return `Capabilities` for this loaded build, model and settings. Use stable
component and clock names shared with traces. List known external influences
such as startup RAM entropy or microphone input. `host` and `unknown` are
warnings to the caller, not a license to suppress a comparison channel.
Declarations do not prove determinism or imply a libretro feature.

Call `session.inspection(domain, completed_steps, &[])` for discovery only,
or pass selected component names for sampling. Supply an opaque, reproducible
domain identifying build, content, settings, initial conditions and input
route. The caller owns that identity and step count. Count successful steps from
load without restarting on reset. Include any verified checkpoint prefix;
record a different route as a different domain. Step N ends timeline frame
N; the load boundary (0) has no timeline event. Use `serde_json::to_writer`
to serialize the returned `retroflux.inspection.v1` report. Don't publish
private data, paths, seeds or memory dumps in labels or text fields.

- `current`: safe at this boundary, possibly derived without bus reads.
- `materialized`: only valid through the supplied tick on the component's
  declared clock. Never run a deferred device to make the sample look current.
- `unavailable`: explicit reason, not a zero value. A component can also
  be advertised without a sample in this report.

Validate deserialized reports with `Report::validate`. Labels are nonblank,
without control characters, at most 128 UTF-8 bytes. Each list of named
items is limited to 128 unique names; field text is limited to 256 bytes.
Lab accepts one regular JSON file up to 8 MiB. `capabilities` omits field
values. `inspect-state` returns a single sample, with clock when declared.
For changes between two **current** samples in one replay, use:

```sh
retroflux-lab inspect-state later.json --component dsp --previous earlier.json
```

Only changed fields appear in `changes`; null means absent. Preserve tagged
signed and unsigned 64-bit integers when parsing. Both commands emit
`retroflux.inspection-query.v1`, exit 0 on a valid query (including an
explicit unavailable sample) or 2 if blocked. They read files only. They
neither execute the port nor independently verify the claimed identity or step count.
