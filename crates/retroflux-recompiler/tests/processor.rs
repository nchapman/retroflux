//! A whole small processor on the public interface, with what makes real ones
//! hard: short instructions, branch slots, exceptions, interrupts, a mode,
//! devices, and programs that overwrite themselves.

use retroflux_recompiler::testing::{Lockstep, Mismatch, Random, Subject, shrink};
use retroflux_recompiler::*;

const RAM: u32 = 0x1000;
// Reads here give another number each time, and odd words are refused.
const DEVICE: u32 = 0x8000;
// The address of an instruction that raised an exception goes to this register.
const FAILED_AT: usize = 6;
const LINK: usize = 7;
const PROGRAM: usize = 96;

/// `op:4 d:3 s:3 n:6`
#[derive(Clone, Copy)]
struct Op {
    code: u16,
    d: usize,
    s: usize,
    n: u32,
}

impl Op {
    fn decode(word: u16) -> Self {
        Self {
            code: word >> 12,
            d: usize::from(word >> 9 & 7),
            s: usize::from(word >> 6 & 7),
            n: u32::from(word & 63),
        }
    }

    // Back or ahead by up to 32 instructions, within the program.
    fn target(self, pc: u32) -> u32 {
        let distance = (self.n as i32 - 32) * 2;
        pc.wrapping_add_signed(distance) & 0xfe
    }

    // Mostly in step with the address, so that few accesses fail.
    fn offset(self) -> u32 {
        self.n * 4 % 132
    }

    fn cost(self) -> u32 {
        match self.code {
            4 => 3,
            // Finishes along with the one before. Not for branches, or a loop
            // could take no time at all.
            2 | 6 | 8 | 9 => 0,
            _ => 1,
        }
    }
}

// What instructions compute, for both ways.
fn compute<W: Int>(op: Op, d: W, s: W, mode: u32) -> Option<W> {
    let n = W::constant(op.n);
    Some(match op.code {
        0 => s.wrapping_add(n),
        // The mode decides what this one does.
        1 if mode == 0 => d.wrapping_add(s),
        1 => d.wrapping_sub(s),
        2 => (d ^ s).shl(n),
        3 => d.sar(n) | s,
        4 => d.multiply(s, true).1,
        5 => W::from_flag(d.less_unsigned(s)),
        _ => return None,
    })
}

struct Toy {
    regs: [u32; 8],
    ram: Vec<u8>,
    map: CodeMap,
    timer: Random,
    interrupt: u64,
    interrupts: Vec<(u64, At)>,
    wrong_skip: bool,
    reads: u32,
    written: Vec<(u64, u32, u32)>,
}

impl Toy {
    fn new(program: &[u16], seed: u64) -> Self {
        let mut r = Random::new(seed);
        let mut ram = vec![0; RAM as usize];
        for (bytes, word) in ram.as_chunks_mut::<2>().0.iter_mut().zip(program) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        Self {
            // Mostly addresses, or few accesses would hit anything.
            regs: std::array::from_fn(|i| match i % 4 {
                0 => r.value(),
                1 => DEVICE + r.below(64),
                // Within the program.
                2 => r.below(48) * 4,
                _ => r.below(RAM / 4) * 4,
            }),
            ram,
            map: CodeMap::new(RAM as usize),
            timer: Random::new(!seed),
            interrupt: u64::from(r.below(128)) + 1,
            interrupts: Vec::new(),
            wrong_skip: false,
            reads: 0,
            written: Vec::new(),
        }
    }

    fn op(&self, pc: u32) -> Op {
        // Beyond the end is nothing but zeros.
        let word = self
            .ram
            .get(pc as usize..)
            .and_then(|ram| ram.first_chunk());
        Op::decode(u16::from_le_bytes(word.copied().unwrap_or_default()))
    }

    fn read(&mut self, now: u64, address: u32) -> Option<u32> {
        if address & 3 != 0 {
            None
        } else if address < RAM {
            let at = address as usize;
            Some(u32::from_le_bytes(self.ram[at..at + 4].try_into().unwrap()))
        } else if address & 4 != 0 {
            None
        } else {
            self.reads += 1;
            Some(now as u32 ^ self.reads << 16)
        }
    }

    fn write(&mut self, now: u64, address: u32, value: u32) -> Option<()> {
        if address & 3 != 0 {
            return None;
        } else if address < RAM {
            self.ram[address as usize..][..4].copy_from_slice(&value.to_le_bytes());
            self.map.wrote(address);
        } else if address & 4 != 0 {
            return None;
        } else {
            self.written.push((now, address, value));
        }
        Some(())
    }

    // Everything but branches. `None` raises an exception.
    fn execute(&mut self, op: Op, mode: &mut u32, now: u64) -> Option<()> {
        let (d, s) = (self.regs[op.d], self.regs[op.s]);
        if let Some(value) = compute(op, d, s, *mode) {
            self.regs[op.d] = value;
            return Some(());
        }
        let address = s.wrapping_add(op.offset());
        match op.code {
            // Changes a register after an access that can fail.
            6 => {
                let value = self.read(now, address)?;
                self.regs[op.s] = address;
                self.regs[op.d] = value;
            }
            7 => {
                self.write(now, address, d)?;
                self.regs[op.s] = address;
            }
            8 => *mode ^= 1,
            // For the interpreter alone.
            9 => self.regs[op.d] = d.rotate_left(op.n) ^ now as u32,
            // Raises an exception if a sum overflows.
            10 => {
                self.regs[op.d] = (d as i32).checked_add(s as i32)? as u32;
            }
            _ => {}
        }
        Some(())
    }
}

impl Machine for Toy {
    fn parts(&mut self) -> Parts<'_> {
        Parts {
            registers: &mut self.regs,
            regions: [&mut self.ram, &mut []],
            code_map: &mut self.map,
        }
    }
    fn load(&mut self, clock: &mut Clock<'_>, address: u32, _: u32, _: u8) -> Option<u32> {
        self.read(clock.now(), address)
    }
    fn store(&mut self, clock: &mut Clock<'_>, address: u32, _: u32, value: u32) -> Option<()> {
        self.write(clock.now(), address, value)
    }
    fn call(&mut self, clock: &mut Clock<'_>, _: u32, taken: u32) -> u32 {
        if taken != 0 {
            // A taken branch to itself costs two. Leave this turn to the block.
            let skip = clock.remaining().saturating_sub(2) & !1;
            let mistake = self.wrong_skip && !self.interrupts.is_empty();
            clock.charge(skip as i32 + i32::from(mistake));
        }
        0
    }
}

impl Guest for Toy {
    fn source(&self, pc: u32) -> Source {
        // The slot of the last instruction can be outside.
        if pc < RAM {
            Source::Ram(pc)
        } else {
            Source::Unknown
        }
    }

    fn translate<'b>(&mut self, b: &'b Builder, here: &Here<'b>) -> Step<'b> {
        let op = self.op(here.pc);
        let step = |flow| Step {
            size: 2,
            cost: op.cost(),
            flow,
        };
        let mode = b.context();
        let (d, s) = (b.get(op.d), b.get(op.s));
        if let Some(value) = compute(op, d, s, mode) {
            b.set(op.d, value);
            return step(Flow::Next);
        }
        let address = s.wrapping_add(Sym::Imm(op.offset()));
        let access = || Access {
            width: Width::Word,
            region: Some(0),
            extra: None,
            clock: here.clock,
            note: 0,
            retry: Some(here.retry(false)),
        };
        match op.code {
            6 => {
                let value = b.load(address, false, access());
                b.set(op.s, address);
                b.set(op.d, value);
            }
            7 => {
                b.store(address, d, access());
                b.set(op.s, address);
            }
            8 => b.set_context(mode ^ 1),
            9 => return step(Flow::Interpret),
            10 => {
                let sum = d.wrapping_add(s);
                here.interpret_if(((d ^ sum) & (s ^ sum)).less_signed(Sym::Imm(0)));
                b.set(op.d, sum);
            }
            11 | 12 => {
                if op.code == 12 && op.target(here.pc) == here.pc && !here.in_slot {
                    b.call(0, d, here.clock);
                }
                return step(Flow::Branch {
                    taken: !d.is_zero(),
                    target: op.target(here.pc),
                    more: 1,
                    slot: op.code == 11,
                });
            }
            13 => {
                b.set(LINK, Sym::Imm(here.pc + 4));
                return step(Flow::Jump {
                    target: s & Sym::Imm(0xfe),
                    slot: true,
                });
            }
            14 => return step(Flow::End),
            _ => {}
        }
        step(Flow::Next)
    }
}

#[derive(PartialEq)]
struct Memory(Vec<u8>);

// Without its zeros, which makes it readable.
impl std::fmt::Debug for Memory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bytes = self.0.iter().enumerate();
        f.debug_map()
            .entries(bytes.filter(|(_, byte)| **byte != 0))
            .finish()
    }
}

impl Subject for Toy {
    type State = ([u32; 8], Memory, u32, Vec<(u64, u32, u32)>, Vec<(u64, At)>);

    fn events(&mut self, mut at: At, now: u64, deadline: u64) -> (At, u64) {
        if now >= self.interrupt {
            self.interrupts.push((now, at));
            self.regs[LINK] = at.pc;
            at.pc = self.timer.below(PROGRAM as u32) * 2;
            at.context ^= 1;
            self.interrupt = now + 1 + u64::from(self.timer.below(128));
        }
        (at, deadline.min(self.interrupt))
    }

    fn interpret(&mut self, at: At, now: u64) -> (At, u64) {
        let At { pc, context } = at;
        if pc >= RAM {
            return (At { pc: 0, context }, now + 1);
        }
        let op = self.op(pc);
        let fail = |toy: &mut Self| {
            toy.regs[FAILED_AT] = pc;
            // Always to the same place would mean the same exception again.
            let pc = now as u32 * 2 % (PROGRAM as u32 * 2);
            let at = At { pc, context };
            (at, now + 5)
        };
        let mut mode = context;
        let mut now_ = now + u64::from(op.cost());
        let (before, d, s) = (self.regs, self.regs[op.d], self.regs[op.s]);
        let (target, slot) = match op.code {
            11 | 12 if d != 0 => (op.target(pc), op.code == 11),
            11 => (pc + 4, true),
            12 => (pc + 2, false),
            13 => {
                self.regs[LINK] = pc + 4;
                (s & 0xfe, true)
            }
            _ => {
                if self.execute(op, &mut mode, now).is_none() {
                    return fail(self);
                }
                (pc + 2, false)
            }
        };
        if slot {
            let op = self.op(pc + 2);
            // A branch in a slot does nothing here.
            if self.execute(op, &mut mode, now_).is_none() {
                self.regs = before;
                return fail(self);
            }
            now_ += u64::from(op.cost());
        }
        let taken = matches!(op.code, 11 | 12) && d != 0;
        let at = At {
            pc: target,
            context: mode,
        };
        (at, now_ + u64::from(taken))
    }

    fn record(&mut self, at: At, builder: &Builder) {
        record(self, builder, at, 12);
    }

    fn state(&mut self) -> Self::State {
        let ram = Memory(self.ram.clone());
        (
            self.regs,
            ram,
            self.reads,
            self.written.clone(),
            self.interrupts.clone(),
        )
    }
}

fn layout(exact: bool) -> Layout {
    Layout {
        slots: 8,
        lines: 0,
        burst: None,
        regions: vec![Region {
            mask: !(RAM - 1),
            value: 0,
            size: RAM,
            holds_code: true,
        }],
        shortest: 2,
        exact,
    }
}

fn random_program(r: &mut Random) -> Vec<u16> {
    // Some overwrite themselves all the time, and most never do.
    let stores = r.below(2) == 0;
    let mut program: Vec<u16> = (0..PROGRAM)
        .map(|_| match r.next() as u16 {
            word if word >> 12 == 7 && !stores => word & 0x0fff,
            word if word >> 12 == 15 && stores => word & 0x7fff,
            word => word,
        })
        .collect();
    // Goes round.
    program.extend([0xb000 | 1 << 9, 0, 0xd000]);
    program
}

fn try_program(lockstep: &mut Lockstep, program: &[u16], seed: u64) -> Result<(), Box<Mismatch>> {
    lockstep.run(|| Toy::new(program, seed), 0, 2000, seed)
}

// The same thousand programs each time, whatever else runs.
fn compare_programs(part: u64, exact: bool) -> Option<Stats> {
    let mut lockstep = Lockstep::new(layout(exact))?;
    for seed in part * 1000 + 1..=(part + 1) * 1000 {
        let program = random_program(&mut Random::new(seed));
        if try_program(&mut lockstep, &program, seed).is_err() {
            let least = shrink(program, &0, |program| {
                try_program(&mut lockstep, program, seed).is_err()
            });
            let mismatch = try_program(&mut lockstep, &least, seed).unwrap_err();
            let ops = least.iter().enumerate().filter(|(_, op)| **op != 0);
            let listing: Vec<_> = ops
                .map(|(i, op)| format!("{:x}: {op:04x}", i * 2))
                .collect();
            panic!("seed {seed}, exact {exact}: {listing:?}\n{mismatch}");
        }
    }
    Some(lockstep.compiler().stats())
}

fn check_coverage(stats: Option<Stats>, require_jit: bool) {
    let Some(stats) = stats else {
        assert!(
            !require_jit,
            "JIT unavailable: this host does not support or permit generated code"
        );
        return;
    };
    assert!(stats.runs > 0, "never entered generated code: {stats:?}");
    assert!(stats.blocks > 10_000, "{stats:?}");
    assert!(stats.discarded > 1000, "{stats:?}");
}

#[test]
#[ignore = "requires a host that supports and permits generated code"]
fn jit_preflight() {
    for exact in [false, true] {
        let stats = compare_programs(0, exact);
        println!("processor seeds 1..=1000, exact={exact}: {stats:?}");
        check_coverage(stats, true);
    }
}

#[test]
fn portable_tests_allow_an_unavailable_compiler() {
    check_coverage(None, false);
}

#[test]
#[should_panic(expected = "JIT unavailable")]
fn preflight_rejects_an_unavailable_compiler() {
    check_coverage(None, true);
}

#[test]
#[should_panic(expected = "never entered generated code")]
fn preflight_rejects_generated_but_unused_blocks() {
    let stats = Stats {
        blocks: 10_001,
        discarded: 1001,
        ..Stats::default()
    };
    check_coverage(Some(stats), true);
}

// Apart, so that they run at the same time. It matters under emulation.
macro_rules! random_programs {
    ($($name:ident: $part:literal, $exact:literal;)*) => {$(
        #[test]
        fn $name() {
            check_coverage(compare_programs($part, $exact), false);
        }
    )*};
}

random_programs! {
    random_programs_agree_0: 0, false;
    random_programs_agree_1: 1, false;
    random_programs_agree_2: 2, false;
    random_programs_agree_3: 3, false;
    random_programs_agree_with_exact_deadlines_0: 0, true;
    random_programs_agree_with_exact_deadlines_1: 1, true;
    random_programs_agree_with_exact_deadlines_2: 2, true;
    random_programs_agree_with_exact_deadlines_3: 3, true;
}

#[test]
fn skipping_an_extra_cycle_after_an_interrupt_is_caught() {
    for exact in [false, true] {
        let Some(mut lockstep) = Lockstep::new(layout(exact)) else {
            return;
        };
        // Every interrupt lands on another branch to itself (r1 is nonzero).
        let run = |lockstep: &mut Lockstep, wrong_skip| {
            lockstep.run(
                || {
                    let mut toy = Toy::new(&[0xc220; PROGRAM], 1);
                    toy.interrupt = 2;
                    toy.wrong_skip = wrong_skip;
                    toy
                },
                0,
                500,
                4,
            )
        };
        run(&mut lockstep, false).unwrap();
        let mismatch = run(&mut lockstep, true).unwrap_err();
        assert_eq!(mismatch.from.1, 2, "{mismatch}");
        assert_eq!(mismatch.from.0.context, 1);
    }
}
