//! What every host has to get right, with a guest that has no instructions of
//! its own. Random programs run once as plain arithmetic and once generated.

use crate::testing::Random;
use crate::{
    Access, At, Builder, Burst, Clock, CodeMap, Compiler, FloatMode, FloatOp, Int, Layout, Left,
    Machine, Next, Parts, Patience, Receives, Region, Sym, Width,
};
use retroflux_cpu::Word;

mod edges;
mod near;

const RAM: u32 = 1 << 16;
const SLOTS: usize = 100;
const LINES: usize = 4;
// Region 1 starts here, and nothing at all is at `DEVICE`.
const SCRATCH: u32 = 0x1f80_0000;
const DEVICE: u32 = 0x4000_0000;
// The board refuses whatever is here.
const FORBIDDEN: u32 = 0x5000_0000;
// Repeats within the addresses of its region.
// Enough to check accesses to it together.
const SCRATCH_SIZE: u32 = 1024;
// Marks a call that uses registers. Which ones follow in the low bytes.
const USES: u32 = 1 << 16;

fn is_forbidden(address: u32) -> bool {
    address >> 28 == FORBIDDEN >> 28
}

struct Board {
    registers: Vec<u32>,
    ram: Vec<u8>,
    scratch: Vec<u8>,
    map: CodeMap,
    seen: Vec<(u64, u32, u32, u32)>,
    // Bursts that anybody sent.
    received: usize,
    // Those that generated code kept for later.
    waited: usize,
    // Whether bursts go to RAM.
    copies: bool,
}

// Rust may leave anything in the registers that a function need not preserve.
#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code, reason = "nothing else can say what is in a register")]
fn clobber() {
    // SAFETY: it changes nothing but registers that it says it does.
    unsafe {
        std::arch::asm!(
            "mov x4, #1", "mov x5, #1", "mov x6, #1", "mov x7, #1",
            "mov x8, #1", "mov x9, #1", "mov x10, #1", "mov x11, #1",
            "mov x12, #1", "mov x13, #1", "mov x14, #1", "mov x15, #1",
            out("x4") _, out("x5") _, out("x6") _, out("x7") _,
            out("x8") _, out("x9") _, out("x10") _, out("x11") _,
            out("x12") _, out("x13") _, out("x14") _, out("x15") _,
            options(nomem, nostack, preserves_flags),
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code, reason = "nothing else can say what is in a register")]
fn clobber() {
    // SAFETY: it changes nothing but registers that it says it does.
    unsafe {
        std::arch::asm!(
            "mov r8d, 1", "mov r9d, 1", "mov r10d, 1", "mov r11d, 1",
            out("r8") _, out("r9") _, out("r10") _, out("r11") _,
            options(nomem, nostack, preserves_flags),
        );
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
fn clobber() {}

// Generated code can leave the host's own arithmetic in another state.
fn assert_usual_arithmetic() {
    use std::hint::black_box;
    assert_eq!((black_box(2f32) / black_box(3.)).to_bits(), 0x3f2a_aaab);
    assert_eq!(
        (black_box(f32::MIN_POSITIVE) / black_box(2.)).to_bits(),
        1 << 22
    );
}

impl Board {
    fn new(r: &mut Random) -> Self {
        Self {
            registers: (0..SLOTS + LINES)
                .map(|i| if i < SLOTS { r.value() } else { r.below(32) })
                .collect(),
            ram: (0..RAM).map(|_| r.next() as u8).collect(),
            scratch: (0..SCRATCH_SIZE).map(|_| r.next() as u8).collect(),
            map: CodeMap::new(RAM as usize),
            seen: Vec::new(),
            received: 0,
            waited: 0,
            copies: r.below(3) == 0,
        }
    }

    fn at(&mut self, address: u32, width: u32) -> Option<&mut [u8]> {
        let offset = (address & !(width - 1)) as usize;
        if address & 0x7f80_0000 == 0 {
            Some(&mut self.ram[offset & (RAM as usize - 1)..][..width as usize])
        } else if address & 0x7fff_fc00 == SCRATCH {
            Some(&mut self.scratch[offset & (SCRATCH_SIZE as usize - 1)..][..width as usize])
        } else {
            None
        }
    }

    // At `now`, as seen by the guest.
    fn read(&mut self, now: u64, address: u32, width: u32) -> u32 {
        assert_usual_arithmetic();
        if let Some(memory) = self.at(address, width) {
            let mut bytes = [0; 4];
            bytes[..width as usize].copy_from_slice(memory);
            return u32::from_le_bytes(bytes);
        }
        let value = address.wrapping_mul(0x9e37_79b9) ^ self.seen.len() as u32;
        self.seen.push((now, address, width, 0));
        value
    }

    fn write(&mut self, now: u64, address: u32, width: u32, value: u32) {
        assert_usual_arithmetic();
        if let Some(memory) = self.at(address, width) {
            memory.copy_from_slice(&value.to_le_bytes()[..width as usize]);
            if address & 0x7f80_0000 == 0 {
                self.map.wrote(address & (RAM - 1));
            }
        } else {
            let value = value & (u32::MAX >> (32 - width * 8));
            self.seen.push((now, address, width, value));
        }
    }

    fn answer(&mut self, now: u64, id: u32, arg: u32) -> u32 {
        assert_usual_arithmetic();
        if id < 32 && self.copies && arg & 0x7fff_fc00 == SCRATCH {
            let from = (arg & (SCRATCH_SIZE - 1) & !31) as usize;
            let to = arg & (RAM - 1) & !31;
            self.ram[to as usize..][..32].copy_from_slice(&self.scratch[from..][..32]);
            (to..to + 32).step_by(4).for_each(|at| self.map.wrote(at));
            self.received += 1;
            return 0;
        }
        if id < 32
            && let Some(burst) = self.burst(arg)
        {
            self.take(&[burst]);
            return 0;
        }
        let mut arg = arg;
        if id & USES != 0 {
            let (read, changed) = ((id >> 8 & 0xff) as usize, (id & 0xff) as usize);
            arg ^= self.registers[read];
            // A core may find that it has nothing to change after all.
            if arg & 1 != 0 {
                self.registers[changed] = arg.wrapping_mul(3);
            }
        }
        self.seen.push((now, id, 0, arg));
        arg.rotate_left(id) ^ 0x5555_5555
    }
}

impl Board {
    fn take(&mut self, bursts: &[[u8; 32]]) {
        assert_usual_arithmetic();
        self.received += bursts.len();
        let words = bursts.as_flattened().as_chunks().0;
        let words = words.iter().map(|&word| u32::from_le_bytes(word));
        self.seen.extend(words.map(|word| (0, 0, 32, word)));
    }

    // What a prefetch from there sends, if that can wait.
    fn burst(&self, address: u32) -> Option<[u8; 32]> {
        let burst = layout().burst?;
        let from = (address & (SCRATCH_SIZE - 1) & !31) as usize;
        let bytes: [u8; 32] = self.scratch[from..from + 32].try_into().unwrap();
        let first = u32::from_le_bytes(*bytes.first_chunk().unwrap());
        (address & burst.mask == burst.value && first & burst.needs != 0).then_some(bytes)
    }
}

impl Machine for Board {
    fn parts(&mut self) -> Parts<'_> {
        Parts {
            registers: &mut self.registers,
            regions: [&mut self.ram, &mut self.scratch],
            code_map: &mut self.map,
        }
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, note: u8) -> Option<u32> {
        assert_eq!(note, 0xa5);
        let value = (!is_forbidden(address)).then(|| self.read(clock.now(), address, width));
        clobber();
        value
    }
    fn store(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, value: u32) -> Option<()> {
        // Only stores that ignore the low bits get here with any.
        let address = address & !(width - 1);
        let done = (!is_forbidden(address)).then(|| self.write(clock.now(), address, width, value));
        clobber();
        done
    }
    fn call(&mut self, clock: &mut Clock<'_>, id: u32, arg: u32) -> u32 {
        let answer = self.answer(clock.now(), id, arg);
        clobber();
        answer
    }
    fn receives(&mut self) -> Receives {
        // Whether it does must not show.
        if self.seen.len().is_multiple_of(4) {
            Receives::Calls
        } else if self.copies {
            Receives::Copies
        } else {
            Receives::Later
        }
    }
    fn receive(&mut self, bursts: &[[u8; 32]]) {
        self.waited += bursts.len();
        self.take(bursts);
    }
}

fn layout() -> Layout {
    Layout {
        shortest: 4,
        exact: false,
        slots: SLOTS,
        lines: LINES,
        regions: vec![
            Region {
                mask: 0x7f80_0000,
                value: 0,
                size: RAM,
                holds_code: true,
            },
            Region {
                mask: 0x7fff_fc00,
                value: SCRATCH,
                size: SCRATCH_SIZE,
                holds_code: false,
            },
        ],
        burst: Some(Burst {
            mask: 0x7fff_fe00,
            value: SCRATCH,
            needs: 0xe000_0000,
        }),
    }
}

impl Random {
    // Mostly numbers close enough to each other to matter.
    fn float(&mut self) -> u32 {
        const ODD: [u32; 16] = [
            0,
            1,
            0x007f_ffff,
            0x0080_0000,
            0x0080_0001,
            0x3f7f_ffff,
            0x3f80_0000,
            0x4eff_ffff,
            0x4f00_0000,
            0x7f7f_ffff,
            0x7f80_0000,
            0x7f80_0001,
            0x7fc0_0000,
            0x7fff_ffff,
            0x0c00_0000,
            0x3400_0000,
        ];
        let any = self.next();
        let near = match any >> 28 {
            0..=7 => 0x3f80_0000 + ((any & 0x0fff_ffff) >> 3) - (8 << 20),
            8..=10 => 0x0080_0000 + (any & 0x03ff_ffff),
            _ => ODD[any as usize & 15],
        };
        near | self.next() & 1 << 31
    }
}

/// Where a program's effects go: into a block, or straight to the board.
trait Stage<I: Int> {
    fn get(&mut self, slot: usize) -> I;
    fn set(&mut self, slot: usize, value: I);
    fn float(&mut self, op: FloatOp, mode: FloatMode, args: [I; 3]) -> I;
    fn dot(&mut self, mode: FloatMode, terms: &[[I; 2]]) -> I;
    fn transform(&mut self, mode: FloatMode, matrix: usize, vector: usize, to: usize);
    fn load(&mut self, address: I, width: Width, signed: bool, region: Option<u8>, at: u32) -> I;
    fn store(&mut self, address: I, value: I, width: Width, region: Option<u8>, at: u32);
    fn call(&mut self, id: u32, arg: I, at: u32) -> I;
    fn call_with(&mut self, id: u32, arg: I, at: u32, reads: usize, changes: usize) -> I;
    fn prefetch(&mut self, id: u32, address: I, at: u32);
    /// As the two above, but `None` if it has to be repeated.
    fn try_load(
        &mut self,
        address: I,
        width: Width,
        region: Option<u8>,
        at: u32,
        or: Again<I>,
    ) -> Option<I>;
    fn try_store(
        &mut self,
        address: I,
        value: I,
        width: Width,
        region: Option<u8>,
        at: u32,
        or: Again<I>,
    ) -> Option<()>;
    fn fetch(&mut self, line: usize, tag: u32, word: u8, cycles: u8);
    /// Returns true if nothing after this counts.
    fn leave_if(&mut self, flag: I::Flag, target: u32, cost: u32, last: (usize, I)) -> bool;
    fn leave(&mut self, target: I, cost: u32);
}

struct Recording<'b>(&'b Builder);

fn access(width: Width, region: Option<u8>, clock: u32) -> Access {
    Access {
        width,
        region,
        // Try both ways to miss.
        extra: (clock & 1 == 0).then_some([0; 2]),
        clock,
        note: 0xa5,
        retry: None,
    }
}

// Where to go if an access has to be repeated.
#[derive(Clone, Copy)]
struct Again<I> {
    rounds: bool,
    target: u32,
    last: (usize, I),
}

impl<'b> Recording<'b> {
    // As a core has to, decide here what is known already.
    fn repeating(
        &self,
        address: Sym<'b>,
        width: Width,
        region: Option<u8>,
        at: u32,
        (or, loads): (Again<Sym<'b>>, bool),
    ) -> Option<Access> {
        let known = address.known();
        let home = |n| (0..2).find(|&i| layout().regions[i as usize].contains(n));
        if region.is_some() && or.rounds && loads && known.is_some_and(|n| home(n).is_none()) {
            self.0.interpret(or.target, at, Some(or.last));
            return None;
        }
        Some(Access {
            extra: Some([0; 2]),
            retry: Some(self.0.retry(or.rounds, or.target, at, Some(or.last))),
            ..access(
                width,
                region.map(|region| known.and_then(home).unwrap_or(region)),
                at,
            )
        })
    }
}

impl<'b> Stage<Sym<'b>> for Recording<'b> {
    fn get(&mut self, slot: usize) -> Sym<'b> {
        self.0.get(slot)
    }
    fn set(&mut self, slot: usize, value: Sym<'b>) {
        self.0.set(slot, value);
    }
    fn float(&mut self, op: FloatOp, mode: FloatMode, args: [Sym<'b>; 3]) -> Sym<'b> {
        self.0.float(op, mode, args)
    }
    fn dot(&mut self, mode: FloatMode, terms: &[[Sym<'b>; 2]]) -> Sym<'b> {
        self.0.dot(mode, terms)
    }
    fn transform(&mut self, mode: FloatMode, matrix: usize, vector: usize, to: usize) {
        self.0.transform(mode, matrix, vector, to);
    }
    fn load(
        &mut self,
        address: Sym<'b>,
        width: Width,
        signed: bool,
        region: Option<u8>,
        at: u32,
    ) -> Sym<'b> {
        self.0.load(address, signed, access(width, region, at))
    }
    fn store(
        &mut self,
        address: Sym<'b>,
        value: Sym<'b>,
        width: Width,
        region: Option<u8>,
        at: u32,
    ) {
        self.0.store(address, value, access(width, region, at));
    }
    fn try_load(
        &mut self,
        address: Sym<'b>,
        width: Width,
        region: Option<u8>,
        at: u32,
        or: Again<Sym<'b>>,
    ) -> Option<Sym<'b>> {
        let access = self.repeating(address, width, region, at, (or, true))?;
        Some(self.0.load(address, false, access))
    }
    fn try_store(
        &mut self,
        address: Sym<'b>,
        value: Sym<'b>,
        width: Width,
        region: Option<u8>,
        at: u32,
        or: Again<Sym<'b>>,
    ) -> Option<()> {
        let access = self.repeating(address, width, region, at, (or, false))?;
        self.0.store(address, value, access);
        Some(())
    }
    fn call(&mut self, id: u32, arg: Sym<'b>, at: u32) -> Sym<'b> {
        self.0.call(id, arg, at)
    }
    fn prefetch(&mut self, id: u32, address: Sym<'b>, at: u32) {
        self.0.prefetch(id, address, at);
    }
    fn fetch(&mut self, line: usize, tag: u32, word: u8, cycles: u8) {
        let fetch = self.0.fetch(line, tag, word, cycles - 1);
        self.0.delay(fetch, 1);
    }
    fn call_with(
        &mut self,
        id: u32,
        arg: Sym<'b>,
        at: u32,
        reads: usize,
        changes: usize,
    ) -> Sym<'b> {
        self.0.call_with(id, arg, at, &[reads], &[changes])
    }
    fn leave_if(
        &mut self,
        flag: crate::Flag<'b>,
        target: u32,
        cost: u32,
        last: (usize, Sym<'b>),
    ) -> bool {
        self.0.exit_if(flag, target, cost, Some(last));
        self.0.is_closed()
    }
    fn leave(&mut self, target: Sym<'b>, cost: u32) {
        self.0.exit(target, cost, None);
    }
}

struct Direct<'a> {
    // The cycle at which the block starts, plus what fetches took.
    start: u64,
    board: &'a mut Board,
    left: Option<(u32, u32)>,
}

// Where the blocks that repeat accesses pretend to come from.
const SOURCE: std::ops::Range<u32> = 0x100..0x180;

impl Direct<'_> {
    fn repeat(&mut self, at: u32, or: Again<u32>) {
        self.leave_if(true, or.target, at, or.last);
    }
}

impl Stage<u32> for Direct<'_> {
    fn get(&mut self, slot: usize) -> u32 {
        self.board.registers[slot]
    }
    fn set(&mut self, slot: usize, value: u32) {
        self.board.registers[slot] = value;
    }
    fn float(&mut self, op: FloatOp, mode: FloatMode, args: [u32; 3]) -> u32 {
        mode.apply(op, args)
    }
    fn dot(&mut self, mode: FloatMode, terms: &[[u32; 2]]) -> u32 {
        mode.dot(terms)
    }
    fn transform(&mut self, mode: FloatMode, matrix: usize, vector: usize, to: usize) {
        transform(&mut self.board.registers, mode, [matrix, vector, to]);
    }
    fn load(&mut self, address: u32, width: Width, signed: bool, _: Option<u8>, at: u32) -> u32 {
        let value = self
            .board
            .read(self.start + u64::from(at), address, width.bytes());
        match (width, signed) {
            (Width::Byte, true) => value as i8 as u32,
            (Width::Byte, false) => value & 0xff,
            (Width::Half, true) => value as i16 as u32,
            (Width::Half, false) => value & 0xffff,
            (Width::Word, _) => value,
        }
    }
    fn store(&mut self, address: u32, value: u32, width: Width, _: Option<u8>, at: u32) {
        self.board
            .write(self.start + u64::from(at), address, width.bytes(), value);
    }
    fn try_load(
        &mut self,
        address: u32,
        width: Width,
        region: Option<u8>,
        at: u32,
        or: Again<u32>,
    ) -> Option<u32> {
        let rounded = address & !(width.bytes() - 1);
        let refused = if region.is_none() {
            false
        } else if or.rounds {
            self.board.at(rounded, width.bytes()).is_none()
        } else {
            rounded != address
        };
        if refused || is_forbidden(address) {
            self.repeat(at, or);
            return None;
        }
        Some(self.load(address, width, false, None, at))
    }
    fn try_store(
        &mut self,
        address: u32,
        value: u32,
        width: Width,
        region: Option<u8>,
        at: u32,
        or: Again<u32>,
    ) -> Option<()> {
        let rounded = address & !(width.bytes() - 1);
        let refused = region.is_some() && !or.rounds && rounded != address;
        if refused || is_forbidden(address) {
            self.repeat(at, or);
            return None;
        }
        // It would overwrite the block that it is in.
        let ram = &layout().regions[0];
        if ram.contains(address) && SOURCE.contains(&(address & (RAM - 1))) {
            self.repeat(at, or);
            return None;
        }
        self.store(rounded, value, width, None, at);
        Some(())
    }
    fn call(&mut self, id: u32, arg: u32, at: u32) -> u32 {
        self.board.answer(self.start + u64::from(at), id, arg)
    }
    fn prefetch(&mut self, id: u32, address: u32, at: u32) {
        if !address.is_multiple_of(4) || !layout().regions[0].contains(address) {
            self.call(id, address, at);
        }
    }
    fn fetch(&mut self, line: usize, tag: u32, word: u8, cycles: u8) {
        let holds = &mut self.board.registers[SLOTS + line];
        if !(tag..=tag + u32::from(word)).contains(holds) {
            *holds = tag + u32::from(word);
            self.start += u64::from(cycles);
        }
    }
    fn call_with(&mut self, id: u32, arg: u32, at: u32, _: usize, _: usize) -> u32 {
        self.board.answer(self.start + u64::from(at), id, arg)
    }
    fn leave_if(&mut self, flag: bool, target: u32, cost: u32, last: (usize, u32)) -> bool {
        if flag {
            self.board.registers[last.0] = last.1;
            self.left = Some((target, cost));
        }
        flag
    }
    fn leave(&mut self, target: u32, cost: u32) {
        self.left = Some((target, cost));
    }
}

fn transform(registers: &mut [u32], mode: FloatMode, [matrix, vector, to]: [usize; 3]) {
    let row = |i| [0, 1, 2, 3].map(|j| [vector + j, matrix + 4 * j + i]);
    let result = [0, 1, 2, 3].map(|i| mode.dot(&row(i).map(|term| term.map(|i| registers[i]))));
    registers[to..to + 4].copy_from_slice(&result);
}

fn arithmetic<I: Int>(r: &mut Random, a: I, b: I, values: &mut Vec<I>) {
    let signed = r.below(2) == 0;
    match r.below(20) {
        0 => values.push(a.wrapping_add(b)),
        1 => values.push(a.wrapping_sub(b)),
        2 => values.push(a & b),
        3 => values.push(a | b),
        4 => values.push(a ^ b),
        5 => values.push(a.shl(b)),
        6 => values.push(a.shr(b)),
        7 => values.push(a.sar(b)),
        8 => values.push(Int::not(a)),
        9 => values.push(I::from_flag(a.equals(b))),
        10 => values.push(I::from_flag(a.less_signed(b))),
        11 => values.push(I::from_flag(a.less_unsigned(b))),
        12..=14 => {
            let (x, y) = (pick(r, values), pick(r, values));
            let flag = match r.below(3) {
                0 => a.equals(b),
                1 => a.less_signed(b),
                _ => !a.less_unsigned(b),
            };
            values.push(I::select(flag, x, y));
        }
        15 | 16 => {
            let (low, high) = a.multiply(b, signed);
            values.extend([low, high]);
        }
        _ => {
            let (quotient, remainder) = a.divide(b, signed);
            values.extend([quotient, remainder]);
        }
    }
}

fn pick<I: Int>(r: &mut Random, values: &[I]) -> I {
    if r.below(5) == 0 {
        return I::constant(r.value());
    }
    // Mostly recent ones, but enough old ones to run out of registers.
    let reach = if r.below(3) == 0 { 40 } else { 6 };
    let back = r.below(reach) as usize % values.len();
    values[values.len() - 1 - back]
}

const FLOAT_OPS: [FloatOp; 12] = [
    FloatOp::Add,
    FloatOp::Sub,
    FloatOp::Mul,
    FloatOp::Div,
    FloatOp::MulAdd,
    FloatOp::Sqrt,
    FloatOp::Neg,
    FloatOp::Abs,
    FloatOp::FromInt,
    FloatOp::ToInt,
    FloatOp::Equal,
    FloatOp::Less,
];

fn float_mode(r: &mut Random) -> FloatMode {
    FloatMode {
        toward_zero: r.below(2) == 0,
        flush: r.below(2) == 0,
    }
}

// Both runs draw the same numbers, so they do the same things.
/// Every way out leads to `next`, or if there is none to somewhere arbitrary.
fn program<I: Int>(r: &mut Random, stage: &mut impl Stage<I>, next: Option<u32>) {
    let mut values = vec![stage.get(0)];
    let length = 1 + r.below(80);
    let mode = float_mode(r);
    let floats = [0, 0, 6][r.below(3) as usize];
    for at in 1..=length {
        let (a, b) = (pick(r, &values), pick(r, &values));
        let slot = r.below(SLOTS as u32) as usize;
        let width = [Width::Byte, Width::Half, Width::Word][r.below(3) as usize];
        // Where it is, and where it is expected. They can differ.
        let place = [0, 0, 0x8000_0000, SCRATCH, DEVICE][r.below(5) as usize];
        let region = [Some(0), Some(0), Some(1), None][r.below(4) as usize];
        let offset = a & I::constant(0x3ff & !(width.bytes() - 1));
        let known = r.below(6) == 0;
        let address = if known {
            I::constant(place + r.below(256) * 4)
        } else {
            offset.wrapping_add(I::constant(place))
        };
        if r.below(8) < floats {
            let mode = if r.below(8) == 0 { float_mode(r) } else { mode };
            let args = [a, b, pick(r, &values)].map(|arg| match r.below(4) {
                0 => I::constant(r.float()),
                _ => arg,
            });
            if r.below(12) == 0 {
                let first = |r: &mut Random, count| r.below(SLOTS as u32 - count) as usize;
                let (matrix, vector) = (first(r, 15), first(r, 3));
                let to = if r.below(2) == 0 { vector } else { first(r, 3) };
                stage.transform(mode, matrix, vector, to);
                values.push(stage.get(to + r.below(4) as usize));
                continue;
            }
            if r.below(8) == 0 {
                let [x, y, z] = args;
                let terms = [[x, y], [y, z], [z, z], [x, pick(r, &values)]];
                let count = 1 + r.below(4) as usize;
                values.push(stage.dot(mode, &terms[..count]));
                continue;
            }
            values.push(stage.float(FLOAT_OPS[r.below(12) as usize], mode, args));
            continue;
        }
        // Leaving early would lead out of a circle.
        if next.is_none() && r.below(5) == 0 {
            let address = match r.below(8) {
                0 if known => I::constant(FORBIDDEN),
                0 => offset.wrapping_add(I::constant(FORBIDDEN)),
                _ => address,
            };
            let or = Again {
                rounds: r.below(2) == 0,
                target: 0x2000 + at * 4,
                last: (slot, b),
            };
            // Not often misaligned, or few programs would get far.
            let low = if r.below(4) == 0 { 3 } else { 0 };
            let address = address.wrapping_add(a & I::constant(low));
            let done = if r.below(2) == 0 {
                stage
                    .try_load(address, width, region, at, or)
                    .map(|value| values.push(value))
            } else {
                stage.try_store(address, b, width, region, at, or)
            };
            if done.is_none() {
                return;
            }
            continue;
        }
        if r.below(12) == 0 {
            let tag = 4 * [0, 1, 2, 0x1000_0000][r.below(4) as usize];
            stage.fetch(
                r.below(4) as usize,
                tag,
                r.below(4) as u8,
                1 + r.below(9) as u8,
            );
        }
        match r.below(16) {
            0..=2 => values.push(stage.get(slot)),
            3..=5 => stage.set(slot, a),
            6 | 7 => {
                let signed = r.below(2) == 0;
                values.push(stage.load(address, width, signed, region, at));
            }
            8 | 9 => stage.store(address, b, width, region, at),
            10 => values.push(stage.call(at % 32, a, at)),
            11 if r.below(4) == 0 => {
                let flag = if r.below(2) == 0 {
                    a.less_signed(b)
                } else {
                    a.equals(b)
                };
                if stage.leave_if(flag, next.unwrap_or(0x1000 + at * 4), at, (slot, b)) {
                    return;
                }
            }
            12 => {
                let reads = r.below(SLOTS as u32);
                let id = USES | reads << 8 | slot as u32;
                values.push(stage.call_with(id, a, at, reads as usize, slot));
            }
            13 if r.below(2) == 0 => {
                let low = I::constant([0, 0, 0, 3][r.below(4) as usize]);
                stage.prefetch(at % 32, address.wrapping_add(a & low), at);
            }
            _ => arithmetic(r, a, b, &mut values),
        }
    }
    // Keep many values in use until here, more than any host has registers.
    if r.below(2) == 0 {
        for (slot, &value) in values.iter().enumerate().take(SLOTS) {
            stage.set(slot, value);
        }
    }
    let target = pick(r, &values) & I::constant(!3);
    stage.leave(next.map_or(target, I::constant), length + 1);
}

#[test]
fn an_access_can_try_the_other_region_first() {
    for (region, address, moved) in [(0, SCRATCH + 8, 1), (1, 0x208, 0)] {
        let Some(mut compiler) = compiler() else {
            return;
        };
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = address;
        board.registers[2] = 0x1234_5678;
        let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            let access = |cycles| Access {
                width: Width::Word,
                region: Some(region),
                extra: Some(cycles),
                clock: 0,
                // The board would object to this.
                note: 0,
                retry: None,
            };
            let mut cycles = [40; 2];
            cycles[moved] = -3;
            builder.store(builder.get(1), builder.get(2), access(cycles));
            cycles[moved] = 4;
            let loaded = builder.load(builder.get(1), false, access(cycles));
            builder.charge(loaded, moved, 1);
            builder.set(3, loaded);
            builder.exit(Sym::Imm(0x300), 10, None);
        });
        assert_eq!(left.now, 10 - 3 + 5);
        assert_eq!(board.registers[3], 0x1234_5678);
        let memory = [&board.ram[0x208..0x20c], &board.scratch[8..12]][moved];
        assert_eq!(memory, 0x1234_5678u32.to_le_bytes());
    }
}

#[test]
fn a_write_to_compiled_code_in_the_other_region_discards_it() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut board = Board::new(&mut Random(1));
    board.registers[1] = 0x200;
    compiler.run(&mut board, 0x200, 0, 1, |_, builder| {
        builder.source(0x200, 0x204);
        builder.exit(Sym::Imm(0x300), 1, None);
    });
    compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
        let scratch = access(Width::Word, Some(1), 0);
        builder.store(builder.get(1), Sym::Imm(0), scratch);
        builder.exit(Sym::Imm(0x300), 1, None);
    });
    assert!(board.map.is_stale());
}

fn after(runs: u32) -> Patience {
    Patience {
        least: runs,
        most: runs,
        cycles: 1,
    }
}

fn compiler() -> Option<Compiler> {
    let mut made = Compiler::new(layout());
    assert_eq!(made.is_some(), cfg!(generates));
    if let Some(compiler) = &mut made {
        compiler.set_patience(Patience::NONE);
    }
    made
}

/// Count to 100 in blocks that link to each other.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn exercise(code: crate::memory::Code) {
    let mut compiler = Compiler::within(code, layout());
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    board.registers[1] = 0;
    let (mut pc, mut now) = (0x100, 0);
    while pc != 0x300 {
        let left = compiler.run(&mut board, pc, now, now + 10, |_, builder| {
            let count = builder.get(1).wrapping_add(Sym::Imm(1));
            builder.set(1, count);
            builder.exit_if(count.equals(Sym::Imm(100)), 0x300, 1, None);
            builder.exit(Sym::Imm(pc ^ 0x300), 1, None);
        });
        (pc, now) = (left.pc, left.now);
    }
    assert_eq!((board.registers[1], now), (100, 100));
}

#[test]
fn blocks_compute_what_the_operations_say() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    // As generated code, and without it.
    for (round, patience) in (1..=6000u64).flat_map(|round| [(round, 0), (round, 1)]) {
        let mut r = Random(round.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut expected = Board::new(&mut r.clone());
        let mut actual = Board::new(&mut r);
        let mut direct = Direct {
            start: 0,
            board: &mut expected,
            left: None,
        };
        program(&mut r.clone(), &mut direct, None);
        let (pc, cost) = direct.left.unwrap();
        let now = direct.start + u64::from(cost);
        compiler.clear(&mut actual.map);
        compiler.set_patience(after(patience));
        let mut listing = String::new();
        let left = compiler.run(&mut actual, 0x100, 0, 1, |_, builder| {
            builder.source(SOURCE.start, SOURCE.end);
            program(&mut r, &mut Recording(builder), None);
            listing = format!("round {round}\n{builder:?}");
        });
        assert_eq!((left.pc, left.now), (pc, now), "{listing}");
        assert_eq!(actual.registers, expected.registers, "{listing}");
        assert_eq!(actual.seen, expected.seen, "{listing}");
        assert!(actual.ram == expected.ram, "{listing}");
        assert!(actual.scratch == expected.scratch, "{listing}");
    }
}

#[test]
fn blocks_that_go_to_each_other_compute_the_same() {
    const BLOCKS: u64 = 3;
    // Told apart by address, or only by context.
    let start = |round: u64, n: u64| match round % 2 {
        0 => At::from(0x100 + 4 * n as u32),
        _ => At {
            pc: 0x100,
            context: (n as u32).wrapping_mul(0x8000_0001),
        },
    };
    let Some(mut compiler) = compiler() else {
        return;
    };
    for round in 1..=2000u64 {
        let seed = round.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut expected = Board::new(&mut Random(seed));
        let mut actual = Board::new(&mut Random(seed));
        // Each block has its own program, and leads to the next in a circle.
        let block = |n: u64| {
            let next = (n + 1) % BLOCKS;
            (Random(seed ^ ((n + 1) << 40 | 1)), start(round, next))
        };
        let mut end = 0;
        for n in 0..8 * BLOCKS {
            let mut direct = Direct {
                start: end,
                board: &mut expected,
                left: None,
            };
            let (mut r, next) = block(n % BLOCKS);
            program(&mut r, &mut direct, Some(next.pc));
            end = direct.start + u64::from(direct.left.unwrap().1);
        }

        compiler.clear(&mut actual.map);
        // Some start in one way and go on in the other.
        compiler.set_patience(after(round as u32 % 5));
        let (mut at, mut now) = (start(round, 0), 0);
        while now < end {
            let left = compiler.run(&mut actual, at, now, end, |_, builder| {
                let n = (0..BLOCKS).find(|&n| start(round, n) == at);
                let (mut r, next) = block(n.expect("one of them"));
                builder.set_context(next.context);
                program(&mut r, &mut Recording(builder), Some(next.pc));
            });
            assert_usual_arithmetic();
            (at, now) = (left.at(), left.now);
        }

        assert_eq!((at, now), (start(round, 0), end), "round {round}");
        assert_eq!(actual.registers, expected.registers, "round {round}");
        assert_eq!(actual.seen, expected.seen, "round {round}");
        assert!(actual.ram == expected.ram, "round {round}");
        assert!(actual.scratch == expected.scratch, "round {round}");
    }
}

/// Older processors cannot, and none that runs these tests is as old.
#[test]
#[cfg(target_arch = "x86_64")]
fn processors_that_cannot_fuse_agree_about_floating_point() {
    crate::host::WITHOUT_FMA.set(true);
    hosts_agree_about_floating_point();
}

#[test]
fn hosts_agree_about_floating_point() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut r = Random(7);
    let mut board = Board::new(&mut r);
    let mut pc = 0;
    for op in FLOAT_OPS {
        for mode in 0..4 {
            let mode = FloatMode {
                toward_zero: mode & 1 != 0,
                flush: mode & 2 != 0,
            };
            pc += 4;
            for _ in 0..20_000 {
                let args = [r.float(), r.float(), r.float()];
                board.registers[..3].copy_from_slice(&args);
                compiler.run(&mut board, pc, 0, 1, |_, builder| {
                    let args = [0, 1, 2].map(|slot| builder.get(slot));
                    builder.set(3, builder.float(op, mode, args));
                    builder.exit(Sym::Imm(0), 1, None);
                });
                let (actual, expected) = (board.registers[3], mode.apply(op, args));
                assert_eq!(actual, expected, "{op:?} {mode:?} {args:08x?}");
            }
        }
    }
    for mode in [
        FloatMode::default(),
        FloatMode {
            toward_zero: true,
            flush: true,
        },
    ] {
        pc += 4;
        for _ in 0..50_000 {
            let args: [u32; 8] = std::array::from_fn(|_| r.float());
            board.registers[..8].copy_from_slice(&args);
            compiler.run(&mut board, pc, 0, 1, |_, builder| {
                let terms = [0, 2, 4, 6].map(|i| [builder.get(i), builder.get(i + 1)]);
                builder.set(8, builder.dot(mode, &terms));
                builder.exit(Sym::Imm(0), 1, None);
            });
            let expected = mode.dot(args.as_chunks().0);
            assert_eq!(board.registers[8], expected, "{mode:?} {args:08x?}");
        }
    }
    for mode in 0..4 {
        let mode = FloatMode {
            toward_zero: mode & 1 != 0,
            flush: mode & 2 != 0,
        };
        // On a multiple of four or not, in place, and over the matrix.
        for slots in [[0, 16, 20], [1, 18, 23], [4, 0, 0], [2, 20, 5]] {
            pc += 4;
            for _ in 0..20_000 {
                let mut expected: [u32; 32] = std::array::from_fn(|_| r.float());
                board.registers[..32].copy_from_slice(&expected);
                compiler.run(&mut board, pc, 0, 1, |_, builder| {
                    let [matrix, vector, to] = slots;
                    // One that is not in memory yet.
                    builder.set(vector, builder.get(31));
                    builder.transform(mode, matrix, vector, to);
                    builder.exit(Sym::Imm(0), 1, None);
                });
                expected[slots[1]] = expected[31];
                transform(&mut expected, mode, slots);
                assert_eq!(board.registers[..32], expected, "{mode:?} {slots:?}");
            }
        }
    }
    assert_usual_arithmetic();
}

// Counts slot 1 down to zero from block 0x100, adding to slot 2 in block 0x200.
fn two_blocks(pc: u32, builder: &Builder, through_register: bool) {
    let one = Sym::Imm(1);
    builder.source(pc, pc + 4);
    match pc {
        0x100 => {
            let left = builder.get(1);
            builder.exit_if(left.equals(Sym::Imm(0)), 0x300, 1, None);
            builder.set(1, left.wrapping_sub(one));
            let next = if through_register {
                builder.get(3)
            } else {
                Sym::Imm(0x200)
            };
            builder.exit(next, 1, None);
        }
        0x200 => {
            builder.set(2, builder.get(2).wrapping_add(one));
            builder.exit(Sym::Imm(0x100), 1, None);
        }
        _ => {}
    }
}

fn count(compiler: &mut Compiler, board: &mut Board, through_register: bool) {
    let (mut pc, mut now) = (0x100, 0);
    loop {
        let left = compiler.run(board, pc, now, 1 << 20, |_, builder| {
            two_blocks(pc, builder, through_register);
        });
        (pc, now) = (left.pc, left.now);
        if left.next == Next::Interpret {
            break;
        }
    }
    assert_eq!(pc, 0x300);
}

#[test]
fn blocks_go_straight_to_each_other() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    for through_register in [false, true] {
        let mut board = Board::new(&mut Random(1));
        board.registers[1..4].copy_from_slice(&[10_000, 0, 0x200]);
        compiler.clear(&mut board.map);
        let before = compiler.stats().runs;
        count(&mut compiler, &mut board, through_register);
        assert_eq!(board.registers[1..3], [0, 10_000]);
        assert!(compiler.stats().runs - before < 10);
    }
}

/// Goes on from 0x100 to 0x200 or, for odd counts, to 0x400, and back. What the
/// latter adds to a register is in `odd`. Ends at 0x300 and returns when.
fn part(compiler: &mut Compiler, board: &mut Board, turns: u32, costs: [u32; 2], odd: u32) -> u64 {
    board.registers[1..4].copy_from_slice(&[turns, 0, 0]);
    let (mut pc, mut now) = (0x100, 0);
    // Without turns, only the first is of interest.
    let deadline = if turns == 0 { 1 } else { 1 << 30 };
    loop {
        let left = compiler.run(board, pc, now, deadline, |_, builder| {
            let add = |slot, n| builder.set(slot, builder.get(slot).wrapping_add(Sym::Imm(n)));
            builder.source(pc, pc + 4);
            match pc {
                0x100 => {
                    let is_odd = (builder.get(1) & Sym::Imm(1)).equals(Sym::Imm(1));
                    builder.exit_if(is_odd, 0x400, costs[0], None);
                    builder.exit(Sym::Imm(0x200), costs[1], None);
                    return;
                }
                0x200 => add(2, 1),
                _ => add(3, odd),
            }
            add(1, u32::MAX);
            builder.interpret_if(builder.get(1).is_zero(), 0x300, 10);
            builder.exit(Sym::Imm(0x100), 10, None);
        });
        (pc, now) = (left.pc, left.now);
        if left.next == Next::Interpret || now >= deadline {
            return now;
        }
    }
}

// Make the block at 0x100 and then so much else that others are out of reach
// for some branches.
fn separate(compiler: &mut Compiler, board: &mut Board, costs: [u32; 2]) {
    part(compiler, board, 0, costs, 0);
    board.registers[1] = DEVICE;
    for i in 1..4 {
        compiler.run(board, 0x1000 * i, 0, 1, |_, builder| {
            for at in 0..20_000 {
                let ram = access(Width::Word, Some(0), at);
                builder.set(2, builder.load(builder.get(1), false, ram));
            }
            builder.exit(Sym::Imm(0x300), 1, None);
        });
    }
}

#[test]
fn a_block_can_part_to_blocks_anywhere() {
    const TURNS: u32 = 10_000;
    // The last difference fits no immediate.
    for costs in [[3, 3], [3, 5], [5, 3], [3, 5000]] {
        for far in [false, true] {
            let Some(mut compiler) = compiler() else {
                return;
            };
            let mut board = Board::new(&mut Random(1));
            if far {
                separate(&mut compiler, &mut board, costs);
            }
            let before = compiler.stats().runs;
            for odd in [7, 9] {
                let now = part(&mut compiler, &mut board, TURNS, costs, odd);
                let half = TURNS / 2;
                assert_eq!(board.registers[1..4], [0, half, half * odd]);
                let expected = half * (costs[0] + costs[1]) + TURNS * 10;
                assert_eq!(now, expected.into(), "{costs:?} {far}");
                // Have only the other one made again.
                board.write(0, 0x400, 4, 0);
            }
            let runs = compiler.stats().runs - before;
            assert!(runs < 40, "{runs}: they are not linked");
        }
    }
}

#[test]
fn a_changed_block_is_made_again_wherever_it_was_reached_from() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    for through_register in [false, true] {
        let mut board = Board::new(&mut Random(1));
        board.registers[1..4].copy_from_slice(&[100, 0, 0x200]);
        compiler.clear(&mut board.map);
        count(&mut compiler, &mut board, through_register);
        let blocks = compiler.stats().blocks;
        board.write(0, 0x204, 4, 0); // Beside it: nothing changes.
        board.registers[1] = 100;
        count(&mut compiler, &mut board, through_register);
        assert_eq!(compiler.stats().blocks, blocks);
        board.write(0, 0x200, 4, 0);
        board.registers[1] = 100;
        count(&mut compiler, &mut board, through_register);
        assert_eq!(compiler.stats().blocks, blocks + 1);
        assert_eq!(board.registers[2], 300);
    }
}

#[test]
fn generated_code_notices_that_it_overwrites_generated_code() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut board = Board::new(&mut Random(1));
    board.registers[1] = 0x204;
    let write = |compiler: &mut Compiler, board: &mut Board| {
        // Goes round until the time is up, unless its write matters.
        compiler.run(board, 0x100, 0, 1000, |_, builder| {
            builder.source(0x100, 0x104);
            let ram = access(Width::Word, Some(0), 0);
            builder.store(builder.get(1), Sym::Imm(0), ram);
            builder.exit(Sym::Imm(0x100), 1, None);
        })
    };
    let block = |_: &mut Board, builder: &Builder| {
        builder.source(0x200, 0x204);
        builder.exit(Sym::Imm(0x100), 1, None);
    };
    write(&mut compiler, &mut board);
    compiler.run(&mut board, 0x200, 0, 1, block);
    // Beside the block, on the same page.
    assert_eq!(write(&mut compiler, &mut board).now, 1000);
    assert!(!board.map.is_stale());
    board.registers[1] = 0x200;
    assert_eq!(write(&mut compiler, &mut board).now, 1);
    assert!(board.map.is_stale());
    compiler.run(&mut board, 0x200, 0, 1, block);
    assert_eq!(compiler.stats().discarded, 1);
    assert_eq!(compiler.stats().blocks, 3);
}

/// What [`near_a_constant`] does with the word at 0x204.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    Add,
    /// Overwrites it from the same block first.
    AddAfterWriting,
    /// The core only goes on if it knows what it is.
    Know,
    /// The block takes longer if the core knows what it is.
    Wait,
    /// It is code as well.
    Run,
}

/// Goes round until the time is up, adding what is at 0x204 to register 1.
fn near_a_constant(compiler: &mut Compiler, board: &mut Board, uses: Use, time: u64) -> Left {
    compiler.run(board, 0x100, 0, time, |board, builder| {
        builder.source(0x100, 0x104);
        if uses == Use::AddAfterWriting {
            let ram = Access {
                retry: Some(builder.retry(false, 0x100, 0, None)),
                ..access(Width::Word, Some(0), 0)
            };
            builder.store(builder.get(2), builder.get(1), ram);
        }
        if uses == Use::Run {
            builder.source(0x204, 0x208);
        }
        let value = u32::from_le_bytes(board.ram[0x204..0x208].try_into().unwrap());
        let value = builder.constant(0x204, value);
        builder.set(1, builder.get(1).wrapping_add(value));
        if uses == Use::Know && !matches!(value, Sym::Imm(_)) {
            return builder.interpret(0x100, 1, None);
        }
        let known = matches!(value, Sym::Imm(_));
        let cost = if uses == Use::Wait && known { 2 } else { 1 };
        builder.exit(Sym::Imm(0x100), cost, None);
    })
}

#[test]
fn a_constant_that_keeps_changing_does_not_cost_a_block_each_time() {
    for patience in [Patience::NONE, after(u32::MAX)] {
        let Some(mut compiler) = compiler() else {
            return;
        };
        compiler.set_patience(patience);
        let mut board = Board::new(&mut Random(1));
        for n in 0..1000 {
            board.write(0, 0x204, 4, n);
            board.registers[1] = 0;
            let left = near_a_constant(&mut compiler, &mut board, Use::Add, 3);
            assert_eq!((left.now, board.registers[1]), (3, 3 * n));
        }
        assert!(compiler.stats().discarded < 100);
        // Its code still counts.
        let discarded = compiler.stats().discarded;
        board.write(0, 0x100, 4, 0);
        near_a_constant(&mut compiler, &mut board, Use::Add, 3);
        assert_eq!(compiler.stats().discarded, discarded + 1);
    }
}

#[test]
fn a_block_treats_its_constants_the_same_however_often_they_changed() {
    for uses in [
        Use::Add,
        Use::AddAfterWriting,
        Use::Know,
        Use::Wait,
        Use::Run,
    ] {
        for patience in [Patience::NONE, after(u32::MAX)] {
            let Some(mut old) = compiler() else {
                return;
            };
            old.set_patience(patience);
            let mut board = Board::new(&mut Random(1));
            for n in 0..100 {
                let value = 0x300 + n % 7 * 4;
                board.write(0, 0x204, 4, value);
                let Some(mut new) = compiler() else {
                    return;
                };
                new.set_patience(patience);
                let mut other = Board::new(&mut Random(1));
                other.write(0, 0x204, 4, value);
                for at in [0x204, 0x208] {
                    let runs = [(&mut old, &mut board), (&mut new, &mut other)];
                    let [a, b] = runs.map(|(compiler, board)| {
                        (board.registers[1], board.registers[2]) = (5, at);
                        let left = near_a_constant(compiler, board, uses, 10);
                        let word: [u8; 4] = board.ram[0x204..0x208].try_into().unwrap();
                        (left.at(), left.now, left.next, board.registers[1], word)
                    });
                    assert_eq!(a, b, "{uses:?} {n} {at:#x}");
                }
            }
        }
    }
}

#[test]
fn a_block_still_guards_its_constant_after_a_neighbor_went() {
    for patience in [Patience::NONE, after(u32::MAX)] {
        let Some(mut compiler) = compiler() else {
            return;
        };
        compiler.set_patience(patience);
        let mut board = Board::new(&mut Random(1));
        let neighbor = |compiler: &mut Compiler, board: &mut Board| {
            compiler.run(board, 0x400, 0, 1, |board, builder| {
                builder.source(0x400, 0x404);
                let value = board.ram[0x208..0x20c].try_into().unwrap();
                let value = builder.constant(0x208, u32::from_le_bytes(value));
                builder.set(3, value);
                builder.exit(Sym::Imm(0x400), 1, None);
            });
        };
        // Elsewhere, so that the block itself is not in the way.
        board.registers[2] = 0x300;
        for n in 0..40 {
            board.write(0, 0x204, 4, n);
            board.write(0, 0x208, 4, n);
            near_a_constant(&mut compiler, &mut board, Use::AddAfterWriting, 1);
            neighbor(&mut compiler, &mut board);
        }
        // Discards only the neighbor.
        board.write(0, 0x400, 4, 0);
        board.registers[2] = 0x204;
        let left = near_a_constant(&mut compiler, &mut board, Use::AddAfterWriting, 1);
        assert_eq!(left.next, Next::Interpret, "{patience:?}");
    }
}

/// Writes to 0x204 when anything is stored to a device, as a transfer would.
struct Transfers(Board);

impl Machine for Transfers {
    fn parts(&mut self) -> Parts<'_> {
        self.0.parts()
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, note: u8) -> Option<u32> {
        self.0.load(clock, address, width, note)
    }
    fn store(&mut self, _: &mut Clock<'_>, _: u32, _: u32, value: u32) -> Option<()> {
        self.0.write(0, 0x204, 4, value);
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, value: u32) -> u32 {
        self.0.write(0, 0x204, 4, value);
        0
    }
}

#[test]
fn a_block_notices_a_transfer_over_its_constant_however_often_that_changed() {
    // Something else in the block may have written there already.
    for twice in [false, true] {
        for patience in [Patience::NONE, after(u32::MAX)] {
            let Some(mut compiler) = compiler() else {
                return;
            };
            compiler.set_patience(patience);
            let mut machine = Transfers(Board::new(&mut Random(1)));
            for n in 0..40 {
                machine.0.write(0, 0x204, 4, n);
                machine.0.registers[1] = 0x6000_0000;
                let left = compiler.run(&mut machine, 0x100, 0, 1, |machine, builder| {
                    builder.source(0x100, 0x104);
                    if twice {
                        builder.call(0, Sym::Imm(1000), 0);
                    }
                    let device = Access {
                        retry: Some(builder.retry(false, 0x100, 0, None)),
                        ..access(Width::Word, Some(0), 0)
                    };
                    builder.store(builder.get(1), Sym::Imm(2000), device);
                    let value = machine.0.ram[0x204..0x208].try_into().unwrap();
                    let value = builder.constant(0x204, u32::from_le_bytes(value));
                    builder.set(2, value);
                    builder.exit(Sym::Imm(0x100), 1, None);
                });
                assert_eq!(left.next, Next::Interpret, "{twice} {patience:?} {n}");
            }
        }
    }
}

#[test]
#[should_panic(expected = "bursts need code in the first region")]
fn bursts_need_a_first_region_with_code() {
    let mut layout = layout();
    layout.regions[0].holds_code = false;
    let _ = Compiler::new(layout);
}

#[test]
#[should_panic(expected = "a mask with bits below the size")]
fn a_region_repeats_within_its_addresses() {
    let mut layout = layout();
    layout.regions[0].mask |= layout.regions[0].size >> 1;
    let _ = Compiler::new(layout);
}

#[test]
fn a_block_ends_when_the_time_is_up() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut board = Board::new(&mut Random(1));
    let left = compiler.run(&mut board, 0x100, 1000, 1500, |_, builder| {
        builder.exit(Sym::Imm(0x100), 7, None);
    });
    assert_eq!(left.pc, 0x100);
    assert!((1500..1507).contains(&left.now), "{}", left.now);
}

#[test]
fn a_computed_address_that_was_never_run_comes_back() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    // Odd ones look the most like an entry that is not in use.
    for target in (0..64).chain([u32::MAX, u32::MAX - 3]) {
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = target;
        compiler.clear(&mut board.map);
        let left = compiler.run(&mut board, 0x100, 0, 1000, |_, builder| {
            builder.exit(builder.get(1), 1, None);
        });
        assert_eq!((left.pc, left.now), (target, 1));
    }
}

#[test]
fn a_long_block_takes_as_long_as_it_says() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut board = Board::new(&mut Random(1));
    for (pc, cost) in [(0x100, 4095), (0x104, 4096), (0x108, 1_000_001)] {
        let left = compiler.run(&mut board, pc, 0, 1, |_, builder| {
            builder.exit(Sym::Imm(0x200), cost, None);
        });
        assert_eq!(left.now, cost.into());
    }
}

#[test]
fn a_block_beyond_what_branches_reach_runs_without_code() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut board = Board::new(&mut Random(1));
    board.registers[1] = DEVICE;
    let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
        for at in 0..60_000 {
            let ram = access(Width::Word, Some(0), at);
            let value = builder.load(builder.get(1), false, ram);
            builder.set(2, value);
        }
        builder.exit(Sym::Imm(0x200), 1, None);
    });
    assert_eq!(left.pc, 0x200);
    assert_eq!(compiler.stats().blocks, 0);
    // The rest still works.
    let left = compiler.run(&mut board, 0x200, 0, 1, |_, builder| {
        builder.exit(Sym::Imm(0x300), 1, None);
    });
    assert_eq!(left.pc, 0x300);
}

#[test]
fn addresses_that_we_decline_do_not_pile_up() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let mut board = Board::new(&mut Random(1));
    let before = compiler.stats().emptied;
    for _ in 0..200_000 {
        let left = compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
            builder.source(0x100, 0x104);
        });
        assert_eq!((left.next, left.now), (Next::Interpret, 0));
        board.write(0, 0x100, 4, 0);
    }
    assert!(compiler.stats().emptied > before);
}

#[test]
fn an_estimate_follows_registers_from_the_start_of_the_block() {
    let builder = Builder::new(SLOTS);
    let entry = [0x1000, 7];
    let index = builder.get(1).shl(Sym::Imm(2));
    let address = builder.get(0).wrapping_add(index);
    assert_eq!(builder.estimate(address, &entry), Some(0x101c));
    builder.set(0, address);
    let next = builder.get(0).wrapping_add(Sym::Imm(4));
    assert_eq!(builder.estimate(next, &entry), Some(0x1020));

    let loaded = builder.load(address, false, access(Width::Word, None, 0));
    assert_eq!(builder.estimate(loaded, &entry), None);
    let mark = builder.mark();
    builder.call_with(0, Sym::Imm(0), 0, &[], &[1]);
    assert_eq!(builder.estimate(builder.get(1), &entry), None);
    builder.rewind(mark);
    assert_eq!(builder.estimate(index, &entry), Some(28));
}

#[test]
fn marks_can_be_gone_back_to_one_after_another() {
    let builder = Builder::new(SLOTS);
    let entry = [0x1000, 7];
    let estimate = |slot| builder.estimate(builder.get(slot), &entry);
    let start = builder.mark();
    builder.set(0, Sym::Imm(1));
    builder.set(1, builder.get(1).wrapping_add(Sym::Imm(1)));
    let changed = builder.mark();
    builder.set(0, Sym::Imm(2));
    builder.set(0, Sym::Imm(3));
    builder.call_with(0, Sym::Imm(0), 0, &[0], &[1]);
    assert_eq!((estimate(0), estimate(1)), (Some(3), None));

    builder.rewind(changed);
    assert_eq!((estimate(0), estimate(1)), (Some(1), Some(8)));
    builder.set(0, Sym::Imm(4));
    builder.rewind(start);
    assert!(builder.is_untouched(0) && builder.is_untouched(1));
    assert_eq!((estimate(0), estimate(1)), (Some(0x1000), Some(7)));
}

#[test]
#[cfg(generates)]
#[should_panic(expected = "without an exit")]
fn a_block_has_to_end() {
    let mut board = Board::new(&mut Random(1));
    compiler().unwrap().run(&mut board, 0x100, 0, 1, |_, b| {
        b.call(0, Sym::Imm(0), 0);
    });
}

#[test]
#[cfg(generates)]
#[should_panic(expected = "without an exit")]
fn a_block_has_to_end_even_if_a_branch_may_leave_it() {
    let mut board = Board::new(&mut Random(1));
    compiler().unwrap().run(&mut board, 0x100, 0, 1, |_, b| {
        b.exit_if(b.get(1).is_zero(), 0x1234, 1, None);
    });
}

#[test]
#[should_panic(expected = "no slot 100")]
fn an_exit_cannot_write_beyond_the_registers() {
    Builder::new(SLOTS).exit(Sym::Imm(0), 1, Some((SLOTS, Sym::Imm(1))));
}

// Changes the code at 0x200 during one of the calls that it gets, as a
// transfer that a device starts could.
struct Changing {
    board: Board,
    calls: u32,
}

impl Changing {
    fn called(&mut self) -> u32 {
        self.calls += 1;
        if self.calls == 11 {
            self.board.write(0, 0x200, 4, 1);
        }
        0
    }
}

impl Machine for Changing {
    fn parts(&mut self) -> Parts<'_> {
        self.board.parts()
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        Some(self.called())
    }
    fn store(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        self.called();
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        self.called()
    }
}

#[test]
fn code_that_changes_during_any_call_does_not_run_again() {
    for how in ["load", "store", "call"] {
        let Some(mut compiler) = compiler() else {
            return;
        };
        let mut machine = Changing {
            board: Board::new(&mut Random(1)),
            calls: 0,
        };
        machine.board.write(0, 0x200, 4, 0);
        machine.board.registers[2] = 0;
        let (mut pc, mut now) = (0x100, 0);
        while now < 1000 {
            let left = compiler.run(&mut machine, pc, now, 1000, |machine, b| {
                b.source(pc, pc + 4);
                if pc == 0x200 {
                    // The word in memory is what to add.
                    let n = machine.board.read(0, pc, 4);
                    b.set(2, b.get(2).wrapping_add(Sym::Imm(n)));
                    return b.exit(Sym::Imm(0x100), 1, None);
                }
                let access = access(Width::Word, None, 0);
                match how {
                    "load" => drop(b.load(Sym::Imm(DEVICE), false, access)),
                    "store" => b.store(Sym::Imm(DEVICE), Sym::Imm(0), access),
                    _ => drop(b.call(0, Sym::Imm(0), 0)),
                }
                b.exit(Sym::Imm(0x200), 1, None);
            });
            (pc, now) = (left.pc, left.now);
        }
        // Ten turns of 500 came before the change.
        assert_eq!(machine.board.registers[2], 490, "{how}");
    }
}

// Gives up its RAM during a call, but keeps it, so that nothing dangles.
struct Moving {
    board: Board,
    old: Vec<Vec<u8>>,
    /// Rather when asked what it receives, and then only so many times.
    when_asked: Option<u32>,
}

impl Moving {
    fn new(when_asked: Option<u32>) -> Self {
        Self {
            board: Board::new(&mut Random(1)),
            old: Vec::new(),
            when_asked,
        }
    }

    fn replace(&mut self) {
        let new = self.board.ram.clone();
        self.old.push(std::mem::replace(&mut self.board.ram, new));
    }
}

impl Machine for Moving {
    fn parts(&mut self) -> Parts<'_> {
        self.board.parts()
    }
    fn load(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u8) -> Option<u32> {
        Some(0)
    }
    fn store(&mut self, _: &mut Clock<'_>, _: u32, _: u32, _: u32) -> Option<()> {
        Some(())
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        if self.when_asked.is_none() {
            self.replace();
        }
        0
    }
    fn receives(&mut self) -> Receives {
        if let Some(left @ 1..) = &mut self.when_asked {
            *left -= 1;
            self.replace();
        }
        Receives::Calls
    }
}

/// What `act` says when it ends the process, as a panic within generated code
/// does. Runs the test again in a process of its own for that.
fn dies(test: &str, case: &str, act: impl FnOnce()) -> Option<String> {
    const CHILD: &str = "RECOMPILER_TEST_CHILD";
    match std::env::var(CHILD) {
        Ok(this) if this == case => {
            act();
            std::process::exit(0);
        }
        Ok(_) => return None,
        Err(_) => {}
    }
    compiler()?;
    let child = this_test()
        .args(["--exact", &format!("tests::{test}"), "--nocapture"])
        .env(CHILD, case)
        .output()
        .unwrap();
    assert!(!child.status.success(), "{case} survived");
    Some(String::from_utf8_lossy(&child.stderr).into_owned())
}

fn call_and_store(machine: &mut Moving) {
    compiler().unwrap().run(machine, 0x100, 0, 1, |_, b| {
        b.call(0, Sym::Imm(0), 0);
        b.store(
            Sym::Imm(16),
            Sym::Imm(0x1234),
            access(Width::Word, Some(0), 0),
        );
        b.exit(Sym::Imm(0), 1, None);
    });
}

#[test]
fn a_machine_cannot_replace_its_memory_during_a_call() {
    // The first time it is asked is before generated code starts.
    for (case, when_asked) in [("replace", None), ("replace when asked", Some(2))] {
        let said = dies(
            "a_machine_cannot_replace_its_memory_during_a_call",
            case,
            || call_and_store(&mut Moving::new(when_asked)),
        );
        if let Some(said) = said {
            assert!(said.contains("replaced its memory"), "{case}: {said}");
        }
    }
}

#[test]
fn a_machine_can_replace_its_memory_before_generated_code_runs() {
    if compiler().is_none() {
        return;
    }
    let mut machine = Moving::new(Some(1));
    machine.board.ram[16..20].fill(0);
    call_and_store(&mut machine);
    assert_eq!(machine.old.len(), 1);
    assert_eq!(machine.board.ram[16..20], 0x1234u32.to_le_bytes());
}

#[test]
fn a_block_that_was_forgotten_goes_on_the_same() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    let results = [0, 1, 1000].map(|patience| {
        let mut board = Board::new(&mut Random(1));
        compiler.clear(&mut board.map);
        compiler.set_patience(after(patience));
        let before = compiler.stats().recorded;
        for now in 0..12 {
            // Four blocks with more operations than we keep.
            let pc = 0x100 + 4 * (now as u32 % 4);
            compiler.run(&mut board, pc, now, now + 1, |_, builder| {
                let mut value = builder.get(1);
                for n in 0..20_000 {
                    value = value.multiply(Sym::Imm(3), false).0;
                    value = value.wrapping_add(Sym::Imm(n));
                }
                builder.set(1, value);
                builder.source(pc, pc + 4);
                builder.exit(Sym::Imm(pc), 1, None);
            });
        }
        (compiler.stats().recorded - before, board.registers[1])
    });
    assert_eq!((results[0].0, results[2].0), (4, 12));
    assert_eq!(results[0].1, results[1].1);
    assert_eq!(results[0].1, results[2].1);
}

// Guests with short instructions start blocks between words.
#[test]
fn a_block_depends_on_every_word_it_touches() {
    for (start, end, words) in [
        (0x202, 0x204, 0x200..0x204),
        (0x202, 0x206, 0x200..0x208),
        (0x200, 0x202, 0x200..0x204),
        (0x2fe, 0x302, 0x2fc..0x304),
        (0, 2, 0..4),
    ] {
        for at in words.step_by(4) {
            let Some(mut compiler) = compiler() else {
                return;
            };
            let mut board = Board::new(&mut Random(1));
            compiler.run(&mut board, 0x100, 0, 1, |_, builder| {
                builder.source(start, end);
                builder.exit(Sym::Imm(0x300), 1, None);
            });
            board.write(0, at, 4, 0);
            assert!(board.map.is_stale(), "{start:#x}..{end:#x} at {at:#x}");
        }
    }
}

// Overwrites the block at 0x200, then gets time back from a later access.
#[test]
fn time_given_back_does_not_enter_a_changed_block() {
    for patience in [0, 1000] {
        let Some(mut compiler) = compiler() else {
            return;
        };
        compiler.set_patience(after(patience));
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = 0x200;
        board.registers[2] = 0x208;
        compiler.run(&mut board, 0x200, 0, 1, |_, builder| {
            builder.source(0x200, 0x204);
            builder.set(3, Sym::Imm(0xbad));
            builder.exit(Sym::Imm(0x300), 1, None);
        });
        board.registers[3] = 0;
        let left = compiler.run(&mut board, 0x100, 0, 1000, |_, builder| {
            let ram = access(Width::Word, Some(0), 0);
            builder.store(builder.get(1), Sym::Imm(0), ram);
            let cheap = Access {
                region: Some(1),
                extra: Some([-100, -100]),
                ..ram
            };
            builder.set(4, builder.load(builder.get(2), false, cheap));
            builder.exit(Sym::Imm(0x200), 1, None);
        });
        assert_eq!(board.registers[3], 0, "patience {patience}");
        assert_eq!(left.pc, 0x200);
    }
}

#[test]
fn leaving_for_the_interpreter_at_once_takes_no_time() {
    for patience in [0, 1000] {
        let Some(mut compiler) = compiler() else {
            return;
        };
        compiler.set_patience(after(patience));
        let mut board = Board::new(&mut Random(1));
        let left = compiler.run(&mut board, 0x100, 50, 90, |_, builder| {
            builder.interpret_if(builder.get(1).equals(builder.get(1)), 0x100, 0);
            builder.exit(Sym::Imm(0x300), 1, None);
        });
        assert_eq!((left.pc, left.now, left.next), (0x100, 50, Next::Interpret));
    }
}

#[test]
fn a_block_belongs_to_the_context_it_was_recorded_in() {
    let Some(mut compiler) = compiler() else {
        return;
    };
    // Goes round between two contexts of one address, which add 1 and 100.
    for through_register in [false, true] {
        let mut board = Board::new(&mut Random(1));
        (board.registers[1], board.registers[2]) = (0, 0x100);
        compiler.clear(&mut board.map);
        let before = compiler.stats();
        let (mut at, mut now) = (At::from(0x100), 0);
        while now < 1000 {
            let left = compiler.run(&mut board, at, now, 1000, |_, builder| {
                assert_eq!(builder.context(), at.context);
                let other = at.context ^ 0xffff_0001;
                let add = if at.context == 0 { 1 } else { 100 };
                builder.source(0x100, 0x104);
                builder.set(1, builder.get(1).wrapping_add(Sym::Imm(add)));
                builder.set_context(other);
                let target = if through_register {
                    builder.get(2)
                } else {
                    Sym::Imm(0x100)
                };
                builder.exit(target, 1, None);
            });
            (at, now) = (left.at(), left.now);
        }
        assert_eq!((board.registers[1], at.context), (500 * 101, 0));
        let stats = compiler.stats();
        assert_eq!(stats.blocks - before.blocks, 2);
        assert!(stats.runs - before.runs < 10, "they find each other");
        // Both come from the same word.
        board.write(0, 0x100, 4, 0);
        compiler.run(&mut board, 0x200, 0, 1, |_, builder| {
            builder.exit(Sym::Imm(0), 1, None);
        });
        assert_eq!(compiler.stats().discarded - stats.discarded, 2);
    }
}

#[test]
fn going_back_to_a_mark_restores_the_context() {
    let builder = Builder::new(SLOTS);
    builder.set_context(1);
    let mark = builder.mark();
    builder.set_context(2);
    builder.rewind(mark);
    assert_eq!(builder.context(), 1);
}

#[test]
fn short_instructions_have_targets_of_their_own() {
    let short = Layout {
        shortest: 2,
        ..layout()
    };
    let Some(mut compiler) = Compiler::new(short) else {
        return;
    };
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    board.registers[1] = 0x100;
    let (mut pc, mut now) = (0x100, 0);
    while now < 1000 {
        // Two addresses within a word, each of which computes the other.
        let left = compiler.run(&mut board, pc, now, 1000, |_, builder| {
            let other = builder.get(1) ^ Sym::Imm(2);
            builder.set(1, other);
            builder.exit(other, 1, None);
        });
        (pc, now) = (left.pc, left.now);
    }
    assert!(compiler.stats().runs < 10, "they stay in the table");
}

#[test]
fn an_exact_block_never_ends_past_the_deadline() {
    let exact = Layout {
        exact: true,
        ..layout()
    };
    for patience in [0, 1000] {
        let Some(mut compiler) = Compiler::new(exact.clone()) else {
            return;
        };
        compiler.set_patience(after(patience));
        let mut board = Board::new(&mut Random(1));
        board.registers[1] = SCRATCH;
        for deadline in 0..100 {
            // Takes 7 cycles, or as an access can be, 10.
            let left = compiler.run(&mut board, 0x100, 0, deadline, |_, builder| {
                let slow = Access {
                    extra: Some([3, -2]),
                    ..access(Width::Word, Some(0), 0)
                };
                builder.set(2, builder.load(builder.get(1), false, slow));
                builder.exit(Sym::Imm(0x100), 7, None);
            });
            assert_eq!(left.pc, 0x100);
            assert!(left.now <= deadline, "{left:?} {deadline}");
            // It goes on for as long as there is room for the worst.
            assert!(left.now + 10 > deadline, "{left:?} {deadline}");
            let done = left.now == deadline && deadline > 0;
            assert_eq!(left.next, if done { Next::Run } else { Next::Finish });
        }
    }
}

#[test]
fn only_an_access_with_a_retry_can_be_refused() {
    for (name, patience, store) in [("load", 0, false), ("store", 0, true), ("cold", 9, true)] {
        let said = dies("only_an_access_with_a_retry_can_be_refused", name, || {
            let mut board = Board::new(&mut Random(1));
            let mut compiler = compiler().unwrap();
            compiler.set_patience(after(patience));
            compiler.run(&mut board, 0x100, 0, 1, |_, b| {
                let plain = access(Width::Word, None, 0);
                if store {
                    b.store(Sym::Imm(FORBIDDEN), Sym::Imm(0), plain);
                } else {
                    b.set(1, b.load(Sym::Imm(FORBIDDEN), false, plain));
                }
                b.exit(Sym::Imm(0), 1, None);
            });
        });
        if let Some(said) = said {
            assert!(said.contains("without a retry"), "{name}: {said}");
        }
    }
}

// Runs this program again, through an emulator if the tests need one.
fn this_test() -> std::process::Command {
    let this = std::env::current_exe().unwrap();
    let runner = std::env::var("RECOMPILER_TEST_RUNNER").unwrap_or_default();
    let mut words = runner.split_whitespace();
    let Some(program) = words.next() else {
        return std::process::Command::new(this);
    };
    let mut command = std::process::Command::new(program);
    command.args(words).arg(this);
    command
}

#[test]
fn bursts_wait_until_the_machine_is_asked() {
    let Some(mut compiler) = Compiler::new(layout()) else {
        return;
    };
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    // It receives them.
    board.copies = false;
    board.seen.push((0, 0, 0, 0));
    board.registers[1] = SCRATCH;
    board.scratch[..4].copy_from_slice(&0xe000_0000u32.to_le_bytes());
    let send = |board: &mut Board, compiler: &mut Compiler, blocks: u64| {
        board.seen.truncate(1);
        board.received = 0;
        compiler.run(board, 0x100, 0, blocks, |_, builder| {
            builder.set(2, builder.get(2).wrapping_add(Sym::Imm(1)));
            builder.store(
                Sym::Imm(SCRATCH + 4),
                builder.get(2),
                access(Width::Word, Some(1), 0),
            );
            builder.prefetch(7, builder.get(1), 0);
            builder.exit(Sym::Imm(0x100), 1, None);
        });
        board.received
    };
    let first = board.registers[2];
    for blocks in [1, 31, 32, 33, 100] {
        board.registers[2] = first;
        board.waited = 0;
        assert_eq!(send(&mut board, &mut compiler, blocks), blocks as usize);
        if !cfg!(target_arch = "arm") {
            // Each call makes room again.
            assert_eq!(board.waited, (blocks - blocks / 33) as usize);
        }
        // In order, none twice.
        let second = |i: usize| board.seen[1 + 8 * i + 1].3;
        for i in 0..blocks as usize {
            assert_eq!(second(i), first.wrapping_add(i as u32 + 1));
        }
    }
    // The machine is called at once for one that cannot wait.
    board.scratch[..4].copy_from_slice(&[0; 4]);
    assert_eq!(send(&mut board, &mut compiler, 3), 0);
    let calls: Vec<_> = board.seen[1..]
        .iter()
        .map(|&(now, id, ..)| (now, id))
        .collect();
    assert_eq!(calls, [(0, 7), (1, 7), (2, 7)]);
}

#[test]
fn bursts_go_straight_to_the_first_region() {
    let Some(mut compiler) = Compiler::new(layout()) else {
        return;
    };
    compiler.set_patience(Patience::NONE);
    let mut board = Board::new(&mut Random(1));
    board.copies = true;
    board.seen.push((0, 0, 0, 0));
    // The low bits of the address do not matter, nor that this first word is
    // of the kind that cannot wait.
    board.scratch[0x3a0..0x3a4].copy_from_slice(&[0; 4]);
    board.registers[1] = SCRATCH + 0x3a7;
    let mut send = |board: &mut Board, pc| {
        board.received = 0;
        compiler.run(board, pc, 0, 1, |_, builder| {
            builder.source(pc, pc + 4);
            builder.prefetch(7, builder.get(1), 0);
            builder.exit(Sym::Imm(pc), 1, None);
        });
    };
    let to = ((SCRATCH + 0x3a0) & (RAM - 1)) as usize;
    let mut expected = board.ram.clone();
    expected[to..to + 32].copy_from_slice(&board.scratch[0x3a0..0x3c0]);

    send(&mut board, 0x100);
    assert!(board.ram == expected);
    let called = usize::from(cfg!(target_arch = "arm"));
    assert_eq!(board.received, called);

    // It could overwrite code that is close by, so the machine is called.
    send(&mut board, to as u32 & !0xff);
    assert!(board.ram == expected);
    assert_eq!(board.received, 1);

    // Elsewhere it is not a burst.
    board.registers[1] = 0x6000_0000;
    send(&mut board, 0x100);
    assert!(board.ram == expected);
    assert_eq!((board.received, board.seen.len()), (0, 2));
}

/// Has no more of the second region than one burst.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
struct Small(Board);

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl Machine for Small {
    fn parts(&mut self) -> Parts<'_> {
        let mut parts = self.0.parts();
        parts.regions[1] = &mut std::mem::take(&mut parts.regions[1])[..32];
        parts
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, note: u8) -> Option<u32> {
        self.0.load(clock, address, width, note)
    }
    fn store(&mut self, clock: &mut Clock<'_>, address: u32, width: u32, value: u32) -> Option<()> {
        self.0.store(clock, address, width, value)
    }
    fn call(&mut self, _: &mut Clock<'_>, _: u32, _: u32) -> u32 {
        unreachable!("it receives everything")
    }
    fn receives(&mut self) -> Receives {
        Receives::Later
    }
    fn receive(&mut self, bursts: &[[u8; 32]]) {
        self.0.receive(bursts);
    }
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn a_region_can_be_as_small_as_a_burst() {
    let mut small = layout();
    small.regions[1].size = 32;
    let mut compiler = Compiler::new(small).unwrap();
    compiler.set_patience(Patience::NONE);
    let mut machine = Small(Board::new(&mut Random(1)));
    let burst: [u8; 32] = std::array::from_fn(|i| 0xff - i as u8);
    machine.0.scratch[..32].copy_from_slice(&burst);
    // Every address leads to the only burst there is.
    machine.0.registers[1] = SCRATCH + 96;
    compiler.run(&mut machine, 0x100, 0, 1, |_, builder| {
        builder.prefetch(7, builder.get(1), 0);
        builder.exit(Sym::Imm(0x100), 1, None);
    });
    assert_eq!(machine.0.waited, 1);
    assert_eq!(
        machine.0.seen[0].3,
        u32::from_le_bytes([0xff, 0xfe, 0xfd, 0xfc])
    );
}
