//! One block as a flat list of operations on numbered values.

use crate::{FloatMode, FloatOp, Int};
use retroflux_cpu::Word;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;
use std::ops::{BitAnd, BitOr, BitXor, Not};

/// A value that an operation reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arg {
    Val(u32),
    Imm(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bin {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Sar,
    Mul,
    MulHighSigned,
    MulHighUnsigned,
    DivSigned,
    DivUnsigned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cond {
    Eq,
    Ne,
    LtSigned,
    GeSigned,
    LtUnsigned,
    GeUnsigned,
}

impl Bin {
    pub(crate) fn apply(self, a: u32, b: u32) -> u32 {
        match self {
            Self::Add => a.wrapping_add(b),
            Self::Sub => a.wrapping_sub(b),
            Self::And => a & b,
            Self::Or => a | b,
            Self::Xor => a ^ b,
            Self::Shl => a.shl(b),
            Self::Shr => a.shr(b),
            Self::Sar => a.sar(b),
            Self::Mul => a.wrapping_mul(b),
            Self::MulHighSigned => a.multiply(b, true).1,
            Self::MulHighUnsigned => a.multiply(b, false).1,
            Self::DivSigned => a.divide(b, true).0,
            Self::DivUnsigned => a.divide(b, false).0,
        }
    }
}

impl Cond {
    pub(crate) fn negate(self) -> Self {
        match self {
            Self::Eq => Self::Ne,
            Self::Ne => Self::Eq,
            Self::LtSigned => Self::GeSigned,
            Self::GeSigned => Self::LtSigned,
            Self::LtUnsigned => Self::GeUnsigned,
            Self::GeUnsigned => Self::LtUnsigned,
        }
    }

    pub(crate) fn test(self, a: u32, b: u32) -> bool {
        match self {
            Self::Eq => a == b,
            Self::Ne => a != b,
            Self::LtSigned => (a as i32) < b as i32,
            Self::GeSigned => a as i32 >= b as i32,
            Self::LtUnsigned => a < b,
            Self::GeUnsigned => a >= b,
        }
    }
}

/// Bytes in a memory access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// One byte.
    Byte,
    /// Two bytes, at an even address.
    Half,
    /// Four bytes, at a multiple of four.
    Word,
}

impl Width {
    /// 1, 2 or 4.
    #[must_use]
    pub fn bytes(self) -> u32 {
        match self {
            Self::Byte => 1,
            Self::Half => 2,
            Self::Word => 4,
        }
    }

    /// The low bytes of `value`, with what they fill the rest with.
    pub(crate) fn extend(self, value: u32, signed: bool) -> u32 {
        match (self, signed) {
            (Self::Byte, false) => value & 0xff,
            (Self::Byte, true) => value as i8 as u32,
            (Self::Half, false) => value & 0xffff,
            (Self::Half, true) => value as i16 as u32,
            (Self::Word, _) => value,
        }
    }
}

/// Where a block starts, and what else it depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct At {
    /// Guest address.
    pub pc: u32,
    /// Whatever the core knew while recording that is not in memory, such as
    /// a mode that changes what instructions do. This crate only compares it.
    /// Each value has blocks of its own, so going back to one is cheap.
    pub context: u32,
}

impl std::hash::Hash for At {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(u64::from(self.context) << 32 | u64::from(self.pc));
    }
}

/// Context 0, for a core without any.
impl From<u32> for At {
    fn from(pc: u32) -> Self {
        Self { pc, context: 0 }
    }
}

/// What the core has to do after generated code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Run again when there is time.
    Run,
    /// Interpret at least one instruction. If the layout is
    /// [`exact`](crate::Layout::exact) and the time is up as well, this says
    /// [`Self::Run`] instead, so that whatever is due comes first. Otherwise a
    /// core that cares has to compare the time itself.
    Interpret,
    /// Interpret until the deadline. Only if the layout is
    /// [`exact`](crate::Layout::exact).
    Finish,
}

/// How to reach memory, and what the guest needs to know if that goes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    /// Transfer size.
    pub width: Width,
    /// The [`crate::Region`] this is expected to hit. Anything else, and
    /// every access without an expectation, calls the [`crate::Machine`].
    pub region: Option<u8>,
    /// Try the other region too before that. Hitting either then takes so
    /// many more cycles, or fewer.
    pub extra: Option<[i8; 2]>,
    /// Cycles since the start of the block.
    pub clock: u32,
    /// Passed to the machine unchanged, up to 255.
    pub note: u8,
    /// Where to go if this cannot be done. Without it the machine must not
    /// refuse, the low bits of an address are ignored, though a machine that is
    /// called gets them, and a store over the block that it is in shows only
    /// when the block runs again.
    ///
    /// The core repeats the whole instruction. If it makes two accesses, the
    /// first happens twice, which a device can notice. So have the core
    /// interpret it, with [`crate::Here::interpret_if`], unless the first is
    /// sure to reach plain memory.
    pub retry: Option<Retry>,
}

impl Access {
    // Where to go if the address is known to be misaligned and that matters.
    fn always_fails(&self, address: Sym<'_>) -> Option<u32> {
        let is_odd = address.known()? & (self.width.bytes() - 1) != 0;
        let retry = self.retry.filter(|retry| !retry.rounds)?;
        (is_odd && self.region.is_some()).then_some(retry.leave)
    }
}

/// Have the core interpret an access that generated code cannot do right. See
/// [`Builder::retry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry {
    pub(crate) leave: u32,
    /// Whether any address will do. If not, one that is not a multiple of the
    /// width has to be tried again.
    pub(crate) rounds: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Get(u8),
    // Write a guest register now, for a call that reads it.
    Put(u8, Arg),
    Bin(Bin, Arg, Arg),
    Test(Cond, Arg, Arg),
    Select(Cond, Arg, Arg, Arg, Arg),
    // The operation has as many operands as it needs.
    Float(FloatOp, FloatMode, [Arg; 3]),
    // Which of the lists of products to add.
    Dot(FloatMode, u32),
    // Slots: four columns of a matrix, a vector, and where the result goes.
    Transform(FloatMode, [u8; 3]),
    Load(Access, Arg, bool),
    // The machine may be called for either.
    Store(Access, Arg, Arg),
    Call { id: u32, arg: Arg, clock: u32 },
    // A call unless the address is in the first region.
    Prefetch { id: u32, arg: Arg, clock: u32 },
    Fetch(Line),
    ExitIf(Cond, Arg, Arg, u32),
    Exit(u32),
}

impl Op {
    // See `Block::dots` and `Block::leaves` for the others.
    pub(crate) fn args(&self) -> [Option<Arg>; 4] {
        match *self {
            Self::Get(_) | Self::Exit(_) | Self::Dot(..) | Self::Transform(..) | Self::Fetch(_) => {
                [None; 4]
            }
            Self::Bin(_, a, b) | Self::Test(_, a, b) | Self::Store(_, a, b) => {
                [Some(a), Some(b), None, None]
            }
            Self::ExitIf(_, a, b, _) => [Some(a), Some(b), None, None],
            Self::Select(_, a, b, x, y) => [Some(a), Some(b), Some(x), Some(y)],
            Self::Float(op, _, args) => {
                let used = |i: usize| (i < op.operands()).then(|| args[i]);
                [used(0), used(1), used(2), None]
            }
            Self::Load(_, a, _)
            | Self::Call { arg: a, .. }
            | Self::Prefetch { arg: a, .. }
            | Self::Put(_, a) => [Some(a), None, None, None],
        }
    }

    /// Where it leaves the block, if it can.
    pub(crate) fn leave(&self) -> Option<u32> {
        match *self {
            Self::Exit(leave) | Self::ExitIf(.., leave) => Some(leave),
            Self::Load(access, ..) | Self::Store(access, ..) => {
                access.retry.map(|retry| retry.leave)
            }
            _ => None,
        }
    }

    /// Whether it can go when nothing uses its value.
    pub(crate) fn is_pure(&self) -> bool {
        matches!(
            self,
            Self::Get(_)
                | Self::Bin(..)
                | Self::Test(..)
                | Self::Select(..)
                | Self::Float(..)
                | Self::Dot(..)
        )
    }
}

/// See [`Builder::fetch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub line: u16,
    pub tag: u32,
    pub word: u8,
    pub cycles: u8,
}

/// Names one [`Builder::fetch`].
#[derive(Clone, Copy, Debug)]
pub struct Fetch(u32);

/// Leaving the block: registers to write back, then where to go.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Leave {
    pub target: Arg,
    pub context: u32,
    pub cost: u32,
    pub next: Next,
    // Where these are in the list for the whole block.
    writes: (u32, u32),
}

#[derive(Clone, Copy, Default)]
struct Slot {
    value: Option<Arg>,
    // Differs from what is in memory.
    dirty: bool,
    // Differs from what it was at the start of the block.
    changed: bool,
    // The count of changes after it last did.
    since: usize,
}

#[derive(Default)]
struct Inner {
    block: Block,
    // Of whatever comes after the block.
    context: u32,
    slots: Vec<Slot>,
    // Lines of the instruction cache.
    lines: usize,
    // How often a register changed.
    changes: usize,
    // That count when the machine last got registers, which a way out from
    // before cannot take back.
    given: usize,
    // That count at each leave.
    since: Vec<usize>,
    // Whether an access or a flag goes to a leave that cannot take it back.
    spoiled: bool,
    // One bit for each slot that is dirty.
    dirty: u128,
    // What slots held before each change, to go back to a mark.
    undo: Vec<(u8, Slot)>,
    // Operations as they were before they were made to take longer.
    slower: Vec<(usize, Op)>,
    // Reads of registers after a call changed them.
    later: Vec<u32>,
}

impl Inner {
    fn change(&mut self, slot: usize, new: Slot) {
        let old = std::mem::replace(&mut self.slots[slot], new);
        self.undo.push((slot as u8, old));
        self.track(slot);
    }

    fn slow_down(&mut self, id: u32, how: impl FnOnce(&mut Op)) {
        let id = id as usize;
        self.slower.push((id, self.block.ops[id]));
        how(&mut self.block.ops[id]);
    }

    fn track(&mut self, slot: usize) {
        let dirty = u128::from(self.slots[slot].dirty);
        self.dirty = self.dirty & !(1 << slot) | dirty << slot;
    }
}

/// Records one block. Values borrow it, so use them only while it is open.
#[derive(Default)]
pub struct Builder(RefCell<Inner>);

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.0.borrow();
        for (i, op) in inner.block.ops.iter().enumerate() {
            writeln!(f, "{i:4} {op:?}")?;
        }
        for (i, leave) in inner.block.leaves.iter().enumerate() {
            let writes = inner.block.writes(leave);
            writeln!(f, "exit {i} {leave:x?} {writes:x?}")?;
        }
        Ok(())
    }
}

/// A point to go back to with [`Builder::rewind`].
#[derive(Clone, Copy)]
pub struct Mark {
    context: u32,
    changes: usize,
    ops: usize,
    leaves: usize,
    writes: usize,
    undo: usize,
    slower: usize,
}

/// The finished block.
#[derive(Clone, Default)]
pub(crate) struct Block {
    pub ops: Vec<Op>,
    pub leaves: Vec<Leave>,
    writes: Vec<(u8, Arg)>,
    pub dots: Vec<Vec<[Arg; 2]>>,
    pub sources: Vec<(u32, u32)>,
    /// Words beside the code that it uses, by offset.
    pub constants: Vec<u32>,
    /// Those of them that it reads whenever it starts, and so need not go for.
    /// `sources` has the rest.
    pub read: Vec<u32>,
    // When the last instruction starts. It may take no time.
    last_start: u32,
}

impl Block {
    /// Largest retained buffer in entries. Each dot has at most four terms.
    pub fn room(&self) -> usize {
        self.ops
            .capacity()
            .max(self.writes.capacity())
            .max(self.leaves.capacity())
            .max(self.dots.capacity())
            .max(self.sources.capacity())
            .max(self.constants.capacity())
            .max(self.read.capacity())
    }

    /// Become the same as `other`, in the memory that this has.
    pub fn copy(&mut self, other: &Self) {
        self.ops.clone_from(&other.ops);
        self.leaves.clone_from(&other.leaves);
        self.writes.clone_from(&other.writes);
        self.dots.clone_from(&other.dots);
        self.sources.clone_from(&other.sources);
        self.constants.clone_from(&other.constants);
        self.read.clone_from(&other.read);
        self.last_start = other.last_start;
    }

    /// All memory that it may not write to and go on.
    pub fn itself(&self) -> impl Iterator<Item = (u32, u32)> {
        let read = self.read.iter().map(|&at| (at, at + 4));
        self.sources.iter().copied().chain(read)
    }

    /// Whether the guest cannot tell this block, which reads constants, from
    /// `other`, which holds them all. It can if one of them decides how the
    /// block goes on.
    pub fn stands_for(&self, other: &Self) -> bool {
        let same = |a: Arg, b: Arg| match (a, b) {
            (Arg::Imm(a), Arg::Imm(b)) => a == b,
            (Arg::Val(_), Arg::Val(_)) => true,
            _ => false,
        };
        let words = |block: &Self| -> BTreeSet<u32> {
            let sources = block.itself();
            sources
                .flat_map(|(start, end)| (start..end).step_by(4))
                .collect()
        };
        words(self) == words(other)
            && self.longest() == other.longest()
            && self.leaves.len() == other.leaves.len()
            && self.leaves.iter().zip(&other.leaves).all(|(a, b)| {
                let rest = |leave: &Leave| (leave.context, leave.cost, leave.next);
                same(a.target, b.target) && rest(a) == rest(b)
            })
    }

    /// The registers to write back, and with what.
    pub fn writes(&self, leave: &Leave) -> &[(u8, Arg)] {
        let (start, end) = leave.writes;
        &self.writes[start as usize..end as usize]
    }

    /// The most cycles that it can take, but for those that the machine adds.
    pub fn longest(&self) -> u32 {
        let cost = self.leaves.iter().map(|leave| leave.cost).max();
        let more = self.ops.iter().map(|op| match op {
            Op::Load(access, ..) | Op::Store(access, ..) => access
                .extra
                .map_or(0, |[a, b]| a.max(b).max(0).unsigned_abs().into()),
            Op::Fetch(line) => line.cycles.into(),
            _ => 0,
        });
        // At a deadline, nothing more may start.
        let least = cost.unwrap_or(0).max(self.last_start + 1);
        more.fold(least, u32::saturating_add)
    }
}

impl Builder {
    #[cfg(test)]
    pub(crate) fn new(slots: usize) -> Self {
        let mut builder = Self::default();
        builder.reset(slots, 0, 0);
        builder
    }

    pub(crate) fn for_layout(layout: &crate::Layout, at: At) -> Self {
        let mut builder = Self::default();
        builder.reset(layout.slots, layout.lines, at.context);
        builder
    }

    /// Start another block, in the memory of the last one.
    pub(crate) fn reset(&mut self, slots: usize, lines: usize, context: u32) {
        let inner = self.0.get_mut();
        inner.context = context;
        inner.changes = 0;
        inner.given = 0;
        inner.since.clear();
        inner.spoiled = false;
        inner.lines = lines;
        let block = &mut inner.block;
        block.ops.clear();
        block.leaves.clear();
        block.writes.clear();
        block.dots.clear();
        block.sources.clear();
        block.constants.clear();
        block.read.clear();
        block.last_start = 0;
        inner.slots.clear();
        inner.slots.resize(slots, Slot::default());
        inner.dirty = 0;
        inner.undo.clear();
        inner.slower.clear();
        inner.later.clear();
    }

    /// Read these constants as the block starts, instead of holding them. What
    /// writes to them while it runs then makes no difference, as if it did.
    pub(crate) fn read_first(&self, constants: &[u32], (region, base): (u8, u32)) {
        for &at in constants {
            let access = Access {
                width: Width::Word,
                region: Some(region),
                extra: None,
                clock: 0,
                note: 0,
                retry: None,
            };
            self.load(Sym::Imm(base | at), false, access);
            self.0.borrow_mut().block.read.push(at);
        }
    }

    pub(crate) fn block(&mut self) -> &Block {
        &self.0.get_mut().block
    }

    // An instruction starts that no longer runs if the time is up by then.
    pub(crate) fn starts_at(&self, clock: u32) {
        self.0.borrow_mut().block.last_start = clock;
    }

    fn push(&self, op: Op) -> Sym<'_> {
        // Nothing gets here any more, so any value will do.
        if self.is_closed() {
            return Sym::Imm(0);
        }
        let mut inner = self.0.borrow_mut();
        inner.block.ops.push(op);
        Sym::Val(self, inner.block.ops.len() as u32 - 1)
    }

    /// The guest register in `slot`, as of now.
    pub fn get(&self, slot: usize) -> Sym<'_> {
        let known = self.0.borrow().slots[slot].value;
        match known {
            Some(Arg::Imm(n)) => Sym::Imm(n),
            Some(Arg::Val(id)) => Sym::Val(self, id),
            None => {
                let value = self.push(Op::Get(slot as u8));
                let mut inner = self.0.borrow_mut();
                let id = inner.block.ops.len() as u32 - 1;
                let current = inner.slots[slot];
                inner.change(
                    slot,
                    Slot {
                        value: Some(value.arg()),
                        ..current
                    },
                );
                if current.changed {
                    inner.later.push(id);
                }
                value
            }
        }
    }

    /// Change a guest register. Reaches memory only when the block is left.
    pub fn set(&self, slot: usize, value: Sym<'_>) {
        let value = value.arg();
        let mut inner = self.0.borrow_mut();
        // Writing back the value it already had changes nothing.
        if inner.slots[slot].value != Some(value) {
            let new = Slot {
                value: Some(value),
                dirty: true,
                changed: true,
                since: inner.changes + 1,
            };
            inner.change(slot, new);
            inner.changes += 1;
        }
    }

    /// Whether `slot` still holds what it did when the block was entered.
    pub fn is_untouched(&self, slot: usize) -> bool {
        !self.0.borrow().slots[slot].changed
    }

    /// What `value` would be if every register held at the start of the block
    /// what `entry` says. A core can record a block for the registers it first
    /// meets, for example to guess which memory an address leads to.
    ///
    /// `None` if it depends on memory or a call, or takes long to find out.
    pub fn estimate(&self, value: Sym<'_>, entry: &[u32]) -> Option<u32> {
        fn find(inner: &Inner, arg: Arg, entry: &[u32], depth: u32) -> Option<u32> {
            let id = match arg {
                Arg::Imm(n) => return Some(n),
                Arg::Val(id) => id,
            };
            let deeper = |arg| find(inner, arg, entry, depth.checked_sub(1)?);
            match inner.block.ops[id as usize] {
                Op::Get(slot) if !inner.later.contains(&id) => {
                    entry.get(usize::from(slot)).copied()
                }
                Op::Bin(bin, a, b) => Some(bin.apply(deeper(a)?, deeper(b)?)),
                _ => None,
            }
        }
        find(&self.0.borrow(), value.arg(), entry, 6)
    }

    /// Apply [`FloatOp`] to single-precision bit patterns using `mode`.
    /// Unused operands can be anything.
    pub fn float<'b>(&'b self, op: FloatOp, mode: FloatMode, args: [Sym<'b>; 3]) -> Sym<'b> {
        let mut known = [0; 3];
        let all_known = (0..op.operands()).all(|i| args[i].known().map(|n| known[i] = n).is_some());
        if all_known {
            return Sym::Imm(mode.apply(op, known));
        }
        self.push(Op::Float(op, mode, args.map(Sym::arg)))
    }

    /// Sum up to four products from first to last, keeping the running sum
    /// in double precision before rounding to single precision.
    ///
    /// # Panics
    /// If there are more, or none.
    pub fn dot<'b>(&'b self, mode: FloatMode, terms: &[[Sym<'b>; 2]]) -> Sym<'b> {
        assert!((1..=4).contains(&terms.len()));
        let terms = terms.iter().map(|term| term.map(Sym::arg)).collect();
        let mut inner = self.0.borrow_mut();
        inner.block.dots.push(terms);
        let index = inner.block.dots.len() as u32 - 1;
        drop(inner);
        self.push(Op::Dot(mode, index))
    }

    /// Multiply a matrix with a vector: set each of the four slots from `to` to
    /// the [`Self::dot`] of the vector from slot `vector` and a row. The matrix
    /// is in the 16 slots from `matrix`, the first column first.
    pub fn transform(&self, mode: FloatMode, matrix: usize, vector: usize, to: usize) {
        if !crate::TRANSFORMS {
            let row = |i| [0, 1, 2, 3].map(|j| [vector + j, matrix + 4 * j + i]);
            let result = [0, 1, 2, 3]
                .map(|i| self.dot(mode, &row(i).map(|term| term.map(|slot| self.get(slot)))));
            for (i, value) in result.into_iter().enumerate() {
                self.set(to + i, value);
            }
            return;
        }
        for first in [matrix, matrix + 4, matrix + 8, matrix + 12, vector, to] {
            self.settle(first..first + 4);
        }
        self.push(Op::Transform(
            mode,
            [matrix, vector, to].map(|slot| slot as u8),
        ));
        self.forget(to..to + 4);
    }

    /// Where to go if the next access cannot be done right: the core has to
    /// interpret from `pc`, having spent `cost` cycles. Name the start of the
    /// instruction, before it changed anything. This happens
    ///
    /// - if the [`crate::Machine`] refuses it;
    /// - before a store to the source of this very block, or after it if the
    ///   address is not in the region that holds code, but the machine finds
    ///   that it leads there. That one is repeated;
    /// - if the address is not a multiple of the width, unless `rounds`;
    /// - if `rounds` and a load misses every region, because then it is part of
    ///   something that the machine cannot be asked for.
    ///
    /// The last two are for accesses that name a region. For an address that is
    /// known already, the core has to check the last one itself.
    pub fn retry(&self, rounds: bool, pc: u32, cost: u32, last: Option<(usize, Sym<'_>)>) -> Retry {
        let leave = self.leave(Sym::Imm(pc), cost, last);
        self.interpret_there(cost);
        Retry { leave, rounds }
    }

    /// Change what an earlier [`Self::load`] takes if it hits this region.
    ///
    /// # Panics
    /// If that comes to more than an `i8` holds.
    pub fn charge(&self, load: Sym<'_>, region: usize, cycles: i8) {
        if let Sym::Val(_, id) = load {
            self.0.borrow_mut().slow_down(id, |op| {
                if let Op::Load(access, ..) = op
                    && let Some(extra) = &mut access.extra
                {
                    extra[region] = extra[region].checked_add(cycles).expect("few cycles");
                }
            });
        }
    }

    /// Fetch `word` of a line of the guest's instruction cache, and the rest of
    /// the line after it. That takes `cycles` unless the cache has it.
    ///
    /// The core keeps one word for each line, after the registers. It holds
    /// the tag plus the first word that is there, so leave room between tags.
    /// Small ones compare the fastest.
    ///
    /// # Panics
    /// If the layout has no such line.
    pub fn fetch(&self, line: usize, tag: u32, word: u8, cycles: u8) -> Fetch {
        assert!(line < self.0.borrow().lines, "no line {line}");
        let line = line as u16;
        self.push(Op::Fetch(Line {
            line,
            tag,
            word,
            cycles,
        }));
        Fetch(self.0.borrow().block.ops.len() as u32 - 1)
    }

    /// Have an earlier [`Self::fetch`] take longer if the line is not there.
    ///
    /// # Panics
    /// If that comes to more than 255 cycles.
    pub fn delay(&self, fetch: Fetch, more: u8) {
        self.0.borrow_mut().slow_down(fetch.0, |op| {
            if let Op::Fetch(line) = op {
                line.cycles = line.cycles.checked_add(more).expect("few cycles");
            }
        });
    }

    /// Read memory, extending the result with its sign if `signed`.
    pub fn load<'b>(&'b self, address: Sym<'b>, signed: bool, access: Access) -> Sym<'b> {
        self.check(access.retry);
        if let Some(leave) = access.always_fails(address) {
            return self.push(Op::Exit(leave));
        }
        self.push(Op::Load(access, address.arg(), signed))
    }

    /// Write the low bytes of `value` to memory.
    pub fn store(&self, address: Sym<'_>, value: Sym<'_>, access: Access) {
        self.check(access.retry);
        self.push(match access.always_fails(address) {
            Some(leave) => Op::Exit(leave),
            None => Op::Store(access, address.arg(), value.arg()),
        });
    }

    // Whether going there still finds registers as they were.
    fn check(&self, retry: Option<Retry>) {
        let mut inner = self.0.borrow_mut();
        if let Some(retry) = retry
            && inner.given > inner.since[retry.leave as usize]
        {
            inner.spoiled = true;
        }
    }

    /// Whether something can fail after a call changed registers, or got some
    /// that were changed after the point to go back to.
    pub(crate) fn is_spoiled(&self) -> bool {
        self.0.borrow().spoiled
    }

    /// Run [`crate::Machine::call`]. It must not use registers. If it has to,
    /// see [`Self::call_with`]. If it overwrites code, this block still goes on
    /// to its end, so end it here if it could overwrite what follows.
    pub fn call<'b>(&'b self, id: u32, arg: Sym<'b>, clock: u32) -> Sym<'b> {
        self.push(Op::Call {
            id,
            arg: arg.arg(),
            clock,
        })
    }

    /// The program will soon use what is at `address`. If that is in the first
    /// region, have the host fetch it, which changes nothing. Otherwise do as
    /// [`Self::call`] with the address, for the machine to do what the
    /// instruction does elsewhere. It is also asked about addresses that are not
    /// a multiple of 4. If [`crate::Layout::burst`] has the address, that can
    /// wait, and [`crate::Machine::receive`] can do it instead.
    ///
    /// # Panics
    /// When the block is compiled, if the layout has no region.
    pub fn prefetch(&self, id: u32, address: Sym<'_>, clock: u32) {
        self.push(Op::Prefetch {
            id,
            arg: address.arg(),
            clock,
        });
    }

    /// As [`Self::call`], for one that reads and changes registers of the
    /// machine. Name every slot that it does either to, but only those: the
    /// others stay in host registers. It need not change all of `changes`.
    pub fn call_with<'b>(
        &'b self,
        id: u32,
        arg: Sym<'b>,
        clock: u32,
        reads: &[usize],
        changes: &[usize],
    ) -> Sym<'b> {
        self.settle(reads.iter().chain(changes).copied());
        let result = self.call(id, arg, clock);
        self.forget(changes.iter().copied());
        result
    }

    // Bring slots up to date for something that uses them itself.
    fn settle(&self, slots: impl IntoIterator<Item = usize>) {
        for slot in slots {
            let current = self.0.borrow().slots[slot];
            if let (true, Some(value)) = (current.dirty, current.value) {
                self.push(Op::Put(slot as u8, value));
                let clean = Slot {
                    dirty: false,
                    ..current
                };
                let mut inner = self.0.borrow_mut();
                inner.change(slot, clean);
                inner.given = inner.given.max(current.since);
            }
        }
    }

    // Something else changed these.
    fn forget(&self, slots: impl IntoIterator<Item = usize>) {
        for slot in slots {
            let mut inner = self.0.borrow_mut();
            let unknown = Slot {
                value: None,
                dirty: false,
                changed: true,
                since: inner.changes + 1,
            };
            inner.change(slot, unknown);
            inner.changes += 1;
            inner.given = inner.changes;
        }
    }

    fn leave(&self, target: Sym<'_>, cost: u32, last: Option<(usize, Sym<'_>)>) -> u32 {
        let mut inner = self.0.borrow_mut();
        if let Some((slot, _)) = last {
            assert!(slot < inner.slots.len(), "no slot {slot}");
        }
        let Inner {
            block,
            slots,
            dirty,
            context,
            changes,
            since,
            ..
        } = &mut *inner;
        since.push(*changes);
        let context = *context;
        let start = block.writes.len() as u32;
        let mut rest = *dirty;
        while rest != 0 {
            let slot = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            let replaced = last.is_some_and(|(reg, _)| reg == slot);
            if let (false, Some(value)) = (replaced, slots[slot].value) {
                block.writes.push((slot as u8, value));
            }
        }
        if let Some((slot, value)) = last {
            block.writes.push((slot as u8, value.arg()));
        }
        block.leaves.push(Leave {
            target: target.arg(),
            context,
            cost,
            next: Next::Run,
            writes: (start, block.writes.len() as u32),
        });
        block.leaves.len() as u32 - 1
    }

    /// Go to the guest address `target` if `flag` is set, having spent `cost`
    /// cycles. `last` is written on this path only.
    pub fn exit_if(&self, flag: Flag<'_>, target: u32, cost: u32, last: Option<(usize, Sym<'_>)>) {
        match flag {
            Flag::Known(false) => {}
            Flag::Known(true) => self.exit(Sym::Imm(target), cost, last),
            Flag::Test(cond, a, b) => {
                let leave = self.leave_for(Sym::Imm(target), cost, last);
                self.push(Op::ExitIf(cond, a.arg(), b.arg(), leave));
            }
        }
    }

    /// If `flag` is set, have the core interpret the instruction at `pc`.
    pub fn interpret_if(&self, flag: Flag<'_>, pc: u32, cost: u32) {
        self.exit_if(flag, pc, cost, None);
        if !matches!(flag, Flag::Known(false)) {
            self.interpret_there(cost);
        }
    }

    /// If `flag` is set, go where an access does that cannot be done.
    pub(crate) fn retry_if(&self, flag: Flag<'_>, retry: Retry) {
        self.check(Some(retry));
        match flag {
            Flag::Known(false) => {}
            Flag::Known(true) => {
                self.push(Op::Exit(retry.leave));
            }
            Flag::Test(cond, a, b) => {
                self.push(Op::ExitIf(cond, a.arg(), b.arg(), retry.leave));
            }
        }
    }

    /// End the block, and have the core interpret the instruction at `pc`.
    pub fn interpret(&self, pc: u32, cost: u32, last: Option<(usize, Sym<'_>)>) {
        self.exit(Sym::Imm(pc), cost, last);
        self.interpret_there(cost);
    }

    // The core makes progress there, so getting to it can take no time.
    fn interpret_there(&self, cost: u32) {
        if let Some(leave) = self.0.borrow_mut().block.leaves.last_mut() {
            leave.cost = cost;
            leave.next = Next::Interpret;
        }
    }

    /// End the block and go on at the guest address `target`. If all of it took
    /// no time, the core interprets the instruction there.
    pub fn exit(&self, target: Sym<'_>, cost: u32, last: Option<(usize, Sym<'_>)>) {
        let leave = self.leave_for(target, cost, last);
        self.push(Op::Exit(leave));
    }

    fn leave_for(&self, target: Sym<'_>, cost: u32, last: Option<(usize, Sym<'_>)>) -> u32 {
        let leave = self.leave(target, cost, last);
        // Blocks that take no time could go round for ever.
        if cost == 0 {
            self.interpret_there(0);
        }
        leave
    }

    /// The context as of now. A block starts in its own.
    pub fn context(&self) -> u32 {
        self.0.borrow().context
    }

    /// Have whatever leaves the block from here on do so in another
    /// [context](At::context). If the new one is not known while recording,
    /// leave the instruction to the interpreter.
    pub fn set_context(&self, context: u32) {
        self.0.borrow_mut().context = context;
    }

    /// Whether the block has been left on every path.
    pub fn is_closed(&self) -> bool {
        matches!(self.0.borrow().block.ops.last(), Some(Op::Exit(_)))
    }

    /// The block depends on this memory, by offset into its [`crate::CodeMap`].
    /// Counts in whole words, so it covers those that `start` and `end` are in.
    pub fn source(&self, start: u32, end: u32) {
        if start >= end {
            return;
        }
        let (start, end) = (start & !3, end.next_multiple_of(4));
        let mut inner = self.0.borrow_mut();
        match inner.block.sources.last_mut() {
            // Guests with short instructions name each word more than once.
            Some(last) if last.0 <= start && end <= last.1 => {}
            Some(last) if last.1 == start => last.1 = end,
            _ => inner.block.sources.push((start, end)),
        }
    }

    /// A word beside the code that is not expected to change, by offset into
    /// the [`crate::CodeMap`], and what is there now. Use this rather than
    /// [`Self::source`] and the value itself: some programs keep variables
    /// there, and then the block reads it whenever it starts. So how long an
    /// instruction takes must not depend on whether its operands are known.
    ///
    /// # Panics
    /// If the offset is not that of a word.
    pub fn constant(&self, at: u32, value: u32) -> Sym<'_> {
        assert!(at.is_multiple_of(4), "constants are whole words");
        let mut inner = self.0.borrow_mut();
        let block = &mut inner.block;
        if !block.constants.contains(&at) {
            block.constants.push(at);
        }
        // They are the first operations, in the same order.
        if let Some(i) = block.read.iter().position(|&read| read == at) {
            return Sym::Val(self, i as u32);
        }
        drop(inner);
        self.source(at, at + 4);
        Sym::Imm(value)
    }

    /// Remember this point, in case what follows cannot be recorded. This is
    /// cheap enough to do before every instruction.
    pub fn mark(&self) -> Mark {
        let inner = self.0.borrow();
        Mark {
            context: inner.context,
            changes: inner.changes,
            ops: inner.block.ops.len(),
            leaves: inner.block.leaves.len(),
            writes: inner.block.writes.len(),
            undo: inner.undo.len(),
            slower: inner.slower.len(),
        }
    }

    /// Whether the context and every register are what they were then.
    pub(crate) fn is_unchanged_since(&self, mark: &Mark) -> bool {
        let inner = self.0.borrow();
        inner.changes == mark.changes && inner.context == mark.context
    }

    /// Forget everything since `mark`, except for the memory it came from.
    /// Marks from after it are no longer any use.
    pub fn rewind(&self, mark: Mark) {
        let mut inner = self.0.borrow_mut();
        inner.context = mark.context;
        inner.changes = mark.changes;
        inner.given = inner.given.min(mark.changes);
        inner.since.truncate(mark.leaves);
        inner.spoiled = false;
        while inner.slower.len() > mark.slower {
            if let Some((id, old)) = inner.slower.pop() {
                inner.block.ops[id] = old;
            }
        }
        inner.block.ops.truncate(mark.ops);
        inner.block.leaves.truncate(mark.leaves);
        inner.block.writes.truncate(mark.writes);
        while inner.undo.len() > mark.undo {
            if let Some((slot, old)) = inner.undo.pop() {
                inner.slots[usize::from(slot)] = old;
                inner.track(slot.into());
            }
        }
        inner.later.retain(|&id| (id as usize) < mark.ops);
    }

    fn defined(&self, id: u32) -> Op {
        self.0.borrow().block.ops[id as usize]
    }

    fn bin<'b>(&'b self, op: Bin, a: Sym<'b>, b: Sym<'b>) -> Sym<'b> {
        // Constants on the right, so that one shape reaches the generator.
        let commutes = matches!(op, Bin::Add | Bin::And | Bin::Or | Bin::Xor | Bin::Mul);
        let (a, b) = match (a, b) {
            (Sym::Imm(_), Sym::Val(..)) if commutes => (b, a),
            _ => (a, b),
        };
        if let Sym::Imm(n) = b {
            match (op, n) {
                (Bin::Add | Bin::Sub | Bin::Or | Bin::Xor, 0) => return a,
                (Bin::Shl | Bin::Shr | Bin::Sar, n) if n & 31 == 0 => return a,
                (Bin::And, 0) => return b,
                (Bin::And, u32::MAX) => return a,
                _ => {}
            }
            // Offsets from one register often arrive in two steps.
            if let (Bin::Add, Sym::Val(_, id)) = (op, a)
                && let Op::Bin(Bin::Add, base, Arg::Imm(m)) = self.defined(id)
            {
                let sum = m.wrapping_add(n);
                if sum == 0 {
                    return self.sym(base);
                }
                return self.push(Op::Bin(Bin::Add, base, Arg::Imm(sum)));
            }
        }
        if let (Bin::Sub, Sym::Imm(n)) = (op, b) {
            return self.bin(Bin::Add, a, Sym::Imm(n.wrapping_neg()));
        }
        self.push(Op::Bin(op, a.arg(), b.arg()))
    }

    fn sym(&self, arg: Arg) -> Sym<'_> {
        match arg {
            Arg::Val(id) => Sym::Val(self, id),
            Arg::Imm(n) => Sym::Imm(n),
        }
    }

    fn test<'b>(&'b self, cond: Cond, a: Sym<'b>, b: Sym<'b>) -> Flag<'b> {
        // A guest without flags compares, then branches on the result.
        if let (Cond::Eq | Cond::Ne, Sym::Val(_, id), Sym::Imm(0)) = (cond, a, b)
            && let Op::Test(inner, x, y) = self.defined(id)
        {
            let inner = if cond == Cond::Eq {
                inner.negate()
            } else {
                inner
            };
            return Flag::Test(inner, self.sym(x), self.sym(y));
        }
        Flag::Test(cond, a, b)
    }
}

/// A 32-bit value that generated code will compute, or a known constant.
#[derive(Clone, Copy)]
pub enum Sym<'b> {
    /// Known while recording.
    Imm(u32),
    /// Computed by the numbered operation.
    #[doc(hidden)]
    Val(&'b Builder, u32),
}

impl<'b> Sym<'b> {
    fn arg(self) -> Arg {
        match self {
            Self::Imm(n) => Arg::Imm(n),
            Self::Val(_, id) => Arg::Val(id),
        }
    }

    /// The constant, if this is one.
    #[must_use]
    pub fn known(self) -> Option<u32> {
        match self {
            Self::Imm(n) => Some(n),
            Self::Val(..) => None,
        }
    }

    fn builder(self, other: Self) -> Option<&'b Builder> {
        match (self, other) {
            (Self::Val(b, _), _) | (_, Self::Val(b, _)) => Some(b),
            _ => None,
        }
    }

    fn bin(self, op: Bin, rhs: Self, now: impl FnOnce(u32, u32) -> u32) -> Self {
        match (self, rhs) {
            (Self::Imm(a), Self::Imm(b)) => Self::Imm(now(a, b)),
            (a, b) => match a.builder(b) {
                Some(builder) => builder.bin(op, a, b),
                None => unreachable!("one operand is computed"),
            },
        }
    }

    fn test(self, cond: Cond, rhs: Self) -> Flag<'b> {
        match (self, rhs) {
            (Self::Imm(a), Self::Imm(b)) => Flag::Known(cond.test(a, b)),
            (a, b) => match a.builder(b) {
                Some(builder) => builder.test(cond, a, b),
                None => unreachable!("one operand is computed"),
            },
        }
    }
}

/// A condition that generated code will test, or a known one.
#[derive(Clone, Copy)]
pub enum Flag<'b> {
    /// Known while recording.
    Known(bool),
    /// Decided by a comparison.
    #[doc(hidden)]
    #[allow(private_interfaces, reason = "only this crate makes or reads it")]
    Test(Cond, Sym<'b>, Sym<'b>),
}

impl From<bool> for Flag<'_> {
    fn from(bit: bool) -> Self {
        Self::Known(bit)
    }
}

impl Not for Flag<'_> {
    type Output = Self;

    fn not(self) -> Self {
        match self {
            Self::Known(bit) => Self::Known(!bit),
            Self::Test(cond, a, b) => Self::Test(cond.negate(), a, b),
        }
    }
}

impl BitAnd for Sym<'_> {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        self.bin(Bin::And, rhs, |a, b| a & b)
    }
}

impl BitOr for Sym<'_> {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.bin(Bin::Or, rhs, |a, b| a | b)
    }
}

impl BitXor for Sym<'_> {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        self.bin(Bin::Xor, rhs, |a, b| a ^ b)
    }
}

impl<'b> Word for Sym<'b> {
    type Bits = u32;
    type Flag = Flag<'b>;

    fn constant(value: u32) -> Self {
        Self::Imm(value)
    }
    fn wrapping_add(self, rhs: Self) -> Self {
        self.bin(Bin::Add, rhs, u32::wrapping_add)
    }
    fn wrapping_sub(self, rhs: Self) -> Self {
        self.bin(Bin::Sub, rhs, u32::wrapping_sub)
    }
    fn wrapping_shl(self, count: u32) -> Self {
        self.shl(Self::Imm(count))
    }
    fn rotate_left(self, count: u32) -> Self {
        let count = count & 31;
        if count == 0 {
            return self;
        }
        self.shl(Self::Imm(count)) | self.shr(Self::Imm(32 - count))
    }
    fn is_zero(&self) -> Self::Flag {
        self.equals(Self::Imm(0))
    }
    fn high_bit(&self) -> Self::Flag {
        self.less_signed(Self::Imm(0))
    }
    fn carry_out(&self, rhs: &Self, mask: u32) -> Self::Flag {
        let mask = Self::Imm(mask);
        mask.wrapping_sub(*rhs & mask).less_unsigned(*self & mask)
    }
    fn add_with_carry(
        self,
        rhs: Self,
        carry: Self::Flag,
        mask: u32,
    ) -> (Self, Self::Flag, Self::Flag) {
        let carries = |a: Self, b: Self, mask: u32| {
            // Two additions, of which at most one carries.
            let first = a.carry_out(&b, mask);
            let second = a.wrapping_add(b).carry_out(&Self::from_flag(carry), mask);
            !(Self::from_flag(first) | Self::from_flag(second)).is_zero()
        };
        let value = self.wrapping_add(rhs).wrapping_add(Self::from_flag(carry));
        (
            value,
            carries(self, rhs, mask),
            carries(self, rhs, u32::MAX),
        )
    }
    fn sub_with_borrow(
        self,
        rhs: Self,
        borrow: Self::Flag,
        mask: u32,
    ) -> (Self, Self::Flag, Self::Flag) {
        let bit = Self::from_flag(borrow);
        let borrows = |mask: u32| {
            let (a, b) = (self & Self::Imm(mask), rhs & Self::Imm(mask));
            let first = Self::from_flag(a.less_unsigned(b));
            let second = Self::from_flag(a.wrapping_sub(b).less_unsigned(bit));
            !(first | second).is_zero()
        };
        (
            self.wrapping_sub(rhs).wrapping_sub(bit),
            borrows(mask),
            borrows(u32::MAX),
        )
    }
    fn overflowing_signed_add(self, rhs: Self) -> (Self, Self::Flag) {
        let sum = self.wrapping_add(rhs);
        (sum, ((self ^ sum) & (rhs ^ sum)).high_bit())
    }
    fn overflowing_signed_sub(self, rhs: Self) -> (Self, Self::Flag) {
        let diff = self.wrapping_sub(rhs);
        (diff, ((self ^ rhs) & (self ^ diff)).high_bit())
    }
}

impl<'b> Int for Sym<'b> {
    fn shl(self, count: Self) -> Self {
        self.bin(Bin::Shl, count, <u32 as Int>::shl)
    }
    fn shr(self, count: Self) -> Self {
        self.bin(Bin::Shr, count, <u32 as Int>::shr)
    }
    fn sar(self, count: Self) -> Self {
        self.bin(Bin::Sar, count, <u32 as Int>::sar)
    }
    fn not(self) -> Self {
        self ^ Self::Imm(u32::MAX)
    }
    fn equals(self, rhs: Self) -> Flag<'b> {
        self.test(Cond::Eq, rhs)
    }
    fn less_signed(self, rhs: Self) -> Flag<'b> {
        self.test(Cond::LtSigned, rhs)
    }
    fn less_unsigned(self, rhs: Self) -> Flag<'b> {
        self.test(Cond::LtUnsigned, rhs)
    }
    fn from_flag(flag: Flag<'b>) -> Self {
        match flag {
            Flag::Known(bit) => Self::Imm(u32::from(bit)),
            Flag::Test(cond, a, b) => match a.builder(b) {
                Some(builder) => builder.push(Op::Test(cond, a.arg(), b.arg())),
                None => unreachable!("a known test is folded"),
            },
        }
    }
    fn select(flag: Flag<'b>, yes: Self, no: Self) -> Self {
        match flag {
            Flag::Known(bit) => {
                if bit {
                    yes
                } else {
                    no
                }
            }
            Flag::Test(cond, a, b) => match a.builder(b) {
                Some(builder) => {
                    builder.push(Op::Select(cond, a.arg(), b.arg(), yes.arg(), no.arg()))
                }
                None => unreachable!("a known test is folded"),
            },
        }
    }
    fn multiply(self, rhs: Self, signed: bool) -> (Self, Self) {
        let high = if signed {
            Bin::MulHighSigned
        } else {
            Bin::MulHighUnsigned
        };
        (
            self.bin(Bin::Mul, rhs, u32::wrapping_mul),
            self.bin(high, rhs, |a, b| a.multiply(b, signed).1),
        )
    }
    fn divide(self, rhs: Self, signed: bool) -> (Self, Self) {
        let op = if signed {
            Bin::DivSigned
        } else {
            Bin::DivUnsigned
        };
        let quotient = self.bin(op, rhs, |a, b| a.divide(b, signed).0);
        let product = quotient.bin(Bin::Mul, rhs, u32::wrapping_mul);
        (quotient, self.wrapping_sub(product))
    }
}
