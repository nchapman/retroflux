//! Guest programs that each spend their time in one part of the recompiler.
//!
//! `recompiler_bench NAME ROUNDS` runs one and prints a digest of what it did.
//! `tools/recompiler_gate` counts the host instructions that takes. Without
//! arguments, lists the names.

use retroflux_recompiler::testing::Random;
use retroflux_recompiler::*;

const RAM: u32 = 1 << 17;
/// Where data starts. Blocks are below.
const DATA: u32 = 0x10000;
const CODE: u32 = 0x1000;
/// From one block to the next.
const STRIDE: u32 = 0x40;
const BLOCKS: u32 = 64;
const PAD: u32 = 0x1f80_0000;
const QUEUES: u32 = 0xe000_0000;
const DEVICE: u32 = 0x8000_0000;
/// Memory that does nothing else, but is no region.
const SIMPLE: u32 = 0x8800_0000;
/// The machine refuses these, so the block has to be interpreted.
const REFUSED: u32 = 0x9000_0000;
const HIGH: u32 = 0x0c00_0000;
const SLOTS: usize = 64;
const LINES: usize = 64;

// What registers hold. The rest are numbers.
const POINTER: usize = 1;
const COUNT: usize = 2;
const VALUES: usize = 8;
const POINTERS: usize = 16;
const FLOATS: usize = 32;
const VECTOR: usize = 48;

struct Case {
    name: &'static str,
    layout: fn() -> Layout,
    receives: Receives,
    patience: Patience,
    /// Before each entry.
    before: fn(&mut Board, &mut Compiler, u32),
    /// Records the block there.
    block: fn(&Board, &Builder, u32),
    /// How often a round enters, and for how many cycles each time.
    runs: (u32, u64),
}

const NEVER: Patience = Patience {
    least: u32::MAX,
    most: u32::MAX,
    cycles: 1,
};

/// As cores have it: a block first shows which of its accesses miss.
const WARM: Patience = Patience {
    least: 4,
    most: 64,
    cycles: 128,
};

/// Generates code at once, and goes round for long enough to forget that.
const USUAL: Case = Case {
    name: "",
    layout: plain,
    receives: Receives::Calls,
    patience: Patience::NONE,
    before: |_, _, _| {},
    block: |_, _, _| {},
    runs: (1, 2000),
};

const CASES: &[Case] = &[
    Case {
        name: "integers",
        block: integers,
        ..USUAL
    },
    Case {
        name: "divisions",
        block: divisions,
        ..USUAL
    },
    Case {
        name: "floats",
        block: floats,
        ..USUAL
    },
    Case {
        name: "vectors",
        block: vectors,
        ..USUAL
    },
    Case {
        name: "modes",
        block: modes,
        ..USUAL
    },
    Case {
        name: "updates",
        block: updates,
        ..USUAL
    },
    // Memory where it is expected.
    Case {
        name: "memory-near",
        block: memory_near,
        ..USUAL
    },
    Case {
        name: "memory-pairs",
        block: memory_pairs,
        ..USUAL
    },
    Case {
        name: "memory-apart",
        block: memory_apart,
        ..USUAL
    },
    Case {
        name: "memory-high",
        layout: high,
        block: memory_high,
        ..USUAL
    },
    Case {
        name: "memory-known",
        block: memory_known,
        ..USUAL
    },
    Case {
        name: "memory-narrow",
        block: memory_narrow,
        ..USUAL
    },
    // And where it is not, which these find out too late.
    Case {
        name: "memory-other",
        block: memory_other,
        ..USUAL
    },
    Case {
        name: "misses-near",
        block: misses_near,
        ..USUAL
    },
    Case {
        name: "misses-apart",
        block: misses_apart,
        ..USUAL
    },
    Case {
        name: "misses-simple",
        block: misses_simple,
        ..USUAL
    },
    // The same, but known when generating code.
    Case {
        name: "foreseen-simple",
        patience: WARM,
        block: misses_simple,
        ..USUAL
    },
    Case {
        name: "foreseen-other",
        patience: WARM,
        block: memory_other,
        ..USUAL
    },
    Case {
        name: "foreseen-near",
        patience: WARM,
        block: misses_near,
        ..USUAL
    },
    Case {
        name: "foreseen-apart",
        patience: WARM,
        block: misses_apart,
        ..USUAL
    },
    Case {
        name: "devices",
        block: devices,
        ..USUAL
    },
    Case {
        name: "beside-code",
        block: beside_code,
        ..USUAL
    },
    Case {
        name: "calls",
        block: calls,
        ..USUAL
    },
    Case {
        name: "bursts-kept",
        layout: bursts,
        receives: Receives::Later,
        block: queue,
        ..USUAL
    },
    Case {
        name: "bursts-copied",
        layout: bursts,
        receives: Receives::Copies,
        block: queue,
        ..USUAL
    },
    Case {
        name: "bursts-called",
        layout: bursts,
        block: queue,
        ..USUAL
    },
    // From block to block.
    Case {
        name: "branches",
        block: branches,
        ..USUAL
    },
    Case {
        name: "jumps",
        block: jumps,
        ..USUAL
    },
    Case {
        name: "contexts",
        block: contexts,
        ..USUAL
    },
    Case {
        name: "refused",
        runs: (1, 640),
        block: refused,
        ..USUAL
    },
    Case {
        name: "cache-lines",
        layout: timed,
        block: cache_lines,
        ..USUAL
    },
    Case {
        name: "exact",
        layout: exact,
        block: branches,
        runs: (16, 100),
        ..USUAL
    },
    Case {
        name: "events",
        block: branches,
        runs: (64, 8),
        ..USUAL
    },
    // Everything but running code.
    Case {
        name: "generate",
        before: forget,
        block: chain,
        runs: (1, 640),
        ..USUAL
    },
    Case {
        name: "generate-long",
        before: forget,
        runs: (1, 10),
        block: long,
        ..USUAL
    },
    Case {
        name: "generate-many",
        before: forget,
        runs: (1, MANY as u64),
        block: many,
        ..USUAL
    },
    // Runs each block often enough to generate it, but not at once.
    Case {
        name: "warm-up",
        before: forget,
        patience: WARM,
        runs: (1, 44_800),
        block: chain,
        ..USUAL
    },
    Case {
        name: "first-runs",
        patience: NEVER,
        block: chain,
        runs: (1, 640),
        ..USUAL
    },
    Case {
        name: "rewrites",
        before: rewrite,
        block: chain,
        runs: (1, 640),
        ..USUAL
    },
    Case {
        name: "constants",
        before: change,
        block: constants,
        runs: (32, 10),
        ..USUAL
    },
];

// --- The machine ---

struct Board {
    registers: Vec<u32>,
    ram: Vec<u8>,
    other: Vec<u8>,
    map: CodeMap,
    receives: Receives,
    /// Of everything that devices got.
    seen: u32,
}

impl Board {
    fn new(case: &Case, layout: &Layout) -> Self {
        let mut random = Random::new(1);
        let mut registers: Vec<u32> = (0..SLOTS + LINES).map(|_| random.next()).collect();
        registers[POINTER] = layout.regions[0].value | DATA;
        for n in 0..8 {
            registers[POINTERS + n] = layout.regions[0].value | DATA | (random.below(0x4000) * 4);
        }
        for (n, slot) in registers[FLOATS..FLOATS + 16].iter_mut().enumerate() {
            // Turns two pairs, so the vector stays as long as it is.
            *slot = [
                0.6f32, 0.8, 0., 0., -0.8, 0.6, 0., 0., 0., 0., 0.8, 0.6, 0., 0., -0.6, 0.8,
            ][n]
                .to_bits();
        }
        for (n, slot) in registers[VECTOR..VECTOR + 12].iter_mut().enumerate() {
            *slot = (n as f32 + 1.).to_bits();
        }
        let other = layout.regions.get(1).map_or(0, |region| region.size);
        Self {
            registers,
            // Any numbers do, and starting should not take long.
            ram: (0..RAM / 4)
                .flat_map(|n: u32| n.wrapping_mul(0x9e37_79b9).to_le_bytes())
                .collect(),
            other: vec![0; other as usize],
            map: CodeMap::new(RAM as usize),
            receives: case.receives,
            seen: 0,
        }
    }

    fn word(&self, at: u32) -> u32 {
        let bytes = self.ram[at as usize..][..4].try_into();
        u32::from_le_bytes(bytes.expect("four bytes"))
    }

    fn write(&mut self, at: u32, width: u32, value: u32) {
        let width = width as usize;
        self.ram[at as usize..][..width].copy_from_slice(&value.to_le_bytes()[..width]);
        self.map.wrote(at);
    }

    fn see(&mut self, value: u32) {
        self.seen = self.seen.rotate_left(5).wrapping_add(value);
    }

    fn digest(&self, at: At, now: u64) -> u64 {
        let add = |bytes: &[u8], hash| {
            bytes.as_chunks().0.iter().fold(hash, |hash: u64, &word| {
                (hash ^ u64::from(u32::from_le_bytes(word))).wrapping_mul(0x100_0000_01b3)
            })
        };
        let rest = [at.pc, now as u32, self.seen];
        let rest = self.registers.iter().chain(&rest);
        let rest: Vec<u8> = rest.flat_map(|word| word.to_le_bytes()).collect();
        add(&rest, add(&self.other, add(&self.ram, 1)))
    }
}

impl Machine for Board {
    #[inline]
    fn parts(&mut self) -> Parts<'_> {
        Parts {
            registers: &mut self.registers,
            regions: [&mut self.ram, &mut self.other],
            code_map: &mut self.map,
        }
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, _: u32, _: u8) -> Option<u32> {
        (address < REFUSED).then(|| address ^ clock.now() as u32)
    }
    fn store(&mut self, _: &mut Clock<'_>, address: u32, width: u32, value: u32) -> Option<()> {
        // What touches code comes here too.
        if address < RAM {
            self.write(address, width, value);
        } else {
            self.see(value);
        }
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, id: u32, arg: u32) -> u32 {
        if id == SEND {
            let queue = arg as usize & 32;
            let burst: [u8; 32] = self.other[queue..][..32].try_into().expect("32 bytes");
            if self.receives == Receives::Copies {
                let to = arg & (RAM - 1) & !31;
                self.ram[to as usize..][..32].copy_from_slice(&burst);
                for at in (to..to + 32).step_by(4) {
                    self.map.wrote(at);
                }
            } else {
                self.receive(&[burst]);
            }
            return 0;
        }
        arg.rotate_left(id)
    }
    #[inline]
    fn receives(&mut self) -> Receives {
        self.receives
    }
    fn receive(&mut self, bursts: &[[u8; 32]]) {
        for burst in bursts {
            for word in burst.as_chunks().0 {
                self.see(u32::from_le_bytes(*word));
            }
        }
    }
}

/// A machine that also has such memory. Others must not pay for it.
struct Simple(Board);

impl Machine for Simple {
    const SIMPLE: bool = true;

    #[inline]
    fn parts(&mut self) -> Parts<'_> {
        self.0.parts()
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, note: u8) -> Option<u32> {
        self.0.load(clock, address, width, note)
    }
    fn store(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, value: u32) -> Option<()> {
        self.0.store(clock, address, width, value)
    }
    #[inline]
    fn simple_load(&mut self, now: u64, address: u32, _: u32, _: u8) -> Option<u32> {
        (address & 0xff00_0000 == SIMPLE).then_some(address ^ now as u32)
    }
    #[inline]
    fn simple_store(&mut self, _: u64, address: u32, _: u32, value: u32) -> bool {
        let simple = address & 0xff00_0000 == SIMPLE;
        if simple {
            self.0.see(value);
        }
        simple
    }
    fn call(&mut self, clock: &mut Clock<'_>, id: u32, arg: u32) -> u32 {
        self.0.call(clock, id, arg)
    }
}

const SEND: u32 = 99;

fn plain() -> Layout {
    let region = |value: u32, size: u32| Region {
        mask: !(size - 1),
        value,
        size,
        holds_code: value != PAD,
    };
    Layout {
        slots: SLOTS,
        lines: 0,
        regions: vec![region(0, RAM), region(PAD, 1024)],
        burst: None,
        shortest: 4,
        exact: false,
    }
}

fn timed() -> Layout {
    Layout {
        lines: LINES,
        ..plain()
    }
}

fn exact() -> Layout {
    Layout {
        exact: true,
        ..plain()
    }
}

/// RAM that is not at zero and repeats, so that finding it takes more.
fn high() -> Layout {
    let mut layout = plain();
    (layout.regions[0].mask, layout.regions[0].value) = (0x5c00_0000, HIGH);
    layout
}

fn bursts() -> Layout {
    let mut layout = plain();
    let (mask, value) = (0xfc00_0000, QUEUES);
    layout.regions[1] = Region {
        mask,
        value,
        size: 64,
        holds_code: false,
    };
    layout.burst = Some(Burst {
        mask,
        value,
        needs: 1,
    });
    layout
}

// --- Between rounds ---

fn forget(board: &mut Board, compiler: &mut Compiler, _: u32) {
    compiler.clear(&mut board.map);
}

fn rewrite(board: &mut Board, _: &mut Compiler, round: u32) {
    board.write(place(round), 4, round);
}

fn change(board: &mut Board, _: &mut Compiler, round: u32) {
    board.write(CODE + STRIDE / 2, 4, round);
}

// --- Blocks ---

fn place(n: u32) -> u32 {
    CODE + n % BLOCKS * STRIDE
}

fn number(pc: u32) -> u32 {
    (pc - CODE) / STRIDE
}

fn access(b: &Builder, pc: u32, width: Width, region: u8) -> Access {
    Access {
        width,
        region: Some(region),
        extra: None,
        clock: 1,
        note: 0,
        retry: Some(b.retry(false, pc, 1, None)),
    }
}

fn plus(a: Sym<'_>, n: u32) -> Sym<'_> {
    a.wrapping_add(Sym::Imm(n))
}

/// The next address in data, after a jump to somewhere else.
fn wander(b: &Builder, address: Sym<'_>, n: u32) {
    let value = address.shl(Sym::Imm(2)).wrapping_add(address);
    let offset = plus(value, 4 * n + 4) & Sym::Imm(0xfffc);
    let slot = POINTERS + n as usize;
    b.set(slot, offset | Sym::Imm(DATA));
}

fn mix(b: &Builder, seed: u32, operations: u32) {
    for i in 0..operations {
        let at = |n: u32| VALUES + ((seed + i + n) % 8) as usize;
        let (x, y) = (b.get(at(0)), b.get(at(3)));
        let few = Sym::Imm((seed + i) % 31 + 1);
        let value = match (seed + i) % 9 {
            0 => x.wrapping_add(y),
            1 => x ^ y,
            2 => x.shl(few).wrapping_sub(y),
            3 => x.sar(few) | y,
            4 => Sym::select(x.less_unsigned(y), y, x.not()),
            5 => Sym::from_flag(x.less_signed(y)).wrapping_add(x),
            6 => x.multiply(y, true).1 ^ x,
            7 => plus(x & Sym::Imm(0xffff), 0x1234_5678),
            _ => x.rotate_left(7).wrapping_add(y),
        };
        b.set(at(0), value);
    }
}

fn again(b: &Builder, pc: u32) {
    b.exit(Sym::Imm(pc), 10, None);
}

fn integers(_: &Board, b: &Builder, pc: u32) {
    mix(b, 0, 36);
    again(b, pc);
}

fn divisions(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let (x, y) = (b.get(VALUES + n), b.get(VALUES + n + 1));
        let (quotient, rest) = x.divide(y.shr(Sym::Imm(20)), n % 2 == 0);
        b.set(VALUES + n, plus(quotient ^ rest, 0x9e37_79b9));
    }
    again(b, pc);
}

fn floats(_: &Board, b: &Builder, pc: u32) {
    let mode = FloatMode::default();
    let zero = Sym::Imm(0);
    let one = Sym::Imm(1f32.to_bits());
    for n in 0..4 {
        let (x, y) = (b.get(VECTOR + n), b.get(VECTOR + n + 4));
        let of = |op, a, c, d| b.float(op, mode, [a, c, d]);
        // Stays between 1 and 2.
        let size = of(FloatOp::Abs, x, zero, zero);
        let root = of(
            FloatOp::Sqrt,
            of(FloatOp::MulAdd, size, one, one),
            zero,
            zero,
        );
        let part = of(FloatOp::Div, one, root, zero);
        let sum = of(FloatOp::Add, part, one, zero);
        let less = of(FloatOp::Less, sum, y, zero);
        let whole = of(FloatOp::FromInt, less, zero, zero);
        b.set(VECTOR + n, sum);
        b.set(
            VECTOR + n + 4,
            of(FloatOp::Sub, sum, of(FloatOp::Mul, whole, part, zero), zero),
        );
        let int = of(FloatOp::ToInt, sum, zero, zero);
        b.set(VALUES + n, b.get(VALUES + n).wrapping_add(int));
    }
    again(b, pc);
}

fn vectors(_: &Board, b: &Builder, pc: u32) {
    let mode = FloatMode::default();
    b.transform(mode, FLOATS, VECTOR, VECTOR + 4);
    b.transform(mode, FLOATS, VECTOR + 4, VECTOR);
    let row = |n| [b.get(FLOATS + 5 * n), b.get(VECTOR + n)];
    b.set(VECTOR + 8, b.dot(mode, &[0, 1, 2, 3].map(row)));
    again(b, pc);
}

/// Floats that come from memory, in modes that change on the way.
fn modes(_: &Board, b: &Builder, pc: u32) {
    let mode = |toward_zero| FloatMode {
        toward_zero,
        flush: true,
    };
    let half = Sym::Imm(0.5f32.to_bits());
    let one = Sym::Imm(1f32.to_bits());
    let base = b.get(POINTER);
    for n in 0..4 {
        let word = access(b, pc, Width::Word, 0);
        let value = b.load(plus(base, 4 * n), false, word);
        let value = b.float(FloatOp::MulAdd, mode(n % 2 == 1), [value, half, one]);
        b.store(plus(base, 4 * n), value, word);
        // Whatever the host is set to has to be right again after these.
        if n == 1 {
            b.set(COUNT, b.call(3, b.get(COUNT), 1));
        } else if n == 2 {
            let address = b.get(COUNT) & Sym::Imm(0xfffc) | Sym::Imm(DEVICE);
            let value = b.load(address, false, word);
            b.set(VALUES, b.get(VALUES) ^ value);
        }
    }
    b.set(POINTER, plus(base, 16) & Sym::Imm(0xfffc) | Sym::Imm(DATA));
    again(b, pc);
}

/// Several additions to each register, as a stack or an array gets.
fn updates(_: &Board, b: &Builder, pc: u32) {
    for n in 0..8 {
        for k in 1..5 {
            b.set(VALUES + n, plus(b.get(VALUES + n), 4 * k));
        }
    }
    again(b, pc);
}

fn memory_known(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let slot = VALUES + n as usize;
        let word = access(b, pc, Width::Word, 0);
        // Too far from each other to be checked together.
        let value = b.load(Sym::Imm(DATA + 0x400 * n), false, word);
        let value = value.wrapping_add(b.get(slot));
        b.store(Sym::Imm(DATA + 0x400 * n + 0x200), value, word);
        b.set(slot, plus(value, 1));
    }
    again(b, pc);
}

fn memory_narrow(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let address = b.get(POINTERS + n as usize);
        let (width, low) = if n % 2 == 0 {
            (Width::Byte, 3)
        } else {
            (Width::Half, 2)
        };
        let part = access(b, pc, width, 0);
        let value = b.load(address | Sym::Imm(low), n < 2, part);
        let to = address ^ Sym::Imm(0x8000) | Sym::Imm(low);
        b.store(to, value.wrapping_add(address), part);
        let slot = VALUES + n as usize;
        b.set(slot, b.get(slot) ^ value);
        wander(b, address, n);
    }
    again(b, pc);
}

fn memory_near(_: &Board, b: &Builder, pc: u32) {
    let base = b.get(POINTER);
    let mut sum = b.get(VALUES);
    for n in 0..4 {
        let word = access(b, pc, Width::Word, 0);
        sum = sum ^ b.load(plus(base, 4 * n), false, word);
        b.store(plus(base, 16 + 4 * n), sum, word);
    }
    let byte = b.load(plus(base, 33), true, access(b, pc, Width::Byte, 0));
    b.store(plus(base, 34), byte, access(b, pc, Width::Half, 0));
    b.set(VALUES, sum);
    let next = plus(base, 64) & Sym::Imm(0xffc0);
    b.set(POINTER, next | Sym::Imm(DATA));
    again(b, pc);
}

/// Changes words in place, so that few accesses share a check.
fn memory_pairs(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let address = b.get(POINTERS + n as usize);
        let word = access(b, pc, Width::Word, 0);
        let value = b.load(address, false, word);
        b.store(address, plus(value, n + 1), word);
        wander(b, address, n);
    }
    again(b, pc);
}

fn memory_apart(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let address = b.get(POINTERS + n as usize);
        let word = access(b, pc, Width::Word, 0);
        let value = b.load(address, false, word);
        let to = address ^ Sym::Imm(0x8000);
        b.store(to, value.wrapping_add(address), word);
        wander(b, address, n);
    }
    again(b, pc);
}

fn memory_high(_: &Board, b: &Builder, pc: u32) {
    for n in 0..3 {
        let slot = POINTERS + n as usize;
        let address = b.get(slot);
        let word = access(b, pc, Width::Word, 0);
        let value = b.load(address, false, word);
        b.store(
            address ^ Sym::Imm(0x8000),
            value.wrapping_add(address),
            word,
        );
        let next = plus(address, 4 * n + 4) & Sym::Imm(0xfffc);
        b.set(slot, next | Sym::Imm(HIGH | DATA));
    }
    // Whatever finding memory keeps in registers has to come back after this.
    b.set(COUNT, b.call(3, b.get(COUNT), 1));
    again(b, pc);
}

fn memory_other(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let slot = POINTERS + n as usize;
        let address = b.get(slot);
        // As a stack in fast memory is, which nothing foresaw.
        let there = address & Sym::Imm(0x3fc) | Sym::Imm(PAD);
        let word = Access {
            extra: Some([1, 0]),
            ..access(b, pc, Width::Word, 0)
        };
        let value = b.load(there, false, word);
        b.store(there ^ Sym::Imm(0x200), value.wrapping_add(address), word);
        wander(b, address, n);
    }
    again(b, pc);
}

fn misses_near(_: &Board, b: &Builder, pc: u32) {
    misses(b, pc, DEVICE);
}

fn misses_simple(_: &Board, b: &Builder, pc: u32) {
    misses(b, pc, SIMPLE);
}

fn misses(b: &Builder, pc: u32, from: u32) {
    let base = b.get(COUNT) & Sym::Imm(0xffc0) | Sym::Imm(from);
    let mut sum = b.get(VALUES);
    for n in 0..4 {
        let word = access(b, pc, Width::Word, 0);
        sum = sum.wrapping_add(b.load(plus(base, 4 * n), false, word));
        b.store(plus(base, 16 + 4 * n), sum, word);
    }
    b.set(VALUES, sum);
    b.set(COUNT, plus(b.get(COUNT), 64));
    again(b, pc);
}

fn misses_apart(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let address = b.get(POINTERS + n as usize);
        let word = access(b, pc, Width::Word, 0);
        let value = b.load(address | Sym::Imm(DEVICE), false, word);
        b.store(address ^ Sym::Imm(DEVICE | 0x8000), value, word);
        wander(b, address, n);
    }
    again(b, pc);
}

fn devices(_: &Board, b: &Builder, pc: u32) {
    for n in 0..4 {
        let slot = VALUES + n as usize;
        let known = Access {
            region: None,
            ..access(b, pc, Width::Word, 0)
        };
        let sure = Access {
            retry: None,
            ..known
        };
        let about = if n % 2 == 0 { known } else { sure };
        let value = b.load(Sym::Imm(DEVICE + 4 * n), false, about);
        b.store(Sym::Imm(DEVICE + 64), b.get(slot), about);
        b.set(slot, value.wrapping_add(b.get(slot)));
    }
    again(b, pc);
}

fn beside_code(_: &Board, b: &Builder, pc: u32) {
    // Not within the block, but close.
    let base = b.get(COUNT) & Sym::Imm(0x1c) | Sym::Imm(pc + STRIDE);
    for n in 0..4 {
        let value = b.get(VALUES + n as usize);
        b.store(plus(base, 32 * n), value, access(b, pc, Width::Word, 0));
        b.set(VALUES + n as usize, plus(value, n + 1));
    }
    b.set(COUNT, plus(b.get(COUNT), 4));
    again(b, pc);
}

fn calls(_: &Board, b: &Builder, pc: u32) {
    // These stay in use, so they have to survive.
    let live = [0, 1, 2, 3, 4, 5].map(|n| plus(b.get(VALUES + n), 1));
    for id in 1..5 {
        b.set(COUNT, b.call(id, b.get(COUNT), 1));
    }
    let changed = b.call_with(5, b.get(COUNT), 1, &[COUNT], &[COUNT]);
    b.set(COUNT, changed);
    for (n, value) in live.into_iter().enumerate() {
        b.set(VALUES + n, value);
    }
    again(b, pc);
}

fn queue(board: &Board, b: &Builder, pc: u32) {
    let count = b.get(COUNT);
    let offset = if board.receives == Receives::Copies {
        count.shl(Sym::Imm(5)) & Sym::Imm(0xffe0) | Sym::Imm(DATA)
    } else {
        count.shl(Sym::Imm(5)) & Sym::Imm(32)
    };
    let to = offset | Sym::Imm(QUEUES);
    for n in 0..8 {
        let value = b.get(VALUES + n as usize);
        let word = access(b, pc, Width::Word, 1);
        b.store(plus(to, 4 * n), value | Sym::Imm(1), word);
        b.set(VALUES + n as usize, plus(value, n * 2 + 2));
    }
    b.prefetch(SEND, to, 1);
    b.set(COUNT, plus(count, 1));
    again(b, pc);
}

/// Goes one of two ways, which is hard to foresee.
fn branches(_: &Board, b: &Builder, pc: u32) {
    let value = b.get(VALUES);
    let next = value.shl(Sym::Imm(2)).wrapping_add(value);
    let next = plus(next, 2 * number(pc) + 1);
    b.set(VALUES, next);
    let odd = !(next & Sym::Imm(0x100)).is_zero();
    b.exit_if(odd, place(number(pc) + 7), 3, None);
    b.exit(Sym::Imm(place(number(pc) + 1)), 2, None);
}

/// As returns and tables do.
fn jumps(_: &Board, b: &Builder, pc: u32) {
    jumps_to(b, pc, BLOCKS);
}

fn jumps_to(b: &Builder, pc: u32, blocks: u32) {
    let value = b.get(VALUES);
    let next = value.shl(Sym::Imm(2)).wrapping_add(value);
    let next = plus(next, 2 * number(pc) + 1);
    b.set(VALUES, next);
    let offset = next.shr(Sym::Imm(8)) & Sym::Imm((blocks - 1) * STRIDE);
    b.exit(plus(offset, CODE), 3, None);
}

/// As returns do between modes that change what the code means.
fn contexts(_: &Board, b: &Builder, pc: u32) {
    b.set_context(b.context() % 3 + 1);
    jumps_to(b, pc, 16);
}

fn refused(_: &Board, b: &Builder, pc: u32) {
    mix(b, 0, 4);
    let word = access(b, pc, Width::Word, 0);
    let address = b.get(COUNT) & Sym::Imm(0xfc) | Sym::Imm(REFUSED);
    b.set(COUNT, b.load(address, false, word));
    again(b, pc);
}

fn cache_lines(_: &Board, b: &Builder, pc: u32) {
    let n = number(pc);
    // Every other block starts within a line that is there by then.
    b.fetch(n as usize / 2, (n / 2 + 1) << 4, n as u8 % 2 * 2, 4);
    if n.is_multiple_of(8) {
        // Several use this one, so it never is.
        b.fetch(LINES - 1, (n + 1) << 4, 0, 4);
    }
    b.set(VALUES, plus(b.get(VALUES), 1));
    b.exit(Sym::Imm(place(number(pc) + 1)), 2, None);
}

/// All kinds of operations, and then the next block.
fn chain(_: &Board, b: &Builder, pc: u32) {
    let n = number(pc);
    mix(b, n, 8);
    let address = b.get(POINTER);
    let word = access(b, pc, Width::Word, 0);
    let value = b.load(plus(address, 4 * n), false, word);
    b.store(plus(address, 4 * n + 8), value, word);
    let flag = value.less_unsigned(Sym::Imm(0x100));
    b.exit_if(flag, place(n + 1), 10, Some((VALUES, value)));
    b.exit(Sym::Imm(place(n + 1)), 10, None);
}

/// Work for whatever looks at all operations, or at all accesses, for each.
fn long(_: &Board, b: &Builder, pc: u32) {
    mix(b, 0, 200);
    for n in 0..48 {
        let slot = VALUES + n % 8;
        let value = b.get(slot);
        let address = value & Sym::Imm(0xfffc) | Sym::Imm(DATA);
        let word = access(b, pc, Width::Word, 0);
        b.set(slot, plus(value ^ b.load(address, false, word), 1));
    }
    again(b, pc);
}

const MANY: u32 = 1024;

/// Work for whatever looks at all blocks for each.
fn many(_: &Board, b: &Builder, pc: u32) {
    b.set(VALUES, plus(b.get(VALUES), 1));
    let next = (pc - CODE + 16) % (16 * MANY);
    b.exit(Sym::Imm(CODE + next), 1, None);
}

fn constants(board: &Board, b: &Builder, pc: u32) {
    let at = pc + STRIDE / 2;
    let value = b.constant(at, board.word(at));
    b.set(VALUES, b.get(VALUES).wrapping_add(value));
    again(b, pc);
}

// --- Running them ---

/// Returns a digest of what happened, and what the compiler did.
fn run(case: &Case, rounds: u32, patience: Patience) -> Option<(u64, Stats)> {
    let layout = (case.layout)();
    let board = Board::new(case, &layout);
    if case.name.ends_with("-simple") {
        run_on(
            Simple(board),
            |board| &mut board.0,
            layout,
            case,
            rounds,
            patience,
        )
    } else {
        run_on(board, |board| board, layout, case, rounds, patience)
    }
}

fn run_on<M: Machine>(
    mut machine: M,
    board: fn(&mut M) -> &mut Board,
    layout: Layout,
    case: &Case,
    rounds: u32,
    patience: Patience,
) -> Option<(u64, Stats)> {
    let mut compiler = Compiler::new(layout)?;
    compiler.set_patience(patience);
    let (mut at, mut now) = (At::from(CODE), 0);
    for round in 0..rounds {
        for n in 0..case.runs.0 {
            (case.before)(board(&mut machine), &mut compiler, round * case.runs.0 + n);
            let deadline = now + case.runs.1;
            while now < deadline {
                let pc = at.pc;
                let left = compiler.run(&mut machine, at, now, deadline, |machine, builder| {
                    builder.source(pc, pc + 16);
                    (case.block)(board(machine), builder, pc);
                });
                (at, now) = (left.at(), left.now);
                match left.next {
                    Next::Run => {}
                    // There is no interpreter, so let the time pass.
                    Next::Finish => now = deadline,
                    Next::Interpret => {
                        assert_eq!(case.name, "refused");
                        // Does as much as an interpreter has to here.
                        at = At::from(place(number(at.pc) + 1));
                        now += 1;
                    }
                }
            }
        }
    }
    Some((board(&mut machine).digest(at, now), compiler.stats()))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, rounds] = &args[..] else {
        for case in CASES {
            println!("{}", case.name);
        }
        return;
    };
    let case = CASES.iter().find(|case| case.name == name);
    let case = case.unwrap_or_else(|| panic!("no case {name}"));
    let rounds = rounds.parse().expect("a number of rounds");
    let (digest, _) = run(case, rounds, case.patience).expect("a host that we generate code for");
    println!("{digest:016x}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_code_does_what_the_recorded_operations_do() {
        for case in CASES {
            let Some((digest, stats)) = run(case, 40, case.patience) else {
                return;
            };
            let (expected, direct) = run(case, 40, NEVER).unwrap();
            assert_eq!(digest, expected, "{}", case.name);
            assert_eq!(direct.blocks, 0, "{}", case.name);
            // Otherwise it measures something else.
            assert_eq!(
                stats.blocks == 0,
                case.patience.least == u32::MAX,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn cases_do_what_their_names_say() {
        let stats = |name| {
            let case = CASES.iter().find(|case| case.name == name).unwrap();
            run(case, 100, case.patience).map(|(_, stats)| stats)
        };
        let Some(events) = stats("events") else {
            return;
        };
        assert!(events.runs >= 6400);
        assert_eq!(stats("generate").unwrap().blocks, 6400);
        assert_eq!(stats("rewrites").unwrap().discarded, 99);
        // Not each time that one changed.
        assert!((1..100).contains(&stats("constants").unwrap().discarded));
        assert_eq!(
            stats("generate-many").unwrap().blocks,
            100 * u64::from(MANY)
        );
        assert_eq!(stats("warm-up").unwrap().blocks, 6400);
        assert_eq!(stats("foreseen-near").unwrap().blocks, 1);
        // The first one ran in another context as well.
        assert_eq!(stats("contexts").unwrap().blocks, 3 * 16 + 1);
        // Enters again each time.
        assert!(stats("refused").unwrap().runs > 10_000);
        for name in ["integers", "memory-near", "beside-code", "calls"] {
            let stats = stats(name).unwrap();
            assert_eq!((stats.blocks, stats.discarded), (1, 0), "{name}");
        }
    }
}
