//! Inspectable expressions for short, pure instruction computations.
//!
//! Enabled by `record` only. Recording allocates; direct [`Word`] arithmetic
//! does not. Keep input identities (not values) in the tree, then supply a
//! fresh, side-effect-free snapshot for each evaluation. Register dependencies
//! and bus accesses belong to the guest, not to the order of tree traversal.
//!
//! Keep each instruction small (at most 32 operations per evaluated output,
//! counting repeated uses of a subexpression: evaluation is not memoized). This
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

use crate::{Difference, Sum, Word};
use alloc::boxed::Box;
#[cfg(not(target_has_atomic = "ptr"))]
use alloc::rc::Rc as Shared;
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc as Shared;
use core::ops::{BitAnd, BitOr, BitXor, Not};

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
    /// Bitwise AND.
    And(Box<Self>, Box<Self>),
    /// Bitwise OR.
    Or(Box<Self>, Box<Self>),
    /// Bitwise XOR.
    Xor(Box<Self>, Box<Self>),
    /// Result of arithmetic with an incoming carry or borrow.
    Chain(Shared<Chain<T, I>>),
    /// Left shift with wrapping count.
    Shl(Box<Self>, u32),
    /// Rotate left.
    RotateLeft(Box<Self>, u32),
}

/// One arithmetic operation shared by the result and flags. The incoming bit can
/// itself be a predicate on a live operand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chain<T, I> {
    /// Left operand, right operand, carry in, low-bit mask.
    Add(Expr<T, I>, Expr<T, I>, Flag<T, I>, T),
    /// Left operand, right operand, borrow in, low-bit mask.
    Sub(Expr<T, I>, Expr<T, I>, Flag<T, I>, T),
}

impl<T: Word<Bits = T, Flag = bool> + Copy, I: Copy> Chain<T, I> {
    fn outputs(self) -> (Expr<T, I>, Flag<T, I>, Flag<T, I>) {
        // The result and both predicates refer to the same arithmetic;
        // never copy the full operand trees as a carry chain grows.
        let op = Shared::new(self);
        (
            Expr::Chain(op.clone()),
            Flag::Low(op.clone()),
            Flag::Full(op),
        )
    }

    fn eval(&self, read: impl Fn(I) -> T + Copy) -> (T, bool, bool) {
        match self {
            Self::Add(a, b, c, mask) => {
                a.eval(read)
                    .add_with_carry(b.eval(read), c.eval(read), *mask)
            }
            Self::Sub(a, b, c, mask) => {
                a.eval(read)
                    .sub_with_borrow(b.eval(read), c.eval(read), *mask)
            }
        }
    }
}

/// Predicates are separate from results: a backend can decline a trapping
/// operation without mistaking it for the same wrapping computation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Flag<T, I> {
    /// A fixed bit, e.g. no incoming carry.
    Constant(bool),
    /// Carry or borrow from the masked low bits.
    Low(Shared<Chain<T, I>>),
    /// Carry or borrow from the entire word.
    Full(Shared<Chain<T, I>>),
    /// Signed overflow including the incoming carry or borrow.
    Overflow(Shared<Chain<T, I>>),
    /// All bits clear.
    Zero(Expr<T, I>),
    /// Most significant bit set.
    HighBit(Expr<T, I>),
    /// Unsigned carry out of the masked low bits.
    Carry(Expr<T, I>, Expr<T, I>, T),
    /// Signed sum out of range.
    SignedAddOverflow(Expr<T, I>, Expr<T, I>),
    /// Signed difference out of range.
    SignedSubOverflow(Expr<T, I>, Expr<T, I>),
    /// Logical inversion of a predicate.
    Not(Box<Self>),
}

impl<T, I> From<bool> for Flag<T, I> {
    fn from(bit: bool) -> Self {
        Self::Constant(bit)
    }
}

impl<T, I> Not for Flag<T, I> {
    type Output = Self;

    fn not(self) -> Self {
        Self::Not(Box::new(self))
    }
}

macro_rules! binary {
    ($trait:ident, $method:ident, $node:ident) => {
        impl<T, I> $trait for Expr<T, I> {
            type Output = Self;
            fn $method(self, rhs: Self) -> Self {
                Self::$node(Box::new(self), Box::new(rhs))
            }
        }
    };
}
binary!(BitAnd, bitand, And);
binary!(BitOr, bitor, Or);
binary!(BitXor, bitxor, Xor);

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
    fn add_with_carry(
        self,
        rhs: Self,
        carry: Self::Flag,
        mask: T,
    ) -> (Self, Self::Flag, Self::Flag) {
        Chain::Add(self, rhs, carry, mask).outputs()
    }
    fn sub_with_borrow(
        self,
        rhs: Self,
        borrow: Self::Flag,
        mask: T,
    ) -> (Self, Self::Flag, Self::Flag) {
        Chain::Sub(self, rhs, borrow, mask).outputs()
    }
    // Record overflow as another output of the same operation. Expanding the
    // default sign-bit formulas would traverse the operands multiple times.
    fn add_flags(self, rhs: Self, carry: Self::Flag, mask: T) -> Sum<Self, Self::Flag> {
        let op = Shared::new(Chain::Add(self, rhs, carry, mask));
        Sum {
            value: Expr::Chain(op.clone()),
            low_carry: Flag::Low(op.clone()),
            carry: Flag::Full(op.clone()),
            overflow: Flag::Overflow(op),
        }
    }
    fn sub_flags(self, rhs: Self, borrow: Self::Flag, mask: T) -> Difference<Self, Self::Flag> {
        let op = Shared::new(Chain::Sub(self, rhs, borrow, mask));
        Difference {
            value: Expr::Chain(op.clone()),
            low_borrow: Flag::Low(op.clone()),
            borrow: Flag::Full(op.clone()),
            overflow: Flag::Overflow(op),
        }
    }
    fn overflowing_signed_add(self, rhs: Self) -> (Self, Self::Flag) {
        let overflow = Flag::SignedAddOverflow(self.clone(), rhs.clone());
        (self.wrapping_add(rhs), overflow)
    }
    fn overflowing_signed_sub(self, rhs: Self) -> (Self, Self::Flag) {
        let overflow = Flag::SignedSubOverflow(self.clone(), rhs.clone());
        (self.wrapping_sub(rhs), overflow)
    }
}

impl<T: Word<Bits = T, Flag = bool> + Copy, I: Copy> Expr<T, I> {
    /// Select a live status bit, counted from the least significant bit.
    /// Like wrapping shifts, the index is reduced modulo the operand width.
    /// This records a rotation and a high-bit test, not a new operation.
    ///
    /// ```
    /// use retroflux_cpu::record::Expr;
    /// let carry = Expr::<u8, _>::Input("flags").wrapping_bit(4);
    /// assert!(carry.eval(|_| 0x10));
    /// assert!(!carry.eval(|_| 0xe0));
    /// ```
    pub fn wrapping_bit(self, index: u32) -> Flag<T, I> {
        // Rotate right by index + 1 to put the selected bit at the top.
        let count = u32::MAX - index;
        Flag::HighBit(self.rotate_left(count))
    }

    /// Evaluate with current inputs. No values survive into the next call.
    pub fn eval(&self, read: impl Fn(I) -> T + Copy) -> T {
        match self {
            Self::Input(i) => read(*i),
            Self::Constant(n) => *n,
            Self::Add(a, b) => a.eval(read).wrapping_add(b.eval(read)),
            Self::Sub(a, b) => a.eval(read).wrapping_sub(b.eval(read)),
            Self::And(a, b) => a.eval(read) & b.eval(read),
            Self::Or(a, b) => a.eval(read) | b.eval(read),
            Self::Xor(a, b) => a.eval(read) ^ b.eval(read),
            Self::Chain(op) => op.eval(read).0,
            Self::Shl(x, n) => x.eval(read).wrapping_shl(*n),
            Self::RotateLeft(x, n) => x.eval(read).rotate_left(*n),
        }
    }
}

impl<T: Word<Bits = T, Flag = bool> + Copy, I: Copy> Flag<T, I> {
    /// Evaluate against the same input snapshot as the corresponding value.
    pub fn eval(&self, read: impl Fn(I) -> T + Copy) -> bool {
        match self {
            Self::Constant(bit) => *bit,
            Self::Low(op) => op.eval(read).1,
            Self::Full(op) => op.eval(read).2,
            Self::Overflow(op) => match &**op {
                Chain::Add(a, b, c, mask) => {
                    a.eval(read)
                        .add_flags(b.eval(read), c.eval(read), *mask)
                        .overflow
                }
                Chain::Sub(a, b, c, mask) => {
                    a.eval(read)
                        .sub_flags(b.eval(read), c.eval(read), *mask)
                        .overflow
                }
            },
            Self::Zero(x) => x.eval(read).is_zero(),
            Self::HighBit(x) => x.eval(read).high_bit(),
            Self::Carry(a, b, mask) => a.eval(read).carry_out(&b.eval(read), *mask),
            Self::SignedAddOverflow(a, b) => a.eval(read).overflowing_signed_add(b.eval(read)).1,
            Self::SignedSubOverflow(a, b) => a.eval(read).overflowing_signed_sub(b.eval(read)).1,
            Self::Not(flag) => !flag.eval(read),
        }
    }
}
