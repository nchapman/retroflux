# Adding a CPU

This crate finds, links, runs and discards blocks, and generates code for
ARM64, x86-64 and 32-bit ARM. A core supplies four things, all in safe Rust:

1. **Instructions**, written once over `Int`. The interpreter calls them with
   `u32`, and the recorder with `Sym`, so the two cannot disagree.
2. **`Machine`**: where registers and memory are, and what to do when an
   access is not plain memory.
3. **`Guest`**: what one instruction does to a block. `record` calls it for each
   in turn, and takes care of branch slots, of code that changes, and of
   leaving for the interpreter. Return `Flow::Interpret` for anything
   difficult. Start with a few instructions, and add those that programs spend
   their time in.
4. **`Subject`**: how to compare both ways. `Lockstep` then runs any program
   through the interpreter and generated code, and says where they part.

Here is all of it for a processor with four instructions:

```rust
use retroflux_recompiler::testing::{Lockstep, Random, Subject};
use retroflux_recompiler::*;

// Each word is `op:8 d:8 n:16`.
#[derive(Clone, Copy)]
struct Op { code: u8, d: usize, n: u32 }

fn decode(word: u32) -> Op {
    Op { code: (word >> 24) as u8, d: (word >> 16 & 7) as usize, n: word & 0xffff }
}

// 1. The instructions, for the interpreter and the recorder alike.
fn add_scaled<W: Int>(d: W, n: u32) -> W {
    d.shl(W::constant(1)).wrapping_add(W::constant(n))
}
fn count_down<W: Int>(d: W) -> (W, W::Flag) {
    let left = d.wrapping_sub(W::constant(1));
    (left, !left.is_zero())
}

struct Toy { regs: [u32; 8], ram: Vec<u8>, map: CodeMap }

impl Toy {
    fn new(program: &[u32], count: u32) -> Self {
        let mut toy = Toy { regs: [0; 8], ram: vec![0; 4096], map: CodeMap::new(4096) };
        toy.regs[2] = count;
        for (i, word) in program.iter().enumerate() { toy.write(i as u32 * 4, *word); }
        toy
    }
    fn word(&self, at: u32) -> u32 {
        let at = (at & 0xffc) as usize;
        u32::from_le_bytes(self.ram[at..at + 4].try_into().unwrap())
    }
    fn write(&mut self, at: u32, value: u32) {
        let at = at & 0xffc;
        self.ram[at as usize..][..4].copy_from_slice(&value.to_le_bytes());
        self.map.wrote(at); // Discards any block made from this word.
    }
    fn step(&mut self, pc: u32) -> u32 {
        let Op { code, d, n } = decode(self.word(pc));
        match code {
            1 => self.regs[d] = add_scaled(self.regs[d], n),
            2 => self.write(n, self.regs[d]),
            3 => {
                let (left, again) = count_down(self.regs[d]);
                self.regs[d] = left;
                if again { return n & 0xffc; }
            }
            // Only the interpreter has this one.
            _ => self.regs[d] = self.regs[d].swap_bytes(),
        }
        (pc + 4) & 0xffc
    }
}

// 2. How generated code reaches the machine.
impl Machine for Toy {
    fn parts(&mut self) -> Parts<'_> {
        Parts {
            registers: &mut self.regs,
            regions: [&mut self.ram, &mut []],
            code_map: &mut self.map,
        }
    }
    // Devices would go here.
    fn load(&mut self, _: &mut Clock<'_>, at: u32, _: u32, _: u8) -> Option<u32> {
        Some(self.word(at))
    }
    fn store(&mut self, _: &mut Clock<'_>, at: u32, _: u32, value: u32) -> Option<()> {
        self.write(at, value);
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 { 0 }
}

// 3. What to record.
impl Guest for Toy {
    fn source(&self, pc: u32) -> Source {
        if pc < 4096 { Source::Ram(pc) } else { Source::Unknown }
    }
    fn translate<'b>(&mut self, b: &'b Builder, here: &Here<'b>) -> Step<'b> {
        let Op { code, d, n } = decode(self.word(here.pc));
        let mut flow = Flow::Next;
        match code {
            1 => b.set(d, add_scaled(b.get(d), n)),
            2 => b.store(Sym::Imm(n & 0xffc), b.get(d), Access {
                width: Width::Word,
                region: Some(0),
                extra: None,
                clock: here.clock,
                note: 0,
                // If it overwrites this block, interpret it instead.
                retry: Some(here.retry(false)),
            }),
            3 => {
                let (left, again) = count_down(b.get(d));
                b.set(d, left);
                flow = Flow::Branch { taken: again, target: n & 0xffc, more: 0, slot: false };
            }
            _ => flow = Flow::Interpret,
        }
        Step { size: 4, cost: 1, flow }
    }
}

// 4. How to compare.
impl Subject for Toy {
    type State = ([u32; 8], Vec<u8>);
    fn interpret(&mut self, at: At, now: u64) -> (At, u64) {
        (self.step(at.pc).into(), now + 1)
    }
    fn record(&mut self, at: At, b: &Builder) { record(self, b, at, 32); }
    fn state(&mut self) -> Self::State { (self.regs, self.ram.clone()) }
}

fn layout() -> Layout {
    Layout {
        slots: 8,
        lines: 0,
        shortest: 4,
        exact: false,
        burst: None,
        regions: vec![Region { mask: !0xfff, value: 0, size: 4096, holds_code: true }],
    }
}

// Portable tests skip this comparison if the host cannot generate code.
if let Some(mut lockstep) = Lockstep::new(layout()) {
    let mut random = Random::new(1);
    for seed in 0..50 {
        let program: Vec<u32> =
            (0..32).map(|_| random.below(5) << 24 | random.next() & 0x7_00ff).collect();
        if let Err(mismatch) = lockstep.run(|| Toy::new(&program, 9), 0, 500, seed) {
            panic!("{program:x?}\n{mismatch}");
        }
    }
    let stats = lockstep.compiler().stats();
    assert!(stats.runs > 0, "never entered generated code: {stats:?}");
}

// A core runs until its next event.
let program = [
    0x0101_0007, // r1 = r1 * 2 + 7
    0x0201_0800, // [0x800] = r1
    0x0302_0000, // r2 -= 1, go to 0 unless it is zero
];
let mut toy = Toy::new(&program, 1000);
let mut compiler = Compiler::new(layout());
let (mut at, mut now, event) = (At::from(0), 0, 2500);
while now < event {
    if let Some(compiler) = &mut compiler {
        let start = at;
        let left = compiler.run(&mut toy, at, now, event, |toy, b| record(toy, b, start, 32));
        (at, now) = (left.at(), left.now);
        if left.next == Next::Run { continue; }
    }
    (at, now) = toy.interpret(at, now);
}
# let mut same = Toy::new(&program, 1000);
# let (mut to, mut time) = (At::from(0), 0);
# while time < now { (to, time) = same.interpret(to, time); }
# assert_eq!((at, now, toy.state()), (to, time, same.state()));
```

## What else is there

| The guest has | Use |
|---|---|
| Instructions too involved to generate | `Builder::call`, or `call_with` if they use registers |
| Exceptions | `Here::interpret_if` before the instruction changes anything. For a failing access, `Access::retry` with `Here::retry`, and `None` from `Machine::load` or `store` |
| Branch slots | `slot: true`. If anything fails in the slot, the core interprets the branch again |
| Modes that change what instructions mean | `At::context` and `Builder::set_context`. Each mode has its own blocks, so nothing is discarded when a program switches |
| Several kinds of memory behind one address space | `estimate`, to guess the region from the registers at hand. A wrong guess is slower, never wrong |
| Events that must not be late | `Layout::exact`. Blocks that could pass the deadline do not start, and `Next::Finish` asks the core to interpret up to it |
| Instructions of 16 bits | `Layout::shortest: 2` |
| Single-precision floating point | `float` and `dot`. Every host gives the bits that `FloatMode` defines. x86-64 and ARM differ in one rare case, described there |
| Vectors of four and matrices | `transform` |
| Variables beside the code | `constant`, not `source` and the value. If one keeps changing, blocks read it instead of being discarded each time |
| Prefetches, and queues that send 32 bytes at once | `prefetch`, with `Layout::burst` if generated code may keep the bytes for `Machine::receive`. ARM64 and x86-64 do; 32-bit ARM calls the machine for each |
| Memory that is no region but does nothing else, and registers that only show something | `Machine::SIMPLE`, `simple_load` and `simple_store`. They skip most of what a call to `load` or `store` costs |
| DMA | `CodeMap::wrote_range(offset, len)` for each contiguous piece in the code region. Split a transfer at a mirror boundary |
| Idle loops | In `Machine::call`, use `Clock::remaining()` and `charge` to skip whole turns. Leave time for the turn the block already counts |
| A pipeline to look ahead in, such as load delays | The `Builder` itself, in place of `Guest` and `record` |

## What to watch for

- `Guest::translate` can be called again for the same instruction, and for ones
  that end up in no block. Keep what it learns in the context, not in fields.
- Without `record`, every block has to end in `exit` or `interpret`. One that
  does not panics.
- The memory that `Machine` returns stays the same during a run. Replacing it
  panics.
- The bits of `Region::mask` are all above `size`, and `Layout::burst` needs a
  first region that holds code. `Compiler::new` checks both.
- Memory is little-endian. A direct access rounds a misaligned address down;
  `Machine::load` and `store` get it as it was.
- Tell the `CodeMap` about every write to code, by devices too. After a reset
  or loading a state, call `Compiler::clear`.
- A panic in `Machine` during generated code ends the process.
- Registers and values have 32 bits. Guests with 64-bit registers do not fit
  yet.
- Take `retroflux-cpu` from the same revision as this crate. Otherwise there
  are two `Word` traits, and the compiler says that one is not implemented.

## Finding mistakes

`testing::Lockstep` runs a program by walking recorded operations, then with
the usual patience, then with everything generated. It compares each time that
generated code comes back, after a random number of cycles. When one fails,
`testing::shrink` removes what does not matter. `tests/processor.rs` does this
for a processor with branch slots, exceptions, random interrupts, modes,
refusing devices and programs that overwrite themselves. Copy it to start with.

On a host where you expect a JIT, run this strict check from the workspace:

```sh
cargo test --locked --release -p retroflux-recompiler --test processor -- --ignored --exact jit_preflight --nocapture
```

Unlike the portable test above, it fails if `Lockstep::new` returns `None`.
It checks the test processor, not your core. In your own strict test, use
`Lockstep::new(layout()).expect("JIT unavailable")` and check that `stats.runs`
increases during the workload. `blocks` counts code generated, not code entered.
See [JIT preflight](../../docs/recompiler.md#jit-preflight) for what this proves.

To test interrupts, implement `Subject::events(at, now, deadline)`. Before each
run both machines get the same cycle and proposed deadline. Deliver anything
due, save the interrupted PC and return the new `At` and the earlier of the
next timer and `deadline`. The returned deadline must be after `now`. Seed the
timer the same way in each machine, separately from the choice of run lengths.
`Lockstep` checks that both choose the same place and deadline. Include when
and where the interrupt arrived in `State` too. With `exact`, an interpreted
instruction can still straddle the timer. Without it, expect delivery at the
next run boundary, not necessarily at the scheduled cycle.

- Make sure that the random programs reach what they should. Assert on
  `Compiler::stats`: too few `discarded` means that none overwrites itself.
- Include everything that a program can change in `Subject::State`, also the
  order and time of device accesses.

## Keeping it fast

- Each trip into Rust costs far more than an instruction. Count what calls
  `load`, `store` and `call`, and look at the most frequent first.
- Leave a block for the interpreter only where that is rare.
- `Compiler::stats` shows blocks that are generated again and again, which
  means that data beside code is being written.
- About half of all blocks run only a few times, so `Compiler` goes through the
  recorded operations at first, and spreads out the work of generating code.
  Neither changes guest time. Tune it with `Compiler::set_patience`, and have
  tests cover both ways.
