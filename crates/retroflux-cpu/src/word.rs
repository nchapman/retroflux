//! Fixed-width arithmetic, independent of registers, timing and fault handling.

use core::ops::{BitAnd, BitOr, BitXor, Not};

/// Binary addition before the guest packs or preserves status bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sum<W, F> {
    /// Wrapped result.
    pub value: W,
    /// Carry out of the selected low bits.
    pub low_carry: F,
    /// Carry out of the full word.
    pub carry: F,
    /// Signed two's-complement overflow, including the incoming bit.
    pub overflow: F,
}

/// Binary subtraction. Architectures whose carry means *no borrow*
/// invert the input and output at the status-register boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Difference<W, F> {
    /// Wrapped result.
    pub value: W,
    /// Borrow from above the selected low bits.
    pub low_borrow: F,
    /// Unsigned underflow of the full word.
    pub borrow: F,
    /// Signed two's-complement overflow, including the incoming bit.
    pub overflow: F,
}

/// An unsigned guest bit pattern, concrete or symbolic.
///
/// Prefer ordinary primitive integers for direct execution. Abstract only the
/// arithmetic that also needs to run on a recorder. In particular, a flag is
/// not necessarily a `bool`: the guest decides what to do with it at writeback.
///
/// ```
/// use retroflux_cpu::Word;
///
/// fn rotate<W: Word>(x: W) -> (W, W::Flag) {
///     let carry = x.high_bit();
///     (x.rotate_left(1), carry)
/// }
/// assert_eq!(rotate(0x81_u8), (3, true));
/// assert_eq!(rotate(0x81_u32), (0x102, false));
/// ```
pub trait Word:
    Sized + BitAnd<Output = Self> + BitOr<Output = Self> + BitXor<Output = Self>
{
    /// The bit pattern of an immediate at this width.
    type Bits;
    /// A one-bit result, such as carry or signed overflow.
    type Flag: From<bool> + Not<Output = Self::Flag>;

    /// Lift an immediate without reading machine state.
    fn constant(value: Self::Bits) -> Self;
    /// Add modulo the word width.
    fn wrapping_add(self, rhs: Self) -> Self;
    /// Subtract modulo the word width.
    fn wrapping_sub(self, rhs: Self) -> Self;
    /// Left shift with the count reduced modulo the word width.
    fn wrapping_shl(self, count: u32) -> Self;
    /// Rotate with the count reduced modulo the word width.
    fn rotate_left(self, count: u32) -> Self;
    /// Test the entire result, not just the low byte.
    fn is_zero(&self) -> Self::Flag;
    /// Test the most significant bit.
    fn high_bit(&self) -> Self::Flag;
    /// Is the mathematical sum of the two masked inputs greater than `mask`?
    /// Use a contiguous low-bit mask to test unsigned carry.
    /// For example `0x0f` tests carry out of bit 3, `0xff` out of bit 7.
    fn carry_out(&self, rhs: &Self, mask: Self::Bits) -> Self::Flag;
    /// Add including one incoming bit. Return (result, carry out of the
    /// masked low bits, carry out of the whole word). The guest chooses
    /// the mask, e.g. `0x0f` for a nibble. Neither carry loses the input
    /// bit when the right operand is already maximal.
    fn add_with_carry(
        self,
        rhs: Self,
        carry: Self::Flag,
        mask: Self::Bits,
    ) -> (Self, Self::Flag, Self::Flag);
    /// Like [`Word::add_with_carry`], but subtract the operand and incoming
    /// bit and return unsigned borrows (true on underflow).
    fn sub_with_borrow(
        self,
        rhs: Self,
        borrow: Self::Flag,
        mask: Self::Bits,
    ) -> (Self, Self::Flag, Self::Flag);
    /// Like [`Word::add_with_carry`], with signed overflow as well.
    /// Use zero for the low mask when only full-width flags matter.
    ///
    /// ```
    /// use retroflux_cpu::Word;
    /// let sum = 127u8.add_flags(0, true, 15);
    /// assert!(sum.overflow && sum.low_carry && !sum.carry);
    /// assert_eq!(sum.value, 128);
    /// ```
    fn add_flags(self, rhs: Self, carry: Self::Flag, mask: Self::Bits) -> Sum<Self, Self::Flag>
    where
        Self: Clone,
    {
        let (value, low_carry, carry) = self.clone().add_with_carry(rhs.clone(), carry, mask);
        // Both inputs must differ in sign from the wrapped result.
        let overflow = ((self ^ value.clone()) & (rhs ^ value.clone())).high_bit();
        Sum {
            value,
            low_carry,
            carry,
            overflow,
        }
    }

    /// Like [`Word::sub_with_borrow`], with signed overflow as well.
    /// Pass a borrow, not a no-borrow flag. Invert a no-borrow carry at
    /// both boundaries; the same code works for recorded predicates.
    ///
    /// ```
    /// use retroflux_cpu::Word;
    /// fn sbc<W: Word<Bits = u8> + Clone>(a: W, b: W, carry: W::Flag) -> (W, W::Flag) {
    ///     let diff = a.sub_flags(b, !carry, 0);
    ///     (diff.value, !diff.borrow)
    /// }
    /// assert_eq!(sbc(1u8, 1, true), (0, true));
    /// assert_eq!(sbc(1u8, 1, false), (255, false));
    /// ```
    fn sub_flags(
        self,
        rhs: Self,
        borrow: Self::Flag,
        mask: Self::Bits,
    ) -> Difference<Self, Self::Flag>
    where
        Self: Clone,
    {
        let (value, low_borrow, borrow) = self.clone().sub_with_borrow(rhs.clone(), borrow, mask);
        let overflow = ((self.clone() ^ rhs) & (self ^ value.clone())).high_bit();
        Difference {
            value,
            low_borrow,
            borrow,
            overflow,
        }
    }

    /// Return the wrapped sum and **signed** two's-complement overflow.
    fn overflowing_signed_add(self, rhs: Self) -> (Self, Self::Flag);
    /// Return the wrapped difference and **signed** two's-complement overflow.
    fn overflowing_signed_sub(self, rhs: Self) -> (Self, Self::Flag);
}

macro_rules! integer {
    ($bits:ty, $signed:ty, $wide:ty) => {
        impl Word for $bits {
            type Bits = Self;
            type Flag = bool;

            fn constant(value: Self) -> Self {
                value
            }
            fn wrapping_add(self, rhs: Self) -> Self {
                self.wrapping_add(rhs)
            }
            fn wrapping_sub(self, rhs: Self) -> Self {
                self.wrapping_sub(rhs)
            }
            fn wrapping_shl(self, count: u32) -> Self {
                self.wrapping_shl(count)
            }
            fn rotate_left(self, count: u32) -> Self {
                self.rotate_left(count)
            }
            fn is_zero(&self) -> bool {
                *self == 0
            }
            fn high_bit(&self) -> bool {
                (*self as $signed) < 0
            }
            fn carry_out(&self, rhs: &Self, mask: Self) -> bool {
                // Compare against the available headroom, even at full width.
                (*self & mask) > mask - (*rhs & mask)
            }
            fn add_with_carry(self, rhs: Self, carry: bool, mask: Self) -> (Self, bool, bool) {
                let sum = self as $wide + rhs as $wide + carry as $wide;
                let low = (self & mask) as $wide + (rhs & mask) as $wide + carry as $wide;
                (sum as Self, low > mask as $wide, sum > Self::MAX as $wide)
            }
            fn sub_with_borrow(self, rhs: Self, borrow: bool, mask: Self) -> (Self, bool, bool) {
                let (diff, full) = self.borrowing_sub(rhs, borrow);
                let (_, low) = (self & mask).borrowing_sub(rhs & mask, borrow);
                (diff, low, full)
            }
            fn overflowing_signed_add(self, rhs: Self) -> (Self, bool) {
                let (sum, overflow) = (self as $signed).overflowing_add(rhs as $signed);
                (sum as Self, overflow)
            }
            fn overflowing_signed_sub(self, rhs: Self) -> (Self, bool) {
                let (diff, overflow) = (self as $signed).overflowing_sub(rhs as $signed);
                (diff as Self, overflow)
            }
        }
    };
}

integer!(u8, i8, u16);
integer!(u16, i16, u32);
integer!(u32, i32, u64);
