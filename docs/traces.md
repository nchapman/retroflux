# Compare Game Boy instruction and CPU bus traces

Use [`retroflux diff`](diff.md) for unmodified libretro cores. Use
`retroflux diff-trace` to find the first **instruction snapshot** or **CPU bus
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

target/debug/retroflux trace --adapter target/gambatte-trace \
  --model dmg --instructions 100000 --output target/reference.rft "$ROM"

target/debug/retroflux trace --adapter target/gambatte-trace \
  --model dmg --bus-events 250000 --output target/reference-bus.rft "$ROM"
```

The task builds a **local test executable**, not a core library. It verifies
both DMG and CGB against generated programs with independent expectations
for addition, flags, a CB-prefixed swap, RAM accesses and a branch. `trace`
executes the adapter as trusted native code. Use an uncompressed 32 KiB–8 MiB
cartridge. Use `--model cgb` for forced Color mode. No BIOS, saves or button
presses. Pick a reproducible program; a core reading a wall clock may diverge
from itself.

Choose exactly one budget: `--instructions N` for register snapshots or
`--bus-events N` for individual CPU accesses. The latter can end mid-instruction,
even between the two opcode bytes of a CB instruction. The CLI accepts 1 to
10,000,000 records and caps runs at 60 seconds.
The reference also limits itself to 1,200 `runFor` calls and 30 seconds so a
permanently halted CPU cannot stall capture. A short run is an error, not a
successful match. The CLI never overwrites an existing output file.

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

## Compare

```sh
target/debug/retroflux diff-trace --reference target/reference.rft \
  --candidate candidate.rft --history 8

target/debug/retroflux diff-trace --reference target/reference-bus.rft \
  --candidate candidate-bus.rft --history 8
```

`diff-trace` detects the format from the file magic and rejects mixed formats.
The ROM hash, model and record count must match. `--history` keeps 0–256
preceding matching records. A difference **before #4** often originates in
instruction #3 or an intervening event. For example, a faulty `SWAP A` might
leave `A=10` and `F=20` instead of `A=01` and `F=00`. The report lists the
previous fetches, both full snapshots and the fields that differ. Bus reports
instead identify the first differing event by index, kind, address, data and
time. `--ignore-timing` skips only the T-cycle comparison, not the order or
content of records. History then shows reference times. Both streams must
still have valid increasing timestamps. Exit codes: 0 match, 1 divergence,
2 invalid input or capture error.

Instruction snapshots are pre-execution observations: request one more fetch
to see the last instruction's register effects. Bus events show memory accesses
but not register state. Neither captures IME, video or audio or proves which
implementation is correct. Use hardware-based tests such as Mooneye for
that judgment.

The reference reports **Gambatte's accesses**, not a reconstructed hardware
bus. That includes the interrupt-entry stack pushes but excludes internal
HALT checks. The pinned implementation skips some reads, such as operands
of untaken conditional branches and STOP padding. Its placement of internal
cycles around PUSH and RST may differ from another implementation. Check
the hardware behavior before treating such a mismatch as a port bug.

## Adapter and file contract (v1)

An external `--adapter` receives `dmg|cgb N` for instructions or `dmg|cgb N bus`
for bus events. Read the cartridge from stdin and write exactly `N` (decimal)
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

Keep captures private and local. One million instructions take about 22 MB;
one million bus events take about 13 MB. Don't commit ROMs, traces or executables.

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
