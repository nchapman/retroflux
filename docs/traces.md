# Compare Game Boy instruction and CPU bus traces

Use [`retroflux-lab diff`](diff.md) for unmodified libretro cores. Use
`retroflux-lab diff-trace` to find the first **instruction snapshot** or **CPU bus
access** at which two instrumented machines disagree. Capture once, then
compare offline. The comparison runs no core code and keeps only a bounded
history in memory. There is no per-record IPC or tracing overhead in the SDK
or normal playback.

## Capture a reference

On macOS with a C++17 compiler and `xxd`, keep `gambatte-libretro` beside `retroflux`.
The local repository must contain the pinned commit below; no particular
checkout or clean worktree is required. From `retroflux`:

```sh
mise run build
mise run gambatte:trace

target/debug/retroflux-lab trace --adapter target/gambatte-trace \
  --model dmg --instructions 100000 --output target/reference.rft "$ROM"

target/debug/retroflux-lab trace --adapter target/gambatte-trace \
  --model dmg --bus-events 250000 --output target/reference-bus.rft "$ROM"
```

The task builds a **local test executable**, not a core library. It verifies
both DMG and CGB against generated programs with independent expectations
for addition, flags, a CB-prefixed swap, RAM accesses and a branch. `trace`
executes the adapter as trusted native code. Use an uncompressed 32 KiB–8 MiB
cartridge. Use `--model cgb` for forced Color mode. No BIOS or saves; controls
are neutral unless you supply an input recording. Pick a reproducible program;
a core reading a wall clock may diverge from itself.

Choose exactly one budget: `--instructions N` for register snapshots or
`--bus-events N` for individual CPU accesses. The latter can end mid-instruction,
even between the two opcode bytes of a CB instruction. The CLI accepts 1 to
10,000,000 records and caps runs at 60 seconds.
The reference also limits itself to 30 seconds (and, for neutral traces,
1,200 `runFor` calls) so a permanently halted CPU cannot stall capture.
A short run is an error, not a successful match. The CLI never overwrites an existing output file.

## Trace a gameplay recording

If [frame comparison](diff.md) finds a difference at step 603, replay the
[same input recording](recordings.md) and start tracing a few steps earlier:

```sh
target/debug/retroflux-lab trace --adapter target/gambatte-trace \
  --replay-input target/route.rfr --from-frame 600 --model dmg \
  --instructions 30000 --output target/route-reference.rft "$ROM"

target/debug/retroflux-lab diff-trace --reference target/route-reference.rft \
  --candidate target/route-candidate.rft --history 16
```

Use `--bus-events N` instead of `--instructions N` to inspect memory accesses.
`--from-frame` is one-based (default 1). Both machines still execute the
entire prefix from power-on. Only the output is trimmed. A late trace can
miss the original cause: move the start earlier if the first record already
differs. Choose a budget that fits before the recording ends. There is no neutral
tail or partial output. Recordings for CPU tracing are limited to 10 million steps.

The reference reproduces the pinned single-player Gambatte defaults, not
arbitrary core options. Only player one's Game Boy controls affect execution.
Opposing directions cancel; X/Y turbo A/B for two steps on, two off. Each
step samples input before checking for duplicate frames. Gambatte runs in
2,064-sample chunks until a blit, accounting for duplicates with 35,112
samples per frame. A duplicate consumes an input step but emits no CPU events.
Do not approximate steps by dividing a CPU timestamp by 70,224. Other cores
or settings may schedule input differently.

Recording traces include the recording checksum, starting step and each record's
frontend step. `diff-trace` refuses mismatched recordings or starting steps and
reports step misalignment even with `--ignore-timing`. CPU timestamps stay
relative to the first power-on fetch, including all skipped steps.

## Emit a native Rust trace

A port can write a candidate directly from a test or example. No libretro
export, subprocess or change to the `Emulator` trait is needed. For a sibling
project:

```toml
[dev-dependencies]
retroflux-trace = { path = "../retroflux/crates/retroflux-trace" }
```

```rust
use retroflux_trace::sm83::{Instruction, Model, Writer};
use std::io::{self, BufWriter};
use std::fs::File;

fn capture(rom: &[u8], count: u32, fetches: impl Iterator<Item = Instruction>) -> io::Result<()> {
    let file = BufWriter::new(File::create_new("candidate.rft")?);
    let mut trace = Writer::new(file, Model::Dmg, rom, count)?;
    for fetch in fetches.take(count as usize) {
        trace.push(fetch)?;
    }
    trace.finish()?;
    Ok(())
}
```

Record at the **first opcode fetch** of each instruction, starting at the
post-boot entry point. Snapshot PC, SP and registers before execution, then
attach the actual opcode. For `CB xx`, attach `0xCB00 | xx` to the original
snapshot; don't emit a second record. Never read the bus again to trace it.
`ticks` counts CPU T-cycles from zero at the first fetch, including idle time
and interrupt entry. An interrupt or HALT wait isn't a synthetic instruction.
Materialize the architectural flag byte, not a lazy internal representation.
Bound emulated time as well as fetch count in the native test harness.

For bus mode, use `retroflux_trace::sm83::bus::{Event, Kind, Writer}` with
`sm83::Model` and the same `new`, `push` and `finish` calls. For example:

```rust
use retroflux_trace::sm83::{Model, bus::{Event, Writer}};
use std::io::{self, BufWriter};
use std::fs::File;

fn capture_bus(rom: &[u8], count: u32, accesses: impl Iterator<Item = Event>) -> io::Result<()> {
    let file = BufWriter::new(File::create_new("candidate-bus.rft")?);
    let mut trace = Writer::new(file, Model::Dmg, rom, count)?;
    for event in accesses.take(count as usize) {
        trace.push(event)?;
    }
    trace.finish()?;
    Ok(())
}
```

Start with a `Kind::Fetch` at tick zero. Record **both** bytes of `CB xx`
as separate fetches, immediate operands and CPU data reads as `Kind::Read`,
and CPU writes as `Kind::Write`. Capture the actual byte read or driven by the
CPU at the access, not the memory contents after a write. For example,
`LD (HL),$0F` with HL=C000 at entry produces a fetch of 36 at 0100 (t=0),
a read of 0F at 0101 (t=4) and a write of 0F at C000 (t=8). Include CPU
stack accesses, but not DMA transfers, PPU accesses or diagnostic reads.
Idle cycles produce timestamp gaps, not events. As for instructions, use CPU
T-cycles, not video dots, and strictly increasing times after the first fetch.

For a native recording capture, use `retroflux_trace::sm83::recording::Recording::open(path,
rom, first)`. Iterate `recording.buttons()` from the **beginning** (one byte per
frontend step; bits 0–7 are A, B, Select, Start, Right, Left, Up, Down).
Supply each byte to the port before stepping it.

`Recording::open` uses Gambatte's mapping. If your export maps controls differently,
use `Recording::open_with_mapper(path, rom, first, |mask| port_buttons(mask))`
with the same conversion your export uses. The closure receives player one's
raw `u16` joypad mask once per step in order, **including pre-roll**, and
returns the Game Boy byte above. It can keep state across calls. For example,
a port that ignores X should not inject Gambatte's turbo A presses. The
checksum still identifies the original recording, not either mapping.

Construct
`recording::Writer::new(out, &recording, format, model, count)` and, starting at
`first`, call `writer.push(step, Record::Instruction(snapshot))` or
`writer.push(step, Record::Bus(event))`, then `finish()`. Use the one-based
step and original T-cycle timeline. The writer does not run the emulator.

## Investigate a divergence

For an agent comparing two emulators, start with `investigate`. Supply two
already captured SM83 **bus** traces with the same ROM, model, input identity,
starting step and event budget. This is offline; it neither runs a core nor
recaptures the case. If [diff](diff.md) reported a `system` byte offset, use
that offset to track writes while still comparing **every** bus event:

```sh
target/debug/retroflux-lab investigate \
  --reference target/reference-bus.rft --candidate target/candidate-bus.rft \
  --system-offset 0x123 --history 4
```

Omit the target to locate the first divergence alone. Use `--address 0xc123`
instead for a logical CPU address (excludes its echo). Physical WRAM offsets
include mirrors: `$C123` and `$E123` both map to `system:0x123`. DMG offsets
`0..0x2000` and CGB fixed-bank offsets `0..0x1000` are supported, upper bound
exclusive. Switched CGB offsets are blocked: existing bus traces don't record
which bank was mapped. Use a logical query if that's what you mean.

Read one JSON object (`schema: retroflux.investigate.v1`) from stdout:

- **0 `matched`**: `first_difference` is null. This means equal observed bus
  events in this window, not gameplay parity. `count` is the full event count.
- **1 `different`**: `first_difference` is a one-based index. Inspect
  `changed_fields` and the final entry in each side's `history`. `--history`
  retains 0–64 preceding events per side (default 4), plus the mismatch.
  Comparison includes frame, ticks, kind, logical address and value. Optional
  physical annotations are evidence, not another equality condition.
- **2 `blocked`**: read `error`, correct the capture or target and retry. A
  malformed tail invalidates even an earlier difference. CLI syntax errors
  instead use stderr and exit 2.

`reference` and `candidate` each retain the `last_fetch`, targeted `last_write`
and `fetch_before_write` through the mismatch (or end on a match), even outside
history. Missing evidence is null. Numbers are decimal; `frame` is null for
neutral captures. Use `rom_blake3`, `model` and `recording` to identify the
run. A fetch can be a CB continuation or precede interrupt entry. A CPU write
need not reach storage. These traces do not include DMA writes. Don't infer a
responsible instruction or cause solely from proximity.

### Reproduce with the Game Boy port

Use trusted checkouts of Gambatte and `retroflux-gb` (tested at `c751bc7`).
From Retroflux, with the Rust toolchain available:

```sh
# Native SDK view, built in a temporary workspace with the local SDK.
tools/gb-inspect/run.sh ../retroflux-gb
# Two independent captures using the port's existing, pinned trace writer.
mise run gambatte:trace
(cd ../retroflux-gb && cargo build --locked --features trace --example rft)
RETROFLUX_TRACE_ADAPTER="$PWD/target/gambatte-trace" \
RETROFLUX_GB_TRACE="$PWD/../retroflux-gb/target/debug/examples/rft" \
  cargo test --locked -p retroflux-lab --test trace investigate_gb -- --ignored --nocapture
```

Both probes generate their own cartridges. The native CGB probe checks a bank
switch, aliases, retained bytes and unchanged snapshots. The DMG test compares
29 events with A held, then repeats with X held. Only Gambatte maps X to turbo
A: the first difference must be JOYP read #27, not the earlier echo write #15.
The test uses legacy input so the port's existing reader can replay it.

## Inspect one CPU address

To check which recording step contains a write, query each bus trace separately.
No core, ROM or input recording is needed:

```sh
target/debug/retroflux-lab inspect-trace target/route-bus.rft \
  --address 0xcffb --kind write --frames 1-2
```

```text
#42 frame=2 t=65956 Write address=CFFB data=6A
```

`#42` is the one-based record number in the original trace, not the match
count. `frame` is the recorded recording step, not inferred from T-cycles (`t`).
Neutral traces omit `frame` and reject `--frames`. The optional range is
inclusive and one-based (use `2-2` for step 2). Omit `--kind` to include
fetches, reads and writes, or select `fetch`, `read` or `write`.

Supply a 16-bit CPU address in decimal or `0x`-prefixed hex. Map physical
memory offsets yourself. Inspection doesn't resolve banks, match echo
addresses or reconstruct DMA transfers. It streams matches in trace order
and validates even records outside the query. Exit status 0 includes no
matches (empty output); on status 2 discard any partial output. Matching
accesses don't imply equivalent traces. Use `diff-trace` for strict comparison.

## Compare

```sh
target/debug/retroflux-lab diff-trace --reference target/reference.rft \
  --candidate candidate.rft --history 8

target/debug/retroflux-lab diff-trace --reference target/reference-bus.rft \
  --candidate candidate-bus.rft --history 8
```

`diff-trace` detects the format from the file magic and rejects mixed formats.
The ROM hash and model must match. By default, record counts must also
match and every record is compared in order. `--history` keeps 0–256
preceding matching records. A difference **before #4** often originates in
instruction #3 or an intervening event. For example, a faulty `SWAP A` might
leave `A=10` and `F=20` instead of `A=01` and `F=00`. The report lists the
previous fetches, both full snapshots and the fields that differ. Bus reports
instead identify the first differing event by index, kind, address, data and
time. `--ignore-timing` skips only the T-cycle comparison, not the order or
content of records. History then shows reference times. Use this to diagnose
a mismatch, not to claim [port parity](design.md#match-the-oracle-first).
Both streams must still have valid increasing timestamps. Exit codes: 0 match, 1 divergence,
2 invalid input or capture error.

Instruction snapshots are pre-execution observations: request one more fetch
to see the last instruction's register effects. Bus events show memory accesses
but not register state. Neither captures IME, video or audio. Use traces to
explain a mismatch, then verify the fix on the original frozen route.

The reference reports **Gambatte's accesses**, not a reconstructed hardware
bus. That includes the interrupt-entry stack pushes but excludes internal
HALT checks. The pinned implementation skips some reads, such as operands
of untaken conditional branches and STOP padding. Its placement of internal
cycles around PUSH and RST may differ from another implementation. Match the
observable behavior of the pinned build, not a hypothetical hardware trace.

### Compare selected bus events

If an extra operand read hides a later opcode difference, compare only fetches.
To check STAT polling, compare reads of CPU address `0xff41`:

```sh
target/debug/retroflux-lab diff-trace --reference target/reference-bus.rft \
  --candidate candidate-bus.rft --kind fetch

target/debug/retroflux-lab diff-trace --reference target/reference-bus.rft \
  --candidate candidate-bus.rft --kind read --address 0xff41
```

Either filter enables **filtered comparison** and requires two bus traces.
`--kind` accepts `fetch`, `read` or `write`; `--address` accepts a 16-bit
CPU address in decimal or `0x`-prefixed hex. With both, an event must match
both. The first selected event on each side is compared with the first on
the other side, then the second with the second, without resynchronizing.
Recording identity, starting step and selected events' steps still have to match.
`--ignore-timing` skips only the comparison of original T-cycle timestamps.

On mismatch the report shows how many events matched the filter on each
side and numbers differences within the selection. Each side's `#` is its
original one-based bus event index; history shows preceding selected reference
events. Both files are validated through the end, including skipped events.
Raw budgets may differ because one machine can emit more unrelated accesses.
Check the reported budgets: even equal budgets can end at different points
in execution. An extra selected event on either side is a difference (exit 1),
which can reflect the capture boundary. If neither trace has a selected event,
there is no evidence to compare (exit 2). Exit 0 means only that the nonempty
selected streams agree, **not** that the whole traces match.

## Adapter and file contract

For a neutral (v1) trace, an external `--adapter` receives `dmg|cgb N` for
instructions or `dmg|cgb N bus` for bus events. Read the cartridge from stdin and write exactly `N` (decimal)
raw records to stdout, without a header. Use stderr for diagnostics and exit
nonzero on failure. `Instruction::write_to` and `bus::Event::write_to` emit raw
records; the respective writers produce complete files. `sm83::TraceReader`
auto-detects either file format. All integers are unsigned little-endian:

- Header (45 bytes, supplied by `trace` or a native writer): seven ASCII bytes
  `RFXSM83` (instructions) or `RFXSBUS` (bus), version byte `1`, model byte
  (`0` DMG or `1` CGB), u32 record count, then 32 bytes of BLAKE3 over the
  cartridge.
- Instruction (22 bytes): u64 ticks; u16 PC, opcode and SP; u8 A, F, B, C, D, E, H, L.
- Bus event (13 bytes): u64 ticks; u16 address; u8 data; u8 kind (`0` fetch,
  `1` read, `2` write); u8 reserved (must be zero).

For a recording (v2), append three arguments: `movie ROM_BYTES FIRST_STEP`
(decimal sizes). Stdin is exactly ROM_BYTES cartridge bytes followed by the
mapped button bytes above, including the prefix, through EOF. Do not read
a path from a recording. Replay from step 1 and emit exactly N records from
FIRST_STEP onward. Prefix each raw record on stdout with its u32 step.
The file header uses version byte 2 and extends the 45 bytes above with
the 32-byte recording checksum, u32 FIRST_STEP and u32 total recording steps.
All other fields keep their v1 encodings.

Keep captures private and local. One million instructions take about 22 MB;
one million bus events take about 13 MB. Recording records add 4 MB per million.
Don't commit ROMs, traces or executables.

## Reference provenance

`tools/gambatte-trace/build.sh` reads a Git archive of
[libretro/gambatte-libretro at c29be25](https://github.com/libretro/gambatte-libretro/tree/c29be25df4e65241cb91830f138e2ef93a4cbdbd)
into a temporary directory. It instruments CPU fetches and memory accesses,
using the core's flag helpers on copies for instruction snapshots. It does
not edit the source checkout, depend on a RetroArch implementation or link
Gambatte into Retroflux. Gambatte credits Sindre Aamås and other contributors;
see upstream `COPYING` (GPL version 2) and individual file notices. The local
instrumented build contains GPL code. Do not distribute it as a Retroflux
artifact. Record the exact reference and candidate revisions with results.
