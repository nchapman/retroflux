//! One forward pass from operations to instructions, for every host.
//!
//! Every value lives in one register from its definition to its last use, or
//! on the stack if they run out. The rare way through an operation (a missed
//! region, an exit) goes after the block, so that the usual way falls through.

use crate::compiler::{Branch, LAST_CLOCK, Out, Way, describe};
use crate::direct::unwanted;
use crate::host::Asm;
use crate::ir::{Access, Arg, At, Bin, Block, Cond, Leave, Line, Next, Op, Retry};
use crate::memory::Refused;
use crate::miss::{self, Kept, Misses};
use crate::{Burst, FloatMode, FloatOp, Layout, Region, Width};
use std::ops::Range;

/// A host register, numbered as the host does. Those for floating point
/// follow from 32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct R(pub u8);

impl R {
    pub(crate) fn is_float(self) -> bool {
        self.0 >= 32
    }
}

/// Where an instruction finds a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operand {
    Reg(R),
    Imm(u32),
}

/// Where an exit finds a value.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Place {
    Known(u32),
    Held(R),
    /// Index of a word on the stack.
    Spilled(u32),
}

/// A branch to bind later.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Label(pub u32);

/// Where the instructions of a block are, in whatever unit labels are. They can
/// go on in another place once.
pub(crate) struct Origin {
    start: u32,
    // How many came before that, and how far away the rest are.
    moved: Option<(u32, u32)>,
}

impl Origin {
    pub(crate) fn new(start: u32) -> Self {
        Self { start, moved: None }
    }

    /// Where the next instruction is, after so many.
    pub(crate) fn at(&self, len: u32) -> u32 {
        self.start + len + self.moved.map_or(0, |(_, by)| by)
    }

    pub(crate) fn go_to(&mut self, place: u32, len: u32) {
        debug_assert!(self.moved.is_none() && place >= self.at(len), "once, ahead");
        self.moved = Some((len, place - self.at(len)));
    }

    /// How much further a label from before the move is from here.
    pub(crate) fn gap(&self, label: Label) -> u32 {
        // A label is at its branch or at the end of it.
        self.moved
            .map_or(0, |(before, by)| if label.0 <= before { by } else { 0 })
    }
}

/// What generated code calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Function {
    Load,
    Store,
    Call,
    /// Returns an address in generated code.
    Miss,
    Divide {
        signed: bool,
    },
    MulAdd {
        flush: bool,
    },
}

/// The instructions of one host. Positions are in bytes from the start of the
/// code memory. An instruction can write a register that it also reads.
///
/// Operations may use [`Self::SCRATCH`] freely, except where noted. Nothing
/// but `compare`, `spend` and what follows them depends on flags.
///
/// Those that copy, load or store whole words take both kinds of register, and
/// `float` takes the kind that the operation says. The others are for general
/// ones.
pub(crate) trait Assembler: Sized {
    /// Free between operations. The first takes the result of a call, and the
    /// others its arguments after the runtime.
    const SCRATCH: [R; 4];
    /// Values live here. Calls destroy these.
    const VOLATILE: &'static [R];
    /// Values live here too. Calls keep these.
    const PRESERVED: &'static [R];
    /// For floating point. Calls destroy these. At least eight, for one
    /// operation can read as many.
    const FLOATS: &'static [R];
    /// Whether there are [`Self::stay`] and what goes with it.
    const NEAR: bool = false;
    /// Words on the stack.
    const STACK: u32;
    /// Whether [`Self::bin`] can divide. Otherwise [`Function::Divide`] does.
    const DIVIDES: bool;
    /// Whether conditional branches reach all of the code memory.
    const REACHES_ALL: bool = true;
    /// Whether [`Self::float`] can round `a * b + c` to the nearest. Always the
    /// same answer.
    fn fuses() -> bool;
    /// Whether there is [`Self::transform`].
    const TRANSFORMS: bool;

    /// Writes to `buffer`, which is empty, and gives it back in the end.
    fn new(origin: u32, buffer: Vec<u8>) -> Self;
    /// Told before the code of a block, but not before that of [`ways`].
    fn prepare(&mut self, _layout: &Layout) {}
    fn here(&self) -> u32;
    /// Place what follows there, further ahead. Only once.
    fn go_to(&mut self, place: u32);
    fn finish(self) -> Vec<u8>;

    /// The way in and out of generated code. Returns where to leave, and where
    /// if the runtime knows already for what address and site.
    fn trampoline(&mut self) -> (u32, u32);
    /// What to write at which position to make a site jump to `to`.
    fn link(site: u32, to: u32, was: [u8; 4]) -> (u32, [u8; 4]);
    /// Whether a conditional branch at `site` can do that.
    fn reaches(_site: u32, _to: u32) -> bool {
        true
    }
    /// Where the branch is that has just been written.
    fn site(&self, label: Label) -> u32;

    fn set(&mut self, d: R, n: u32);
    fn copy(&mut self, d: R, from: R);
    fn read_stack(&mut self, d: R, word: u32);
    fn write_stack(&mut self, word: u32, from: R);
    /// Guest registers.
    fn read_slot(&mut self, d: R, slot: u16);
    fn write_slot(&mut self, slot: u16, value: Operand);
    /// Can use the second and third scratch register.
    fn write_slots(&mut self, writes: &[(u8, Place)]) {
        for &(slot, place) in writes {
            let value = match place {
                Place::Known(n) => Operand::Imm(n),
                Place::Held(r) => Operand::Reg(r),
                Place::Spilled(word) => {
                    self.read_stack(Self::SCRATCH[1], word);
                    Operand::Reg(Self::SCRATCH[1])
                }
            };
            self.write_slot(slot.into(), value);
        }
    }

    fn bin(&mut self, bin: Bin, d: R, a: Operand, b: Operand);
    /// 1 or 0.
    fn test(&mut self, cond: Cond, d: R, a: Operand, b: Operand);
    fn select(&mut self, cond: Cond, d: R, compare: [Operand; 2], choose: [Operand; 2]);
    fn branch_if(&mut self, cond: Cond, a: Operand, b: Operand) -> Label;
    /// Copy the low bytes and fill the rest.
    fn extend(&mut self, d: R, from: R, width: Width, signed: bool);

    /// Expects the host to be in this mode.
    fn float(&mut self, op: FloatOp, mode: FloatMode, d: R, args: &[Operand]);
    /// The sum of products in double precision. Needs the mode too.
    fn dot(&mut self, d: R, terms: &[[Operand; 2]]);
    /// As [`crate::Builder::transform`], with the same slots. Needs the mode.
    fn transform(&mut self, _slots: [u8; 3]) {
        unreachable!("the builder asks first")
    }
    /// Branch if the host is not in a mode, by [`FloatMode::number`].
    fn expect_mode(&mut self, number: u32) -> Label;
    fn enter_mode(&mut self, number: u32);

    /// Branch if `address` is outside the region or has any of the bits `low`.
    /// Otherwise leave the offset within it in the second scratch register.
    /// The region comes with its number.
    fn enter_region(
        &mut self,
        region: (usize, &Region),
        address: R,
        width: Width,
        low: u32,
    ) -> Label;
    /// Branch if the offset in the second scratch register is close to code.
    /// Keeps the first, second and fourth.
    fn avoid_code(&mut self) -> Label;
    /// Have the host fetch the line at the offset in the second scratch
    /// register, if it can.
    fn prefetch(&mut self, _region: usize) {}
    /// Keep a [`Burst`] from the second region. Branch if it is not one or if
    /// none may wait. The first of these is where to go if they are to be
    /// copied.
    fn keep(&mut self, _burst: &Burst, _address: R, _size: u32) -> Option<[Label; 4]> {
        None
    }
    /// Copy one from the second region to the first instead. Branch if it is not
    /// there or could overwrite code.
    fn copy_burst(&mut self, _address: R, _regions: &[Region]) -> [Label; 2] {
        unreachable!("see `keep`")
    }
    /// At the offset in the second scratch register.
    fn load(&mut self, d: R, region: usize, width: Width, signed: bool);
    /// As `load`.
    fn store(&mut self, value: Operand, region: usize, width: Width);

    /// Have the host address of what is `before` bytes before the offset in the
    /// second scratch register in `base`, for accesses to the [`NEAR`] bytes
    /// from there. Zero if they can leave the region or, with `code`, be close
    /// to code.
    fn stay(&mut self, _base: R, _region: (usize, &Region), _before: u32, _code: bool) {
        unreachable!("see `NEAR`")
    }
    /// Whether that saves more than it costs, with so many loads and stores
    /// after the first access.
    fn stay_pays(_loads: u32, _stores: u32, _code: bool) -> bool {
        true
    }
    /// Branch if `base` is zero.
    fn strays(&mut self, _base: R) -> Label {
        unreachable!("see `NEAR`")
    }
    /// So many bytes from what `stay` left.
    fn load_near(&mut self, _d: R, _from: (R, u32), _width: Width, _signed: bool) {
        unreachable!("see `NEAR`")
    }
    /// As `load_near`.
    fn store_near(&mut self, _value: Operand, _to: (R, u32), _width: Width) {
        unreachable!("see `NEAR`")
    }

    /// Keeps the clock where a [`crate::Clock`] finds it. [`Function::Store`]
    /// answers as [`CodeMap::changed`] does.
    fn call(&mut self, function: Function);

    fn bind(&mut self, label: Label);
    fn jump(&mut self, to: u32);
    /// To the host address in the first scratch register.
    fn jump_to_result(&mut self);
    /// Take from the budget. Branch if that ends it. Keeps every register.
    fn spend(&mut self, cycles: u32) -> Label;
    /// Take from the budget, or give back. Keeps every register.
    fn charge(&mut self, cycles: i32);
    /// Branch if less than this is left of the budget.
    fn expect_time(&mut self, cycles: u32) -> Label;
    /// Jump to the block for the guest address in the first scratch register
    /// and a context. Branch if it is not in the table, and keep that register.
    /// `shift` drops the bits that are the same in every address.
    fn jump_to_target(&mut self, context: u32, shift: u32) -> Label;
}

const VOLATILE: &[R] = Asm::VOLATILE;
const PRESERVED: &[R] = Asm::PRESERVED;
const FLOATS: &[R] = Asm::FLOATS;
const RESULT: R = Asm::SCRATCH[0];
const ARGS: [R; 3] = [Asm::SCRATCH[1], Asm::SCRATCH[2], Asm::SCRATCH[3]];
// The stack holds volatile registers during calls, and all of them during a
// miss, then spilled values.
const LOST: usize = VOLATILE.len() + FLOATS.len();
const SPILLS: u32 = (LOST + PRESERVED.len()) as u32;

/// Every branch within a block reaches this far, in bytes. ARM64 has the
/// shortest.
pub(crate) const LONGEST: u32 = 1 << 20;

/// The end of a block that can go to another, if there is time left and we know
/// where it is.
struct End {
    // If not.
    at: [Option<Label>; 2],
    site: Option<u32>,
    target: Place,
    to: At,
}

/// The end of a block that goes one of two ways. They take the time of the
/// longer one before they part, and the other gives some back.
struct Fork {
    // If there is not enough.
    late: Label,
    cond: Cond,
    compare: [Operand; 2],
    // Where the first way parts from the second, if it has anything to do.
    parts: Option<Label>,
    // The first is for when the condition holds.
    sides: [Side; 2],
}

struct Side {
    to: At,
    writes: Range<usize>,
    refund: u32,
    // Where it branches to the next block.
    site: u32,
}

struct Exit {
    at: Label,
    leave: u32,
    target: Place,
    // Where these are in the list of all exits.
    writes: Range<usize>,
}

/// How far apart accesses can be that share a check, in bytes.
pub(crate) const NEAR: u32 = 256;

/// Accesses that differ only in a constant that they add to the same value. The
/// first to hit its region finds out about all of them.
struct Group {
    // The operation whose result they add to.
    root: u32,
    region: u8,
    // Of the lowest and the one after the highest, from the first.
    low: i32,
    high: i32,
    // What the first adds, and how much of it has to be aligned.
    first: u32,
    aligned: u32,
    stores: bool,
    last: u32,
    // Loads and stores after the first.
    others: [u32; 2],
}

/// The group of an access, and what it adds.
#[derive(Clone, Copy)]
struct Member {
    group: u32,
    adds: u32,
}

struct Miss {
    at: [Option<Label>; 2],
    back: u32,
    access: Access,
    address: Place,
    kind: MissKind,
    // Where to go if the core has to do it, and what to write back.
    retry: Option<(Retry, Range<usize>)>,
    // What the code after `back` expects, by number.
    mode: Option<u32>,
    // Whether any register for floating point is in use.
    floats: bool,
    // Whether the block tried a region first.
    tried: bool,
    // Whether it relied on another access for that.
    near: bool,
    // Registers of groups after `back`, which this can destroy.
    bases: Set,
    // If this is likely, volatile registers that a call must not lose.
    live: Option<Set>,
}

/// Code that every block shares.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ways {
    leave: u32,
    /// The same, if the runtime knows already for what address and site.
    pub left: u32,
    // For an access that missed, without and with floating point.
    miss: [u32; 2],
}

pub(crate) fn ways(a: &mut Asm) -> Ways {
    let (leave, left) = a.trampoline();
    let miss = [false, true].map(|floats| {
        let at = a.here();
        let kept = |a: &mut Asm, each: fn(&mut Asm, u32, R)| {
            for n in 0..SPILLS {
                let r = keeps(n as usize);
                if floats || !r.is_float() {
                    each(a, n, r);
                }
            }
        };
        kept(a, |a, n, r| a.write_stack(n, r));
        a.copy(ARGS[0], RESULT);
        a.call(Function::Miss);
        kept(a, |a, n, r| a.read_stack(r, n));
        a.jump_to_result();
        at
    });
    Ways { leave, left, miss }
}

/// Something for the machine to do that is not the usual way.
struct Aside {
    at: Label,
    back: u32,
    id: u32,
    clock: u32,
    address: Place,
    // What the code after `back` expects, by number.
    mode: Option<u32>,
    // Volatile registers that a call must not lose.
    live: Set,
}

/// Leaves the usual way to change how the host computes.
struct Switch {
    at: Label,
    back: u32,
    mode: u32,
}

/// A line that the guest's instruction cache did not hold.
struct Absent {
    at: Label,
    back: u32,
    slot: u16,
    holds: u32,
    cycles: u8,
}

/// Which registers an operation needs a value in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    General,
    Float,
    Any,
}

/// Small numbers, such as those of registers. Collecting them for every
/// operation must not allocate.
#[derive(Clone, Copy, Default)]
struct Set(u64);

impl Set {
    fn insert(&mut self, n: usize) {
        self.0 |= 1 << n;
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn contains(self, n: usize) -> bool {
        self.0 & 1 << n != 0
    }

    fn iter(self) -> impl Iterator<Item = usize> {
        let mut rest = self.0;
        std::iter::from_fn(move || {
            let n = rest.trailing_zeros();
            rest &= rest.checked_sub(1)?;
            Some(n as usize)
        })
    }
}

// The host as Rust expects it. A short access may leave another mode, which does
// no harm because no mode of the guest has this number: the next operation that
// needs one sets it.
const USUAL: u32 = 0;

/// A register that calls destroy, and the word on the stack that keeps it.
fn volatile(n: usize) -> R {
    VOLATILE
        .get(n)
        .copied()
        .unwrap_or_else(|| FLOATS[n - VOLATILE.len()])
}

/// The register that a word on the stack keeps during a miss.
fn keeps(n: usize) -> R {
    PRESERVED
        .get(n.wrapping_sub(LOST))
        .copied()
        .unwrap_or_else(|| volatile(n))
}

/// The other way round, by the register's number.
const WORDS: [u8; 64] = {
    let mut words = [0; 64];
    let mut n = 0;
    while n < SPILLS as usize {
        let r = if n < VOLATILE.len() {
            VOLATILE[n]
        } else if n < LOST {
            FLOATS[n - VOLATILE.len()]
        } else {
            PRESERVED[n - LOST]
        };
        words[r.0 as usize] = n as u8;
        n += 1;
    }
    words
};

fn word(r: R) -> u32 {
    WORDS[usize::from(r.0)].into()
}

/// Where a miss finds what is in `place` now.
fn kept(place: Place) -> Kept {
    match place {
        Place::Known(n) => Kept::Known(n),
        Place::Held(r) => Kept::Word(word(r)),
        Place::Spilled(n) => Kept::Word(n),
    }
}

enum MissKind {
    Load { d: R, signed: bool },
    Store { value: Place },
}

/// The result of an operation.
#[derive(Clone, Copy, Default)]
struct Value {
    // Index of the last operation to read it, or 0 for none.
    last: u32,
    // Better kept where calls preserve it, because one interrupts it.
    crosses: bool,
    // Starts in a register for floating point.
    float: bool,
    held: Option<R>,
    spilled: Option<u32>,
}

/// Memory to use again for the next block.
#[derive(Default)]
pub(crate) struct Buffers {
    /// The code of the block.
    pub code: Vec<u8>,
    /// How much of it is the usual way through. The rest goes elsewhere.
    pub usual: usize,
    /// Every way out of it.
    pub sites: Vec<Way>,
    values: Vec<Value>,
    // How many calls there are before each operation.
    calls: Vec<u32>,
    free_spills: Vec<u32>,
    exits: Vec<Exit>,
    ends: Vec<End>,
    writes: Vec<(u8, Place)>,
    misses: Vec<Miss>,
    asides: Vec<Aside>,
    switches: Vec<Switch>,
    absent: Vec<Absent>,
    groups: Vec<Group>,
    // By operation. Empty without any groups.
    members: Vec<Option<Member>>,
    // What each operation adds to which other.
    sums: Vec<(u32, u32)>,
}

impl Buffers {
    fn clear(&mut self) {
        self.code.clear();
        self.sites.clear();
        self.values.clear();
        self.calls.clear();
        self.free_spills.clear();
        self.exits.clear();
        self.ends.clear();
        self.writes.clear();
        self.misses.clear();
        self.asides.clear();
        self.switches.clear();
        self.absent.clear();
        self.groups.clear();
        self.members.clear();
        self.sums.clear();
    }
}

struct Emit<'a> {
    a: Asm,
    block: &'a Block,
    missed: &'a [bool],
    layout: &'a Layout,
    b: &'a mut Buffers,
    owner: [Option<u32>; 64],
    spills: u32,
    // The mode that the host is in, by number, if we know.
    mode: Option<u32>,
    first_site: u32,
    ways: Ways,
    table: &'a mut Misses,
    // Those of the block in the table, once something needs them.
    sources: Option<(u32, u32)>,
    // Slots that both ways out of the end were written before they part, by bit.
    shared: u128,
    fork: Option<Fork>,
}

/// `at` is where the guest has the block, and `origin` where to place it.
/// What is rarely needed goes to `aside`, to keep the rest together.
#[allow(clippy::too_many_arguments, reason = "each comes from somewhere else")]
pub(crate) fn block(
    at: At,
    block: &Block,
    missed: &[bool],
    layout: &Layout,
    first_site: u32,
    [origin, aside]: [u32; 2],
    ways: Ways,
    table: &mut Misses,
    buffers: &mut Buffers,
) -> Result<(), Refused> {
    buffers.clear();
    lifetimes(block, layout, buffers);
    floats(block, &mut buffers.values);
    if Asm::NEAR {
        find_groups(block, missed, layout, buffers);
    }
    let mut a = Asm::new(origin, std::mem::take(&mut buffers.code));
    a.prepare(layout);
    let mut e = Emit {
        a,
        block,
        missed,
        layout,
        b: buffers,
        owner: [None; 64],
        spills: 0,
        mode: None,
        first_site,
        ways,
        table,
        sources: None,
        shared: 0,
        fork: None,
    };
    let late = layout.exact.then(|| e.a.expect_time(block.longest()));
    for i in 0..block.ops.len() as u32 {
        e.op(i).ok_or(Refused::TooLarge)?;
    }
    let writes = std::mem::take(&mut e.b.writes);
    let exits = std::mem::take(&mut e.b.exits);
    // Leaving for another block is as usual as going on.
    let runs = |exit: &&Exit| block.leaves[exit.leave as usize].next == Next::Run;
    for exit in exits.iter().filter(runs) {
        e.a.bind(exit.at);
        e.exit(exit.leave, exit.target, &writes[exit.writes.clone()]);
    }
    let mut fork = e.fork.take();
    if let Some(fork) = &mut fork
        && let Some(parts) = fork.parts
    {
        e.a.bind(parts);
        e.side(&mut fork.sides[0], &writes);
    }
    let usual = e.a.here() - origin;
    if usual > aside - origin {
        return Err(Refused::Full);
    }
    e.a.go_to(aside);
    for exit in exits.iter().filter(|exit| !runs(exit)) {
        e.a.bind(exit.at);
        e.exit(exit.leave, exit.target, &writes[exit.writes.clone()]);
    }
    let ends = std::mem::take(&mut e.b.ends);
    for end in &ends {
        e.end(end);
    }
    e.b.ends = ends;
    if let Some(fork) = &fork {
        e.out_of_time(fork, &writes);
    }
    if let Some(late) = late {
        e.a.bind(late);
        let way = Way {
            branch: None,
            to: at,
            next: Next::Finish,
        };
        e.leave(Place::Known(at.pc), way);
    }
    let mut misses = std::mem::take(&mut e.b.misses);
    for miss in &mut misses {
        e.miss(miss, &writes);
    }
    (e.b.writes, e.b.exits, e.b.misses) = (writes, exits, misses);
    let asides = std::mem::take(&mut e.b.asides);
    for aside in &asides {
        e.aside(aside);
    }
    e.b.asides = asides;
    let switches = std::mem::take(&mut e.b.switches);
    for switch in &switches {
        e.a.bind(switch.at);
        e.a.enter_mode(switch.mode);
        e.a.jump(switch.back);
    }
    e.b.switches = switches;
    let absent = std::mem::take(&mut e.b.absent);
    for line in &absent {
        e.a.bind(line.at);
        e.a.write_slot(line.slot, Operand::Imm(line.holds));
        e.a.charge(line.cycles.into());
        e.a.jump(line.back);
    }
    e.b.absent = absent;
    let mut code = e.a.finish();
    // Until they are linked, those lead to the runtime.
    for branch in e.b.sites.iter().filter_map(|way| way.branch) {
        let at = (branch.site - origin) as usize;
        let was = *code[at..].first_chunk().expect("a branch");
        let (at, bytes) = Asm::link(branch.site, branch.home, was);
        code[(at - origin) as usize..][..bytes.len()].copy_from_slice(&bytes);
    }
    (e.b.code, e.b.usual) = (code, usual as usize);
    Ok(())
}

fn lifetimes(block: &Block, layout: &Layout, buffers: &mut Buffers) {
    let count = block.ops.len();
    let Buffers { values, calls, .. } = buffers;
    values.resize(count, Value::default());
    for (i, op) in block.ops.iter().enumerate().rev() {
        if op.is_pure() && values[i].last == 0 {
            continue;
        }
        let mut read = |arg: Arg| {
            if let Arg::Val(id) = arg {
                let last = &mut values[id as usize].last;
                *last = (*last).max(i as u32);
            }
        };
        op.args().into_iter().flatten().for_each(&mut read);
        if let Some(leave) = op.leave() {
            let leave = &block.leaves[leave as usize];
            read(leave.target);
            block
                .writes(leave)
                .iter()
                .for_each(|&(_, value)| read(value));
        }
        if let Op::Dot(_, terms) = op {
            block.dots[*terms as usize]
                .iter()
                .flatten()
                .for_each(|&arg| read(arg));
        }
    }
    calls.push(0);
    for (i, op) in block.ops.iter().enumerate() {
        calls.push(calls[i] + u32::from(calls_out(op, layout)));
    }
    for (i, value) in values.iter_mut().enumerate() {
        let last = value.last as usize;
        value.crosses = last > i && calls[last] > calls[i + 1];
    }
}

// Accesses that can share a check. The register for that is one more value,
// which follows those of the operations.
fn find_groups(block: &Block, missed: &[bool], layout: &Layout, buffers: &mut Buffers) {
    let Buffers {
        values,
        groups,
        members,
        sums,
        ..
    } = buffers;
    // Groups before this one are closed.
    let mut open = 0;
    for (i, op) in block.ops.iter().enumerate() {
        sums.push(match *op {
            Op::Bin(Bin::Add, Arg::Val(to), Arg::Imm(n)) => {
                let (root, adds) = sums[to as usize];
                (root, adds.wrapping_add(n))
            }
            _ => (i as u32, 0),
        });
        members.push(None);
        // Those lose the register.
        if calls_out(op, layout) || matches!(op, Op::Prefetch { .. }) {
            open = groups.len();
        }
        let (Op::Load(access, address, _) | Op::Store(access, address, _)) = op else {
            continue;
        };
        if missed[i] {
            open = groups.len();
            continue;
        }
        let (Some(region), &Arg::Val(address)) = (access.region, address) else {
            continue;
        };
        let small = |region: &Region| region.size < 2 * NEAR;
        // Then an access that hits is where the others think it is.
        let aligned = unwanted(access) + 1 == access.width.bytes();
        if !aligned || layout.regions.get(usize::from(region)).is_none_or(small) {
            continue;
        }
        let (root, adds) = sums[address as usize];
        let bytes = access.width.bytes();
        let stores = matches!(op, Op::Store(..));
        let near = groups[open..]
            .iter_mut()
            .zip(open as u32..)
            .find(|(group, _)| {
                let from = adds.wrapping_sub(group.first) as i32;
                let (low, high) = (
                    group.low.min(from),
                    group.high.max(from.saturating_add(bytes as i32)),
                );
                (group.root, group.region) == (root, region)
                    && from as u32 & (bytes - 1) == 0
                    && bytes <= group.aligned
                    && i64::from(high) - i64::from(low) <= NEAR.into()
            });
        let group = if let Some((group, number)) = near {
            let from = adds.wrapping_sub(group.first) as i32;
            group.low = group.low.min(from);
            group.high = group.high.max(from + bytes as i32);
            group.stores |= stores;
            group.last = i as u32;
            group.others[usize::from(stores)] += 1;
            number
        } else {
            groups.push(Group {
                root,
                region,
                low: 0,
                high: bytes as i32,
                first: adds,
                aligned: bytes,
                stores,
                last: i as u32,
                others: [0; 2],
            });
            groups.len() as u32 - 1
        };
        members[i] = Some(Member { group, adds });
    }
    values.extend(groups.iter().map(|group| {
        let [loads, stores] = group.others;
        let code = group.stores && layout.regions[usize::from(group.region)].holds_code;
        let shared = loads + stores > 0 && Asm::stay_pays(loads, stores, code);
        Value {
            last: if shared { group.last } else { 0 },
            ..Value::default()
        }
    }));
}

fn fuses_in_rust(op: FloatOp, mode: FloatMode) -> bool {
    op == FloatOp::MulAdd && !mode.toward_zero && !Asm::fuses()
}

// Results that are numbers, and whole words on their way to become operands.
fn floats(block: &Block, values: &mut [Value]) {
    let want = |values: &mut [Value], arg: Arg| {
        if let Arg::Val(id) = arg {
            values[id as usize].float |= match block.ops[id as usize] {
                Op::Get(_) => true,
                Op::Load(access, ..) => access.width == Width::Word,
                _ => false,
            };
        }
    };
    for (i, op) in block.ops.iter().enumerate() {
        match op {
            Op::Float(op, _, args) => {
                values[i].float = op.makes_float();
                if op.takes_float() {
                    for &arg in &args[..op.operands()] {
                        want(values, arg);
                    }
                }
            }
            Op::Dot(_, terms) => {
                values[i].float = true;
                for &arg in block.dots[*terms as usize].iter().flatten() {
                    want(values, arg);
                }
            }
            _ => {}
        }
    }
}

// The region an access should hit, unless a known address says otherwise. Without
// one it goes to the machine at once.
fn expected(layout: &Layout, access: &Access, address: Arg) -> Option<(usize, Region)> {
    let index = usize::from(access.region?);
    let region = *layout.regions.get(index)?;
    match address {
        Arg::Imm(n) if !region.contains(n) => None,
        _ => Some((index, region)),
    }
}

fn calls_out(op: &Op, layout: &Layout) -> bool {
    match op {
        Op::Call { .. } => true,
        Op::Float(op, mode, _) => fuses_in_rust(*op, *mode),
        Op::Bin(Bin::DivSigned | Bin::DivUnsigned, ..) => !Asm::DIVIDES,
        Op::Load(access, address, _) | Op::Store(access, address, _) => {
            expected(layout, access, *address).is_none()
        }
        _ => false,
    }
}

impl Emit<'_> {
    // --- Registers ---

    fn alloc(&mut self, id: u32, pinned: Set) -> Option<R> {
        self.alloc_as(id, self.b.values[id as usize].float, pinned)
    }

    fn alloc_as(&mut self, id: u32, float: bool, pinned: Set) -> Option<R> {
        let (first, second): (&[R], &[R]) = if float {
            (FLOATS, &[])
        } else if self.b.values[id as usize].crosses {
            (PRESERVED, VOLATILE)
        } else {
            (VOLATILE, PRESERVED)
        };
        let free = first
            .iter()
            .chain(second)
            .copied()
            .find(|r| self.owner[usize::from(r.0)].is_none());
        let register = match free {
            Some(r) => r,
            None => self.evict(float, pinned)?,
        };
        self.owner[usize::from(register.0)] = Some(id);
        self.b.values[id as usize].held = Some(register);
        Some(register)
    }

    // Give up the register whose value lasts longest.
    fn evict(&mut self, float: bool, pinned: Set) -> Option<R> {
        let (register, id) = VOLATILE
            .iter()
            .chain(PRESERVED)
            .chain(FLOATS)
            .filter(|r| r.is_float() == float && !pinned.contains(r.0.into()))
            .filter_map(|&r| self.owner[usize::from(r.0)].map(|id| (r, id)))
            .max_by_key(|&(_, id)| self.b.values[id as usize].last)?;
        // Without that of a group, accesses check for themselves.
        if !self.is_base(id) && self.b.values[id as usize].spilled.is_none() {
            let word = self.b.free_spills.pop().or_else(|| {
                let word = SPILLS + self.spills;
                self.spills += 1;
                (word < Asm::STACK).then_some(word)
            })?;
            self.b.values[id as usize].spilled = Some(word);
            self.a.write_stack(word, register);
        }
        self.owner[usize::from(register.0)] = None;
        self.b.values[id as usize].held = None;
        Some(register)
    }

    fn read(&mut self, arg: Arg, pinned: &mut Set) -> Option<Operand> {
        self.read_as(arg, Kind::General, pinned)
    }

    // Bring an operand back from the stack if it went there, and move it to
    // the other kind of register if it has to be there.
    fn read_as(&mut self, arg: Arg, kind: Kind, pinned: &mut Set) -> Option<Operand> {
        let id = match arg {
            Arg::Imm(n) => return Some(Operand::Imm(n)),
            Arg::Val(id) => id,
        };
        let register = match self.b.values[id as usize].held {
            Some(from) if kind == Kind::Any || from.is_float() == (kind == Kind::Float) => from,
            Some(from) => {
                let register = self.alloc_as(id, kind == Kind::Float, *pinned)?;
                self.a.copy(register, from);
                self.owner[usize::from(from.0)] = None;
                register
            }
            None => {
                let word = self.b.values[id as usize].spilled?;
                let register = self.alloc_as(id, kind == Kind::Float, *pinned)?;
                self.a.read_stack(register, word);
                register
            }
        };
        pinned.insert(register.0.into());
        Some(Operand::Reg(register))
    }

    fn place(&self, arg: Arg) -> Option<Place> {
        Some(match arg {
            Arg::Imm(n) => Place::Known(n),
            Arg::Val(id) => match self.b.values[id as usize].held {
                Some(register) => Place::Held(register),
                None => Place::Spilled(self.b.values[id as usize].spilled?),
            },
        })
    }

    fn fetch(&mut self, d: R, place: Place) {
        match place {
            Place::Known(n) => self.a.set(d, n),
            Place::Held(register) => self.a.copy(d, register),
            Place::Spilled(word) => self.a.read_stack(d, word),
        }
    }

    // Free what operation `i` was the last to read.
    fn release(&mut self, i: u32) {
        let block = self.block;
        let op = block.ops[i as usize];
        for arg in op.args().into_iter().flatten() {
            self.release_arg(i, arg);
        }
        if let Op::Dot(_, terms) = op {
            for &arg in block.dots[terms as usize].iter().flatten() {
                self.release_arg(i, arg);
            }
        }
    }

    fn release_leave(&mut self, i: u32, leave: u32) {
        let block = self.block;
        let leave = &block.leaves[leave as usize];
        self.release_arg(i, leave.target);
        for &(_, value) in block.writes(leave) {
            self.release_arg(i, value);
        }
    }

    fn release_arg(&mut self, i: u32, arg: Arg) {
        if let Arg::Val(id) = arg
            && self.b.values[id as usize].last == i
        {
            if let Some(register) = self.b.values[id as usize].held.take() {
                self.owner[usize::from(register.0)] = None;
            }
            self.b
                .free_spills
                .extend(self.b.values[id as usize].spilled.take());
        }
    }

    fn has_floats(&self) -> bool {
        self.owner[32..].iter().any(Option::is_some)
    }

    // Volatile registers that a call at `i` must not lose, by their word on
    // the stack.
    fn live(&self, i: u32) -> Set {
        let lost = |r: &R| {
            self.owner[usize::from(r.0)]
                .is_some_and(|id| !self.is_base(id) && self.b.values[id as usize].last > i)
        };
        let mut live = Set::default();
        for n in (0..LOST).filter(|&n| lost(&volatile(n))) {
            live.insert(n);
        }
        live
    }

    // --- Groups ---

    // Whether this value is what `Assembler::stay` leaves.
    fn is_base(&self, id: u32) -> bool {
        id as usize >= self.block.ops.len()
    }

    fn base_of(&self, member: Member) -> u32 {
        self.block.ops.len() as u32 + member.group
    }

    // Where access `i` can go without a check, unless that register is zero.
    fn near(&self, i: u32) -> Option<(R, u32)> {
        let member = (*self.b.members.get(i as usize)?)?;
        let group = &self.b.groups[member.group as usize];
        let base = self.b.values[self.base_of(member) as usize].held?;
        let low = group.first.wrapping_add(group.low as u32);
        Some((base, member.adds.wrapping_sub(low)))
    }

    // Access `i` left its offset. Find out about the others if there are any,
    // and a register is free: nothing may move to the stack here, because a
    // miss does not come this way.
    fn stay(&mut self, i: u32, (index, region): (usize, &Region), pins: Set) {
        let Some(&Some(member)) = self.b.members.get(i as usize) else {
            return;
        };
        let id = self.base_of(member);
        if self.b.values[id as usize].last <= i {
            return;
        }
        let free = VOLATILE
            .iter()
            .chain(PRESERVED)
            .copied()
            .find(|r| self.owner[usize::from(r.0)].is_none() && !pins.contains(r.0.into()));
        let Some(base) = free else {
            return;
        };
        self.owner[usize::from(base.0)] = Some(id);
        self.b.values[id as usize].held = Some(base);
        let group = &self.b.groups[member.group as usize];
        let low = group.first.wrapping_add(group.low as u32);
        let code = group.stores && region.holds_code;
        self.a
            .stay(base, (index, region), member.adds.wrapping_sub(low), code);
    }

    // After the last access of a group.
    fn release_base(&mut self, i: u32) {
        if let Some(&Some(member)) = self.b.members.get(i as usize) {
            self.release_arg(i, Arg::Val(self.base_of(member)));
        }
    }

    // The registers that groups have.
    fn bases(&self) -> Set {
        let mut bases = Set::default();
        if !self.b.groups.is_empty() {
            for r in VOLATILE.iter().chain(PRESERVED) {
                if self.owner[usize::from(r.0)].is_some_and(|id| self.is_base(id)) {
                    bases.insert(r.0.into());
                }
            }
        }
        bases
    }

    // --- Operations ---

    fn op(&mut self, i: u32) -> Option<()> {
        let op = self.block.ops[i as usize];
        if op.is_pure() && self.b.values[i as usize].last == 0 {
            return Some(());
        }
        if let Op::Load(access, ..) | Op::Store(access, ..) = op
            && access.clock > LAST_CLOCK
        {
            return None;
        }
        let mut pins = Set::default();
        match op {
            Op::Get(slot) => {
                let d = self.alloc(i, Set::default())?;
                self.a.read_slot(d, slot.into());
            }
            Op::Put(slot, value) => {
                let value = self.read_as(value, Kind::Any, &mut pins)?;
                self.a.write_slot(slot.into(), value);
                self.release(i);
            }
            Op::Fetch(fetch) => self.fetch_line(fetch),
            Op::Bin(Bin::DivSigned | Bin::DivUnsigned, a, b) if !Asm::DIVIDES => {
                let signed = matches!(op, Op::Bin(Bin::DivSigned, ..));
                let args = [self.place(a)?, self.place(b)?];
                self.call(i, Function::Divide { signed }, &args)?;
                self.result(i, None)?;
            }
            Op::Bin(bin, a, b) => {
                let a = self.read(a, &mut pins)?;
                let b = self.read(b, &mut pins)?;
                self.release(i);
                let d = self.alloc(i, pins)?;
                self.a.bin(bin, d, a, b);
            }
            Op::Test(cond, a, b) => {
                let a = self.read(a, &mut pins)?;
                let b = self.read(b, &mut pins)?;
                self.release(i);
                let d = self.alloc(i, pins)?;
                self.a.test(cond, d, a, b);
            }
            Op::Select(cond, a, b, yes, no) => {
                let compare = [self.read(a, &mut pins)?, self.read(b, &mut pins)?];
                let choose = [self.read(yes, &mut pins)?, self.read(no, &mut pins)?];
                self.release(i);
                let d = self.alloc(i, pins)?;
                self.a.select(cond, d, compare, choose);
            }
            Op::Float(op, mode, args) => self.float(i, op, mode, &args[..op.operands()])?,
            Op::Dot(mode, terms) => self.dot(i, mode, terms)?,
            Op::Transform(mode, slots) => {
                self.switch(mode.number());
                self.a.transform(slots);
            }
            Op::Load(access, address, signed) => self.load(i, access, address, signed)?,
            Op::Store(access, address, value) => self.store(i, access, address, value)?,
            Op::Prefetch { id, arg, clock } => self.prefetch(i, id, arg, clock)?,
            Op::Call { id, arg, clock } => {
                let args = [Place::Known(id), Place::Known(clock), self.place(arg)?];
                self.call(i, Function::Call, &args)?;
                self.result(i, None)?;
            }
            Op::ExitIf(cond, a, b, leave) => {
                if let Some(&Op::Exit(other)) = self.block.ops.get(i as usize + 1) {
                    self.write_shared(leave, other)?;
                }
                let a = self.read(a, &mut pins)?;
                let b = self.read(b, &mut pins)?;
                if let Some(&Op::Exit(other)) = self.block.ops.get(i as usize + 1)
                    && self.fork(cond, [a, b], [leave, other])?
                {
                    return Some(());
                }
                let at = self.a.branch_if(cond, a, b);
                let (target, writes) = self.places(leave)?;
                self.b.exits.push(Exit {
                    at,
                    leave,
                    target,
                    writes,
                });
                self.release(i);
                self.release_leave(i, leave);
            }
            Op::Exit(_) if self.fork.is_some() => {}
            Op::Exit(leave) => {
                let (target, writes) = self.places(leave)?;
                let all = std::mem::take(&mut self.b.writes);
                self.exit(leave, target, &all[writes]);
                self.b.writes = all;
            }
        }
        Some(())
    }

    fn fetch_line(&mut self, fetch: Line) {
        let Line {
            line,
            tag,
            word,
            cycles,
        } = fetch;
        let slot = self.layout.slots as u16 + line;
        let held = ARGS[2];
        self.a.read_slot(held, slot);
        let held = Operand::Reg(held);
        let at = if word == 0 {
            self.a.branch_if(Cond::Ne, held, Operand::Imm(tag))
        } else {
            // Any of the words up to this one can be the first that is there.
            let first = Operand::Imm(tag.wrapping_neg());
            self.a.bin(Bin::Add, ARGS[2], held, first);
            let beyond = Operand::Imm(u32::from(word) + 1);
            self.a.branch_if(Cond::GeUnsigned, held, beyond)
        };
        self.b.absent.push(Absent {
            at,
            back: self.a.here(),
            slot,
            holds: tag + u32::from(word),
            cycles,
        });
    }

    // --- Floating point ---

    fn float(&mut self, i: u32, op: FloatOp, mode: FloatMode, args: &[Arg]) -> Option<()> {
        if fuses_in_rust(op, mode) {
            let args = args
                .iter()
                .map(|&arg| self.place(arg))
                .collect::<Option<Vec<_>>>()?;
            self.call(i, Function::MulAdd { flush: mode.flush }, &args)?;
            return self.result(i, None);
        }
        if op.has_mode() {
            self.switch(mode.number());
        }
        let kind = if op.takes_float() {
            Kind::Float
        } else {
            Kind::General
        };
        let mut pins = Set::default();
        let args = args
            .iter()
            .map(|&arg| self.read_as(arg, kind, &mut pins))
            .collect::<Option<Vec<_>>>()?;
        self.release(i);
        let d = self.alloc(i, pins)?;
        self.a.float(op, mode, d, &args);
        Some(())
    }

    fn dot(&mut self, i: u32, mode: FloatMode, terms: u32) -> Option<()> {
        self.switch(mode.number());
        let block = self.block;
        let mut pins = Set::default();
        let terms = block.dots[terms as usize]
            .iter()
            .map(|&[a, b]| {
                let a = self.read_as(a, Kind::Float, &mut pins)?;
                Some([a, self.read_as(b, Kind::Float, &mut pins)?])
            })
            .collect::<Option<Vec<_>>>()?;
        self.release(i);
        let d = self.alloc(i, pins)?;
        self.a.dot(d, &terms);
        Some(())
    }

    // The mode stays until something needs another, or calls Rust.
    fn switch(&mut self, mode: u32) {
        match self.mode.replace(mode) {
            Some(now) if now == mode => {}
            Some(_) => self.a.enter_mode(mode),
            None => {
                let at = self.a.expect_mode(mode);
                let back = self.a.here();
                self.b.switches.push(Switch { at, back, mode });
            }
        }
    }

    // --- Memory ---

    // Leave the offset within the region in the second scratch register.
    fn offset(
        &mut self,
        (index, region): (usize, &Region),
        address: Operand,
        access: &Access,
    ) -> Option<Label> {
        let width = access.width;
        match address {
            Operand::Imm(n) => {
                let mask = (region.size - 1) & !(width.bytes() - 1);
                self.a.set(ARGS[0], n & mask);
                None
            }
            Operand::Reg(address) => {
                Some(
                    self.a
                        .enter_region((index, region), address, width, unwanted(access)),
                )
            }
        }
    }

    // What to do if the core has to repeat an access.
    fn retry(&mut self, access: &Access) -> Option<Option<(Retry, Range<usize>)>> {
        Some(match access.retry {
            Some(retry) => Some((retry, self.places(retry.leave)?.1)),
            None => None,
        })
    }

    fn release_retry(&mut self, i: u32, access: &Access) {
        if let Some(retry) = access.retry {
            self.release_leave(i, retry.leave);
        }
    }

    fn charge(&mut self, access: &Access, region: usize) {
        if let Some(cycles) = access.extra.map(|extra| extra[region]).filter(|&n| n != 0) {
            self.a.charge(cycles.into());
        }
    }

    fn load(&mut self, i: u32, access: Access, address: Arg, signed: bool) -> Option<()> {
        let expected = expected(self.layout, &access, address);
        if expected.is_none() && access.retry.is_none() {
            let args = [self.place(address)?, Place::Known(describe(&access))];
            self.call(i, Function::Load, &args)?;
            return self.result(i, Some((access.width, signed)));
        }
        let mut pins = Set::default();
        let address = self.read(address, &mut pins)?;
        let retry = self.retry(&access)?;
        self.release(i);
        let unused = self.b.values[i as usize].last == 0;
        let d = if unused { RESULT } else { self.alloc(i, pins)? };
        let Some((index, region)) = expected else {
            self.ask(i, access, address, MissKind::Load { d, signed }, retry);
            self.release_retry(i, &access);
            return Some(());
        };
        let near = self.near(i);
        let miss = if let Some(near) = near {
            let miss = self.a.strays(near.0);
            self.a.load_near(d, near, access.width, signed);
            Some(miss)
        } else {
            let miss = self.offset((index, &region), address, &access);
            self.a.load(d, index, access.width, signed);
            self.stay(i, (index, &region), pins);
            miss
        };
        self.release_base(i);
        self.charge(&access, index);
        if let Some(miss) = miss {
            self.b.misses.push(Miss {
                at: [Some(miss), None],
                back: self.a.here(),
                access,
                address: settled(address),
                kind: MissKind::Load { d, signed },
                retry,
                mode: self.mode,
                floats: self.has_floats(),
                tried: true,
                near: near.is_some(),
                bases: self.bases(),
                live: self.missed[i as usize].then(|| self.live(i)),
            });
        }
        // Not before the result has a register, which can move others to
        // the stack.
        self.release_retry(i, &access);
        Some(())
    }

    fn store(&mut self, i: u32, access: Access, address: Arg, value: Arg) -> Option<()> {
        let expected = expected(self.layout, &access, address);
        if expected.is_none() && access.retry.is_none() {
            let about = Place::Known(describe(&access));
            let args = [self.place(address)?, about, self.place(value)?];
            return self.call(i, Function::Store, &args);
        }
        let mut pins = Set::default();
        let address = self.read(address, &mut pins)?;
        let value = self.read_as(value, Kind::Any, &mut pins)?;
        let retry = self.retry(&access)?;
        let Some((index, region)) = expected else {
            let value = settled(value);
            self.ask(i, access, address, MissKind::Store { value }, retry);
            self.release(i);
            self.release_retry(i, &access);
            return Some(());
        };
        let near = self.near(i);
        let at = if let Some(near) = near {
            let miss = self.a.strays(near.0);
            self.a.store_near(value, near, access.width);
            [Some(miss), None]
        } else {
            let outside = self.offset((index, &region), address, &access);
            let at = [outside, region.holds_code.then(|| self.a.avoid_code())];
            self.a.store(value, index, access.width);
            self.stay(i, (index, &region), pins);
            at
        };
        self.release_base(i);
        self.charge(&access, index);
        if at.iter().any(Option::is_some) {
            self.b.misses.push(Miss {
                at,
                back: self.a.here(),
                access,
                address: settled(address),
                kind: MissKind::Store {
                    value: settled(value),
                },
                retry,
                mode: self.mode,
                floats: self.has_floats(),
                tried: true,
                near: near.is_some(),
                bases: self.bases(),
                live: self.missed[i as usize].then(|| self.live(i)),
            });
        }
        self.release(i);
        self.release_retry(i, &access);
        Some(())
    }

    // From the first region. The machine sees every other address.
    fn prefetch(&mut self, i: u32, id: u32, arg: Arg, clock: u32) -> Option<()> {
        let region = self.layout.regions[0];
        let mut pins = Set::default();
        let address = self.read(arg, &mut pins)?;
        if let Operand::Imm(n) = address {
            if !region.can_prefetch(n) {
                let args = [Place::Known(id), Place::Known(clock), Place::Known(n)];
                self.call(i, Function::Call, &args)?;
            }
            return Some(());
        }
        let Operand::Reg(register) = address else {
            unreachable!("not known")
        };
        let at = self.a.enter_region((0, &region), register, Width::Word, 3);
        self.a.prefetch(0);
        self.b.asides.push(Aside {
            at,
            back: self.a.here(),
            id,
            clock,
            address: settled(address),
            mode: self.mode,
            live: self.live(i),
        });
        self.release(i);
        Some(())
    }

    fn aside(&mut self, aside: &Aside) {
        self.a.bind(aside.at);
        if let (Some(burst), Place::Held(address)) = (&self.layout.burst, aside.address)
            && let Some([copies, at @ ..]) =
                (self.a).keep(burst, address, self.layout.regions[1].size)
        {
            self.a.jump(aside.back);
            self.a.bind(copies);
            let elsewhere = self.a.copy_burst(address, &self.layout.regions);
            self.a.jump(aside.back);
            let calls = at.into_iter().chain(elsewhere);
            calls.for_each(|at| self.a.bind(at));
        }
        self.save(aside.live);
        self.fetch(ARGS[2], aside.address);
        self.a.set(ARGS[0], aside.id);
        self.a.set(ARGS[1], aside.clock);
        self.a.call(Function::Call);
        self.restore(aside.live);
        if let Some(mode) = aside.mode.filter(|&mode| mode != USUAL) {
            self.a.enter_mode(mode);
        }
        self.a.jump(aside.back);
    }

    // Go to the machine at once, as after a miss, for it may refuse.
    fn ask(
        &mut self,
        i: u32,
        access: Access,
        address: Operand,
        kind: MissKind,
        retry: Option<(Retry, Range<usize>)>,
    ) {
        let miss = Miss {
            at: [None; 2],
            back: 0,
            access,
            address: settled(address),
            kind,
            retry,
            mode: None,
            floats: self.has_floats(),
            tried: false,
            near: false,
            bases: Set::default(),
            live: Some(self.live(i)),
        };
        let writes = std::mem::take(&mut self.b.writes);
        let number = self.record_and_go(&miss, &writes);
        self.b.writes = writes;
        self.table.get_mut(number).back = self.a.here();
        self.mode = Some(USUAL);
    }

    fn miss(&mut self, miss: &mut Miss, writes: &[(u8, Place)]) {
        // Calls destroy the registers of groups, and an access that missed
        // knows nothing about the others.
        let back = miss.back;
        if !miss.bases.is_empty() {
            miss.back = self.a.here();
            for r in miss.bases.iter() {
                self.a.set(R(r as u8), 0);
            }
            self.a.jump(back);
        }
        for at in miss.at.into_iter().flatten() {
            self.a.bind(at);
        }
        if miss.near
            && let Some(index) = miss.access.region
        {
            let missed = self.try_region(miss, index.into(), back);
            for at in missed.into_iter().flatten() {
                self.a.bind(at);
            }
        }
        let missed_again = self.try_other_region(miss);
        for at in missed_again.into_iter().flatten() {
            self.a.bind(at);
        }
        // Most need nothing else before they go on.
        let mode = miss.mode.filter(|&mode| mode != USUAL);
        if let (Some(live), None) = (miss.live, &miss.retry) {
            self.call_machine(miss, live);
            if let Some(mode) = mode {
                self.a.enter_mode(mode);
            }
            return self.a.jump(miss.back);
        }
        let number = self.record_and_go(miss, writes);
        if let Some(mode) = mode {
            self.table.get_mut(number).back = self.a.here();
            self.a.enter_mode(mode);
            self.a.jump(miss.back);
        }
    }

    // An access that the machine cannot refuse needs no more than a call.
    fn call_machine(&mut self, miss: &Miss, live: Set) {
        self.save(live);
        self.fetch(ARGS[0], miss.address);
        self.a.set(ARGS[1], describe(&miss.access));
        match miss.kind {
            MissKind::Load { d, signed } => {
                self.a.call(Function::Load);
                self.restore(live);
                self.a.extend(d, RESULT, miss.access.width, signed);
            }
            MissKind::Store { value } => {
                self.fetch(ARGS[2], value);
                self.a.call(Function::Store);
                self.restore(live);
            }
        }
    }

    // Returns the number of the access.
    fn record_and_go(&mut self, miss: &Miss, writes: &[(u8, Place)]) -> u32 {
        let number = self.record(miss, writes);
        if let Some(live) = miss.live {
            self.miss_here(miss, writes, live, number);
        } else {
            self.a.set(RESULT, number);
            self.a.jump(self.ways.miss[usize::from(miss.floats)]);
        }
        number
    }

    // What the shared routine does, but only for registers that matter.
    fn miss_here(&mut self, miss: &Miss, writes: &[(u8, Place)], live: Set, number: u32) {
        let mut before = live;
        let mut need = |place| {
            if let Place::Held(r) = place {
                before.insert(word(r) as usize);
            }
        };
        need(miss.address);
        if let MissKind::Store { value } = miss.kind {
            need(value);
        }
        if let Some((_, range)) = &miss.retry {
            for &(_, place) in &writes[range.clone()] {
                need(place);
            }
        }
        let mut after = live;
        if let MissKind::Load { d, .. } = miss.kind
            && d != RESULT
        {
            after.insert(word(d) as usize);
        }
        for n in before.iter() {
            self.a.write_stack(n as u32, keeps(n));
        }
        self.a.set(ARGS[0], number);
        self.a.call(Function::Miss);
        for n in after.iter() {
            self.a.read_stack(keeps(n), n as u32);
        }
        self.a.jump_to_result();
    }

    // What the routine for misses has to know. Returns the number of this one.
    fn record(&mut self, miss: &Miss, writes: &[(u8, Place)]) -> u32 {
        let block = self.block;
        let again = miss.retry.as_ref().map(|(retry, range)| {
            let leave = &block.leaves[retry.leave as usize];
            let Arg::Imm(pc) = leave.target else {
                unreachable!("a known address")
            };
            let sources = *self
                .sources
                .get_or_insert_with(|| self.table.add_sources(block.itself()));
            let writes = writes[range.clone()]
                .iter()
                .map(|&(slot, place)| (slot, kept(place)));
            // The core checked an address that it knew.
            let low = if miss.tried {
                unwanted(&miss.access)
            } else {
                0
            };
            let (at, loads) = (
                At {
                    pc,
                    context: leave.context,
                },
                miss.tried && retry.rounds,
            );
            self.table
                .again((at, leave.cost), loads, low, writes, sources)
        });
        let kind = match miss.kind {
            MissKind::Load { d, signed } => miss::Kind::Load {
                to: (d != RESULT).then(|| word(d)),
                signed,
                width: miss.access.width,
            },
            MissKind::Store { value } => miss::Kind::Store { value: kept(value) },
        };
        self.table.push(miss::Miss {
            back: miss.back,
            about: describe(&miss.access),
            address: kept(miss.address),
            kind,
            again,
        })
    }

    // Returns the branches for when that was no use either.
    fn try_other_region(&mut self, miss: &Miss) -> [Option<Label>; 2] {
        let access = &miss.access;
        let other = access.region.map(|index| usize::from(index ^ 1));
        match other.filter(|_| access.extra.is_some()) {
            Some(index) => self.try_region(miss, index, miss.back),
            None => [None; 2],
        }
    }

    // The same for one region, and where to go on if that was of use.
    fn try_region(&mut self, miss: &Miss, index: usize, back: u32) -> [Option<Label>; 2] {
        let access = &miss.access;
        let Place::Held(address) = miss.address else {
            return [None; 2];
        };
        let Some(region) = self.layout.regions.get(index).copied() else {
            return [None; 2];
        };
        let outside =
            self.a
                .enter_region((index, &region), address, access.width, unwanted(access));
        let mut at = [Some(outside), None];
        match miss.kind {
            MissKind::Load { d, signed } => self.a.load(d, index, access.width, signed),
            MissKind::Store { value } => {
                if region.holds_code {
                    at[1] = Some(self.a.avoid_code());
                }
                let value = match value {
                    Place::Known(n) => Operand::Imm(n),
                    Place::Held(r) => Operand::Reg(r),
                    Place::Spilled(_) => unreachable!("settled values stay in registers"),
                };
                self.a.store(value, index, access.width);
            }
        }
        self.charge(access, index);
        self.a.jump(back);
        at
    }

    // --- Calls ---

    fn save(&mut self, live: Set) {
        for n in live.iter() {
            self.a.write_stack(n as u32, volatile(n));
        }
    }

    fn restore(&mut self, live: Set) {
        for n in live.iter() {
            self.a.read_stack(volatile(n), n as u32);
        }
    }

    // Leaves the answer in `RESULT`.
    fn call(&mut self, i: u32, function: Function, args: &[Place]) -> Option<()> {
        let live = self.live(i);
        self.save(live);
        for (d, &place) in ARGS.into_iter().zip(args) {
            self.fetch(d, place);
        }
        self.a.call(function);
        if !matches!(function, Function::Divide { .. }) {
            self.mode = Some(USUAL);
        }
        self.restore(live);
        self.release(i);
        Some(())
    }

    fn result(&mut self, i: u32, width: Option<(Width, bool)>) -> Option<()> {
        if self.b.values[i as usize].last != 0 {
            let d = self.alloc(i, Set::default())?;
            let (width, signed) = width.unwrap_or((Width::Word, false));
            self.a.extend(d, RESULT, width, signed);
        }
        Some(())
    }

    // --- Leaving ---

    // Where to go, and what to write back, as a range of `Buffers::writes`.
    fn places(&mut self, leave: u32) -> Option<(Place, Range<usize>)> {
        let block = self.block;
        let leave = &block.leaves[leave as usize];
        let start = self.b.writes.len();
        for &(slot, value) in block.writes(leave) {
            if self.shared >> slot & 1 == 0 {
                let place = self.place(value)?;
                self.b.writes.push((slot, place));
            }
        }
        Some((self.place(leave.target)?, start..self.b.writes.len()))
    }

    // Write what a block leaves with either way once, instead of in both.
    fn write_shared(&mut self, leave: u32, other: u32) -> Option<()> {
        let block = self.block;
        let [writes, others] =
            [leave, other].map(|leave| block.writes(&block.leaves[leave as usize]));
        let start = self.b.writes.len();
        let mut shared = 0;
        for write in writes.iter().filter(|write| others.contains(write)) {
            let place = self.place(write.1)?;
            self.b.writes.push((write.0, place));
            shared |= 1 << write.0;
        }
        self.a.write_slots(&self.b.writes[start..]);
        self.b.writes.truncate(start);
        self.shared = shared;
        Some(())
    }

    fn exit(&mut self, leave: u32, target: Place, writes: &[(u8, Place)]) {
        let Leave {
            cost,
            context,
            next,
            ..
        } = self.block.leaves[leave as usize];
        self.a.write_slots(writes);
        let known = match target {
            Place::Known(pc) => Some(pc),
            _ => None,
        };
        if known.is_none() {
            self.fetch(RESULT, target);
        }
        let out = self.a.spend(cost);
        let pc = known.unwrap_or(0);
        let to = At { pc, context };
        // What was computed is in `RESULT` already.
        let target = known.map_or(Place::Held(RESULT), Place::Known);
        if next != Next::Run {
            self.a.bind(out);
            let branch = None;
            return self.leave(target, Way { branch, to, next });
        }
        let (site, missing) = if known.is_some() {
            // Where to is for later.
            let site = self.a.here();
            self.a.jump(site);
            (Some(site), None)
        } else {
            let shift = self.layout.shortest.ilog2();
            (None, Some(self.a.jump_to_target(context, shift)))
        };
        let at = [Some(out), missing];
        self.b.ends.push(End {
            at,
            site,
            target,
            to,
        });
    }

    fn end(&mut self, end: &End) {
        for at in end.at.into_iter().flatten() {
            self.a.bind(at);
        }
        let home = self.a.here();
        let branch = end.site.map(|site| Branch {
            site,
            home,
            over: None,
        });
        let (to, next) = (end.to, Next::Run);
        self.leave(end.target, Way { branch, to, next });
    }

    // Leave in one of two ways, if both go to blocks that we can know.
    fn fork(&mut self, cond: Cond, compare: [Operand; 2], leaves: [u32; 2]) -> Option<bool> {
        let block = self.block;
        let [first, second] = leaves.map(|leave| &block.leaves[leave as usize]);
        if first.next != Next::Run || second.next != Next::Run {
            return Some(false);
        }
        let cost = first.cost.max(second.cost);
        let mut side = |i: usize, leave: &Leave| {
            let (target, writes) = self.places(leaves[i])?;
            let Place::Known(pc) = target else {
                return Some(None);
            };
            let context = leave.context;
            Some(Some(Side {
                to: At { pc, context },
                writes,
                refund: cost - leave.cost,
                site: 0,
            }))
        };
        let (Some(first), Some(second)) = (side(0, first)?, side(1, second)?) else {
            return Some(false);
        };
        let is_plain = |side: &Side| side.writes.is_empty() && side.refund == 0;
        // Only a way with nothing to do can go there from the condition.
        let (cond, mut sides) = if is_plain(&second) && !is_plain(&first) {
            (cond.negate(), [second, first])
        } else {
            (cond, [first, second])
        };
        let late = self.a.spend(cost);
        let branch = self.a.branch_if(cond, compare[0], compare[1]);
        let direct = is_plain(&sides[0]);
        if direct {
            sides[0].site = self.a.site(branch);
        }
        let writes = std::mem::take(&mut self.b.writes);
        self.side(&mut sides[1], &writes);
        self.b.writes = writes;
        self.fork = Some(Fork {
            late,
            cond,
            compare,
            parts: (!direct).then_some(branch),
            sides,
        });
        Some(true)
    }

    fn side(&mut self, side: &mut Side, writes: &[(u8, Place)]) {
        self.finish_side(side, writes);
        side.site = self.a.here();
        self.a.jump(side.site);
    }

    fn finish_side(&mut self, side: &Side, writes: &[(u8, Place)]) {
        self.a.write_slots(&writes[side.writes.clone()]);
        if side.refund != 0 {
            self.a.charge(-(side.refund as i32));
        }
    }

    // What to do at the end of a fork without time to go on, or a block that
    // goes on from there.
    fn out_of_time(&mut self, fork: &Fork, writes: &[(u8, Place)]) {
        let ways = [0, 1].map(|i| {
            let Side { to, site, .. } = fork.sides[i];
            let home = self.a.here();
            let is_short = i == 0 && fork.parts.is_none() && !Asm::REACHES_ALL;
            if is_short {
                self.a.jump(home + 4);
            }
            let over = is_short.then(|| self.a.here());
            let branch = Some(Branch { site, home, over });
            let next = Next::Run;
            self.leave(Place::Known(to.pc), Way { branch, to, next });
            over.unwrap_or(home)
        });
        self.a.bind(fork.late);
        let first = self
            .a
            .branch_if(fork.cond, fork.compare[0], fork.compare[1]);
        self.finish_side(&fork.sides[1], writes);
        self.a.jump(ways[1]);
        self.a.bind(first);
        self.finish_side(&fork.sides[0], writes);
        self.a.jump(ways[0]);
    }

    // Goes to the runtime with the guest address in `RESULT`, the number of the
    // site in the first argument and the context in the second.
    fn leave(&mut self, target: Place, way: Way) {
        let site = Out::new(self.first_site + self.b.sites.len() as u32, way.next);
        self.b.sites.push(way);
        self.fetch(RESULT, target);
        self.a.set(ARGS[0], site.0);
        self.a.set(ARGS[1], way.to.context);
        self.a.jump(self.ways.leave);
    }
}

// Where a value stays that cannot move before the end of the operation.
fn settled(operand: Operand) -> Place {
    match operand {
        Operand::Imm(n) => Place::Known(n),
        Operand::Reg(r) => Place::Held(r),
    }
}
