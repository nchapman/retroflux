//! Inspectable expressions for short, pure instruction computations.
//!
//! Enabled by `record` only. Recording allocates; direct [`Word`] arithmetic
//! does not. Keep input identities (not values) in the tree, then supply a
//! fresh, side-effect-free snapshot for each evaluation. Register dependencies
//! and bus accesses belong to the guest, not to the order of tree traversal.
//!
//! Use one shallow tree per instruction (at most 32 nested operations). This
//! is a caller-side limit, not a checked input format. Evaluation, cloning
//! and destruction recurse; never build depth from untrusted guest input
//! or chain trees across instructions.
//!
//! ```
//! use retroflux_cpu::{Word, record::Expr};
//! fn decrement<W: Word<Bits = u8>>(x: W) -> W {
//!     x.wrapping_sub(W::constant(1))
//! }
//! let plan = decrement(Expr::Input(0));
//! assert_eq!(plan.eval(|i| [0][i]), decrement(0));
//! assert_eq!(plan.eval(|i| [7][i]), decrement(7));
//! ```

use crate::Word;
use alloc::boxed::Box;

/// Arithmetic on `T`-wide words with guest-chosen input identifiers `I`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr<T, I> {
    /// Late-bound operand, such as a register number.
    Input(I),
    /// An already-decoded immediate.
    Constant(T),
    /// Modular sum.
    Add(Box<Self>, Box<Self>),
    /// Modular difference.
    Sub(Box<Self>, Box<Self>),
    /// Left shift with wrapping count.
    Shl(Box<Self>, u32),
    /// Rotate left.
    RotateLeft(Box<Self>, u32),
}

/// Predicates are separate from results: a backend can decline a trapping
/// operation without mistaking it for the same wrapping computation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Flag<T, I> {
    /// All bits clear.
    Zero(Expr<T, I>),
    /// Most significant bit set.
    HighBit(Expr<T, I>),
    /// Unsigned carry out of the masked low bits.
    Carry(Expr<T, I>, Expr<T, I>, T),
    /// Signed sum out of range.
    SignedOverflow(Expr<T, I>, Expr<T, I>),
}

impl<T: Word<Bits = T, Flag = bool> + Copy, I: Copy> Word for Expr<T, I> {
    type Bits = T;
    type Flag = Flag<T, I>;

    fn constant(value: T) -> Self {
        Self::Constant(value)
    }
    fn wrapping_add(self, rhs: Self) -> Self {
        Self::Add(Box::new(self), Box::new(rhs))
    }
    fn wrapping_sub(self, rhs: Self) -> Self {
        Self::Sub(Box::new(self), Box::new(rhs))
    }
    fn wrapping_shl(self, count: u32) -> Self {
        Self::Shl(Box::new(self), count)
    }
    fn rotate_left(self, count: u32) -> Self {
        Self::RotateLeft(Box::new(self), count)
    }
    fn is_zero(&self) -> Self::Flag {
        Flag::Zero(self.clone())
    }
    fn high_bit(&self) -> Self::Flag {
        Flag::HighBit(self.clone())
    }
    fn carry_out(&self, rhs: &Self, mask: T) -> Self::Flag {
        Flag::Carry(self.clone(), rhs.clone(), mask)
    }
    fn overflowing_signed_add(self, rhs: Self) -> (Self, Self::Flag) {
        let overflow = Flag::SignedOverflow(self.clone(), rhs.clone());
        (self.wrapping_add(rhs), overflow)
    }
}

impl<T: Word<Bits = T, Flag = bool> + Copy, I: Copy> Expr<T, I> {
    /// Evaluate with current inputs. No values survive into the next call.
    pub fn eval(&self, read: impl Fn(I) -> T + Copy) -> T {
        match self {
            Self::Input(i) => read(*i),
            Self::Constant(n) => *n,
            Self::Add(a, b) => a.eval(read).wrapping_add(b.eval(read)),
            Self::Sub(a, b) => a.eval(read).wrapping_sub(b.eval(read)),
            Self::Shl(x, n) => x.eval(read).wrapping_shl(*n),
            Self::RotateLeft(x, n) => x.eval(read).rotate_left(*n),
        }
    }
}

impl<T: Word<Bits = T, Flag = bool> + Copy, I: Copy> Flag<T, I> {
    /// Evaluate against the same input snapshot as the corresponding value.
    pub fn eval(&self, read: impl Fn(I) -> T + Copy) -> bool {
        match self {
            Self::Zero(x) => x.eval(read).is_zero(),
            Self::HighBit(x) => x.eval(read).high_bit(),
            Self::Carry(a, b, mask) => a.eval(read).carry_out(&b.eval(read), *mask),
            Self::SignedOverflow(a, b) => a.eval(read).overflowing_signed_add(b.eval(read)).1,
        }
    }
}
