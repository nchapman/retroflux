# Compare Game Boy instruction traces

Use [`retroflux diff`](diff.md) for unmodified libretro cores. Use
`retroflux diff-trace` to find the first **CPU fetch** at which two instrumented
machines disagree. Capture once, then compare offline. The comparison runs no
core code and keeps only a bounded history in memory. There is no per-instruction
IPC or tracing overhead in the SDK or normal playback.

## Capture a reference

On macOS with a C++17 compiler, keep `gambatte-libretro` beside `retroflux`.
The local repository must contain the pinned commit below; no particular
checkout or clean worktree is required. From `retroflux`:

```sh
mise run build
mise run gambatte:trace

target/debug/retroflux trace --adapter target/gambatte-trace \
  --model dmg --instructions 100000 --output target/reference.rft "$ROM"
```

The task builds a **local test executable**, not a core library. It verifies
both DMG and CGB against a generated six-fetch program with independent
expectations for addition, flags, a CB-prefixed swap and a branch. `trace`
executes the adapter as trusted native code. Use an uncompressed 32 KiB–8 MiB
cartridge. Use `--model cgb` for forced Color mode. No BIOS, saves or button
presses. Pick a reproducible program; a core reading a wall clock may diverge
from itself. The CLI caps runs at 10 million instructions and 60 seconds.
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

## Compare

```sh
target/debug/retroflux diff-trace --reference target/reference.rft \
  --candidate candidate.rft --history 8
```

The ROM hash, model and instruction count must match. `--history` keeps 0–256
preceding matching records. A difference **before #4** often originates in
instruction #3 or an intervening event. For example, a faulty `SWAP A` might
leave `A=10` and `F=20` instead of `A=01` and `F=00`. The report lists the
previous fetches, both full snapshots and the fields that differ. To focus on
registers while timing is incomplete, add `--ignore-timing`. Both streams must
still have valid increasing timestamps. Exit codes: 0 match, 1 divergence,
2 invalid input or capture error.

These are pre-execution observations: request one more fetch to see the last
instruction's effects. They don't cover memory writes, IME, individual bus
cycles, video or audio, nor prove which implementation is correct. Use
hardware-based tests such as Mooneye for that judgment.

## Adapter and file contract (v1)

An external `--adapter` receives `dmg|cgb` and decimal instruction count as
arguments, the cartridge bytes on stdin, and writes exactly that many raw
22-byte records to stdout. Use stderr for diagnostics and exit nonzero on
failure. `Instruction::write_to` emits a raw record; `Writer` instead produces
a complete file. All integers are unsigned little-endian:

- Header (45 bytes, supplied by `trace` or `Writer`): `RFXSM83` followed by
  version byte `1`, model byte (`0` DMG or `1` CGB), u32 count, then 32 bytes
  of BLAKE3 over the cartridge.
- Record: u64 ticks; u16 PC, opcode and SP; u8 A, F, B, C, D, E, H, L.

Keep captures private and local. One million fetches take about 22 MB. Don't
commit ROMs, traces or executables.

## Reference provenance

`tools/gambatte-trace/build.sh` reads a Git archive of
[libretro/gambatte-libretro at c29be25](https://github.com/libretro/gambatte-libretro/tree/c29be25df4e65241cb91830f138e2ef93a4cbdbd)
into a temporary directory. It instruments the two `PC_READ(opcode)` sites in
`libgambatte/src/cpu.cpp`, using the core's flag helpers on copies. It does
not edit the source checkout, depend on a RetroArch implementation or link
Gambatte into Retroflux. Gambatte credits Sindre Aamås and other contributors;
see upstream `COPYING` (GPL version 2) and individual file notices. The local
instrumented build contains GPL code. Do not distribute it as a Retroflux
artifact. Record the exact reference and candidate revisions with results.
