//! Finds where a recompiler and an interpreter disagree.
//!
//! Make random programs, run each with [`Lockstep`], and [`shrink`] one that
//! fails. That finds nearly everything before a game does.

use crate::{At, Builder, Compiler, Layout, Machine, Next, Patience};
use std::fmt::{self, Debug, Write as _};

/// A machine that can run a program in both ways.
pub trait Subject: Machine {
    /// What to compare. Leave out only what may differ.
    type State: PartialEq + Debug;

    /// Whether the machine spends time that blocks do not account for, with
    /// [`crate::Clock::charge`]. Only then may a block of an
    /// [`exact`](Layout::exact) layout end past the deadline.
    const CHARGES: bool = false;

    /// Deliver events due at `now`, returning where to run and the deadline
    /// for this run. Shorten it to the next event, but not to `now` or earlier.
    /// Both machines get the same arguments before each run, including the
    /// first. An instruction or an inexact block may have passed an event.
    fn events(&mut self, at: At, _now: u64, deadline: u64) -> (At, u64) {
        (at, deadline)
    }

    /// Interpret one instruction, or a branch together with its slot. Returns
    /// where to go on, and when. Some may take no time, but a program must not
    /// come back to the same place in no time: place and time are how both ways
    /// know that they are equally far.
    fn interpret(&mut self, at: At, now: u64) -> (At, u64);

    /// Record a block, as for [`Compiler::run`].
    fn record(&mut self, at: At, builder: &Builder);

    /// Everything that a program can change.
    fn state(&mut self) -> Self::State;
}

/// Runs programs in both ways at once.
pub struct Lockstep {
    compiler: Compiler,
}

/// Where they first disagreed.
#[derive(Debug)]
pub struct Mismatch {
    /// Both agreed here.
    pub from: (At, u64),
    /// What the interpreter made of it.
    pub expected: String,
    /// What generated code did.
    pub actual: String,
    /// Whether going through the recorded operations agreed, and only generated
    /// code does not. If not, the mistake is likely in what was recorded.
    pub only_generated: bool,
    /// The operations of the block at `from`, as recorded now. The mistake can
    /// also be in one that it went on to, or in one that has changed since.
    pub block: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (at, now) = self.from;
        writeln!(f, "after {at:x?} at cycle {now}")?;
        writeln!(f, "expected {}\n  actual {}", self.expected, self.actual)?;
        f.write_str(&self.block)
    }
}

// Longer than any instruction could go without taking time.
const MOST_STEPS: u32 = 1 << 16;

impl Lockstep {
    /// `None` if we cannot generate code for this host.
    #[must_use]
    pub fn new(layout: Layout) -> Option<Self> {
        Compiler::new(layout).map(|compiler| Self { compiler })
    }

    /// How much was compiled, over all programs. Check that it is not nothing.
    #[must_use]
    pub fn compiler(&self) -> &Compiler {
        &self.compiler
    }

    /// Run the program that `make` sets up for about so many cycles, and
    /// compare each time that generated code comes back. `seed` decides how
    /// often that is. Goes through recorded operations first, then through
    /// code for the same.
    ///
    /// A mistake can also end the process, or never return. So print what makes
    /// the program, such as a seed, before running it.
    ///
    /// # Errors
    /// If they disagree.
    ///
    /// # Panics
    /// If the program goes on and on without taking time, or [`Subject::events`]
    /// gives a deadline outside the proposed interval.
    pub fn run<S: Subject>(
        &mut self,
        make: impl Fn() -> S,
        at: impl Into<At>,
        cycles: u64,
        seed: u64,
    ) -> Result<(), Box<Mismatch>> {
        let at = at.into();
        let recorded = Patience {
            least: u32::MAX,
            most: u32::MAX,
            cycles: 1,
        };
        for (pass, patience) in [recorded, Patience::default(), Patience::NONE]
            .into_iter()
            .enumerate()
        {
            let (expected, mut actual) = (make(), make());
            self.compiler.set_patience(patience);
            self.compiler.clear(actual.parts().code_map);
            let result = self.compare(expected, actual, at, cycles, &mut Random::new(seed));
            result.map_err(|mut mismatch| {
                mismatch.only_generated = pass > 0;
                mismatch
            })?;
        }
        Ok(())
    }

    fn compare<S: Subject>(
        &mut self,
        mut expected: S,
        mut actual: S,
        at: At,
        cycles: u64,
        random: &mut Random,
    ) -> Result<(), Box<Mismatch>> {
        let mut here = (at, 0);
        let mut idle = 0;
        while here.1 < cycles {
            // Mostly a block or a few, and sometimes many.
            let most = [1, 8, 64, 1024][random.below(4) as usize];
            let until = here.1.saturating_add(1 + u64::from(random.below(most)));
            let plan = expected.events(here.0, here.1, until);
            let (at, deadline) = actual.events(here.0, here.1, until);
            if plan != (at, deadline) {
                return Err(Box::new(Mismatch {
                    from: here,
                    expected: format!("after events {:?} until cycle {}", plan.0, plan.1),
                    actual: format!("after events {at:?} until cycle {deadline}"),
                    only_generated: false,
                    block: String::new(),
                }));
            }
            assert!(
                here.1 < deadline && deadline <= until,
                "invalid deadline {deadline}"
            );
            let from = (at, here.1);
            let mut reference = from;
            let run = &mut |machine: &mut S, builder: &Builder| machine.record(from.0, builder);
            let left = self
                .compiler
                .run(&mut actual, from.0, from.1, deadline, run);
            here = (left.at(), left.now);
            let late = self.compiler.layout().exact && !S::CHARGES && left.now > deadline;
            if left.next != Next::Run {
                here = actual.interpret(here.0, here.1);
                for _ in 0..MOST_STEPS {
                    if left.next != Next::Finish || here.1 >= deadline {
                        break;
                    }
                    here = actual.interpret(here.0, here.1);
                }
            }
            idle = if here.1 > from.1 { 0 } else { idle + 1 };
            assert!(idle < 1000, "the program at {here:x?} takes no time");
            for _ in 0..MOST_STEPS {
                if reference.1 >= here.1 {
                    break;
                }
                reference = expected.interpret(reference.0, reference.1);
            }
            let first = reference;
            let mut states = (expected.state(), actual.state());
            // Generated code may have done more that takes no time, but not
            // once an exact deadline is there.
            let is_due = self.compiler.layout().exact && !S::CHARGES && here.1 >= deadline;
            if reference != here && !is_due {
                for _ in 0..MOST_STEPS {
                    if reference == here || reference.1 != here.1 {
                        break;
                    }
                    reference = expected.interpret(reference.0, reference.1);
                }
                if reference == here {
                    states.0 = expected.state();
                }
            }
            if late || reference != here || states.0 != states.1 {
                if reference != here {
                    reference = first;
                }
                let describe = |(at, now): (At, u64), state| {
                    let mut text = String::new();
                    // Writing to a string cannot fail.
                    let _ = write!(text, "{at:x?} at cycle {now}, {state:x?}");
                    text
                };
                let builder = Builder::for_layout(self.compiler.layout(), from.0);
                actual.record(from.0, &builder);
                let mut expected = describe(reference, states.0);
                if late {
                    expected.insert_str(0, &format!("an end by cycle {deadline}, "));
                }
                return Err(Box::new(Mismatch {
                    from,
                    expected,
                    actual: describe(here, states.1),
                    only_generated: false,
                    block: format!("{builder:?}"),
                }));
            }
        }
        Ok(())
    }
}

/// Replace as much of a program that fails with `nothing` as still leaves it
/// failing. Every instruction stays where it was. What is left can fail for
/// another reason, unless `fails` looks at that.
pub fn shrink<T: Clone + PartialEq>(
    mut program: Vec<T>,
    nothing: &T,
    mut fails: impl FnMut(&[T]) -> bool,
) -> Vec<T> {
    let mut size = program.len().div_ceil(2);
    while size > 0 {
        let mut any = false;
        for start in (0..program.len()).step_by(size) {
            let part = start..(start + size).min(program.len());
            if program[part.clone()].iter().all(|op| op == nothing) {
                continue;
            }
            let mut less = program.clone();
            less[part].fill(nothing.clone());
            if fails(&less) {
                (program, any) = (less, true);
            }
        }
        // What one leaves out can make another unnecessary.
        if !any || size > 1 {
            size /= 2;
        }
    }
    program
}

/// Numbers that are the same every time, for making programs.
#[derive(Clone, Debug)]
pub struct Random(pub(crate) u64);

impl Random {
    /// Each seed gives another sequence.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        // It would never leave zero.
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    /// Any number.
    #[allow(clippy::should_implement_trait, reason = "it never ends")]
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }

    /// One below `n`, which is not zero.
    pub fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }

    /// Often one that finds mistakes.
    pub fn value(&mut self) -> u32 {
        const ODD: [u32; 13] = [
            0,
            1,
            2,
            31,
            32,
            0xff,
            0x7fff,
            0x8000,
            0xffff_8000,
            0x7fff_ffff,
            0x8000_0000,
            0xffff_fffe,
            u32::MAX,
        ];
        let any = self.next();
        ODD.get(any as usize >> 8 & 31).copied().unwrap_or(any)
    }
}
