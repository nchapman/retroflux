//! Records a block one instruction at a time, so that a core only has to
//! describe each instruction.

use crate::{At, Builder, Flag, Mark, Retry, Sym};
use std::cell::Cell;

/// Where an instruction is in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// At this offset in the region that holds code. The whole instruction has
    /// to be in there. If it goes past the end, the source is unknown.
    Ram(u32),
    /// In memory that never changes, or only when the core calls
    /// [`crate::Compiler::clear`].
    Rom,
    /// Out of reach. The core has to interpret it.
    Unknown,
}

/// The instructions of a processor, for [`record`].
pub trait Guest {
    /// Where to find the instruction at `pc`.
    fn source(&self, pc: u32) -> Source;

    /// Record the instruction at `here.pc`: read it, decode it, and do to
    /// `builder` what it does.
    ///
    /// This can be asked for the same instruction twice in a row, or for ones
    /// that end up in no block. So keep what is known from one instruction to
    /// the next in the [context](Builder::context), and nowhere else.
    fn translate<'b>(&mut self, builder: &'b Builder, here: &Here<'b>) -> Step<'b>;
}

/// What an instruction amounts to.
pub struct Step<'b> {
    /// How long it is, in bytes. This has to be right even for an instruction
    /// that is left to the interpreter.
    pub size: u32,
    /// Cycles that it takes. Can be none, for example if it runs along with the
    /// one before.
    pub cost: u32,
    /// Where the program goes on.
    pub flow: Flow<'b>,
}

/// Where a program goes on after an instruction.
#[derive(Clone, Copy)]
pub enum Flow<'b> {
    /// At the next one.
    Next,
    /// At the next one, but in another block, for example because what follows
    /// depends on something that only running this one tells.
    End,
    /// Elsewhere if `taken`, which adds `more` cycles. With a `slot`, the
    /// instruction after this one still runs first.
    Branch {
        /// Whether it goes there.
        taken: Flag<'b>,
        /// Where to.
        target: u32,
        /// See above.
        more: u32,
        /// See above.
        slot: bool,
    },
    /// Elsewhere. `slot` is as for a branch.
    Jump {
        /// Where to.
        target: Sym<'b>,
        /// See above.
        slot: bool,
    },
    /// Whatever was recorded for this instruction does not count. The core
    /// interprets it. This is always right, so a new core can start with it
    /// for everything.
    Interpret,
}

/// The instruction to record.
pub struct Here<'b> {
    /// Its address.
    pub pc: u32,
    /// Cycles from the start of the block to that of the instruction, for
    /// [`crate::Access::clock`].
    pub clock: u32,
    /// Whether it is in the slot after a branch. The core interprets the branch
    /// again, not this one, if anything has to be interpreted.
    pub in_slot: bool,
    builder: &'b Builder,
    // Where to go to have the core interpret this, once something needs that.
    start: Mark,
    leave: Cell<Option<Retry>>,
}

impl<'b> Here<'b> {
    fn new(builder: &'b Builder, pc: u32, clock: u32) -> Self {
        Self {
            pc,
            clock,
            in_slot: false,
            builder,
            start: builder.mark(),
            leave: Cell::new(None),
        }
    }

    /// For [`crate::Access::retry`]: have the core interpret this instruction
    /// if an access cannot be done. All of it, so see [`crate::Access::retry`]
    /// if there is more than one. See [`Builder::retry`] for `rounds`.
    ///
    /// # Panics
    /// If the instruction changed a register or the context before it first
    /// asked for this or for [`Self::interpret_if`]. The interpreter would find
    /// it changed. [`record`] also panics if the instruction can fail after
    /// [`Builder::call_with`] changed registers.
    pub fn retry(&self, rounds: bool) -> Retry {
        let retry = self.leave.get().unwrap_or_else(|| {
            assert!(
                self.builder.is_unchanged_since(&self.start),
                "the instruction at {:#x} changed a register or its context before it could fail",
                self.pc
            );
            let retry = self.builder.retry(false, self.pc, self.clock, None);
            self.leave.set(Some(retry));
            retry
        });
        Retry { rounds, ..retry }
    }

    /// Have the core interpret this instruction if `flag` is set, for example
    /// because it raises an exception then.
    ///
    /// # Panics
    /// As [`Self::retry`].
    pub fn interpret_if(&self, flag: Flag<'b>) {
        if !matches!(flag, Flag::Known(false)) {
            self.builder.retry_if(flag, self.retry(false));
        }
    }
}

/// Record a block from `at`, of up to `most` instructions. Call this from the
/// `translate` argument of [`crate::Compiler::run`].
///
/// This suits a processor whose instructions finish one after another. One that
/// has to look ahead, as for load delays, can use the [`Builder`] itself.
pub fn record(guest: &mut impl Guest, builder: &Builder, at: At, most: u32) {
    let (mut pc, mut clock) = (at.pc, 0);
    for _ in 0..most.max(1) {
        let here = Here::new(builder, pc, clock);
        let Some(step) = translate(guest, &here) else {
            return stop(&here, at.pc);
        };
        assert!(
            !builder.is_spoiled() || matches!(step.flow, Flow::Interpret),
            "the instruction at {pc:#x} can fail after a call changed registers"
        );
        if builder.is_closed() {
            return;
        }
        if !matches!(step.flow, Flow::Interpret) {
            builder.starts_at(clock);
        }
        (pc, clock) = (pc.wrapping_add(step.size), clock + step.cost);
        match step.flow {
            Flow::Next => {}
            Flow::End => break,
            Flow::Interpret => return stop(&here, at.pc),
            Flow::Branch { slot: true, .. } | Flow::Jump { slot: true, .. } => {
                if with_slot(guest, &here).is_none() {
                    stop(&here, at.pc);
                }
                return;
            }
            flow => return leave(builder, flow, pc, clock),
        }
    }
    builder.exit(Sym::Imm(pc), clock, None);
}

// `None` if there is nothing to read there.
fn translate<'b>(guest: &mut impl Guest, here: &Here<'b>) -> Option<Step<'b>> {
    let source = guest.source(here.pc);
    if source == Source::Unknown {
        return None;
    }
    let step = guest.translate(here.builder, here);
    // Even if the core declines: this can change into one that it takes.
    if let Source::Ram(offset) = source {
        here.builder.source(offset, offset + step.size);
    }
    Some(step)
}

fn stop(here: &Here<'_>, start: u32) {
    here.builder.rewind(here.start);
    // A block that starts with it records nothing, which says the same.
    if here.pc != start || here.clock != 0 {
        here.builder.interpret(here.pc, here.clock, None);
    }
}

fn leave(builder: &Builder, flow: Flow<'_>, next: u32, clock: u32) {
    match flow {
        Flow::Branch {
            taken,
            target,
            more,
            ..
        } => {
            builder.exit_if(taken, target, clock + more, None);
            if !builder.is_closed() {
                builder.exit(Sym::Imm(next), clock, None);
            }
        }
        Flow::Jump { target, .. } => builder.exit(target, clock, None),
        _ => unreachable!("goes on in the same block"),
    }
}

// `None` if the core has to interpret both.
fn with_slot(guest: &mut impl Guest, first: &Here<'_>) -> Option<()> {
    let builder = first.builder;
    // Whatever fails in the slot has to find registers as they were before the
    // branch. Go back there to remember them.
    builder.rewind(first.start);
    let branch = Here::new(builder, first.pc, first.clock);
    branch.retry(false);
    let step = translate(guest, &branch)?;
    let mut slot = Here::new(
        builder,
        first.pc.wrapping_add(step.size),
        first.clock + step.cost,
    );
    slot.in_slot = true;
    slot.leave = branch.leave;
    let last = translate(guest, &slot)?;
    // A call in the slot can also have got what the branch changed.
    if !matches!(last.flow, Flow::Next) || builder.is_spoiled() {
        return None;
    }
    // It may have found that it always fails.
    if !builder.is_closed() {
        let next = slot.pc.wrapping_add(last.size);
        leave(builder, step.flow, next, slot.clock + last.cost);
    }
    Some(())
}
