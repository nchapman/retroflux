//! Fixed-width arithmetic, independent of registers, timing and fault handling.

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
pub trait Word: Sized {
    /// The bit pattern of an immediate at this width.
    type Bits;
    /// A one-bit result, such as carry or signed overflow.
    type Flag;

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
    /// Return the wrapped sum and **signed** two's-complement overflow.
    fn overflowing_signed_add(self, rhs: Self) -> (Self, Self::Flag);
}

macro_rules! integer {
    ($bits:ty, $signed:ty) => {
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
            fn overflowing_signed_add(self, rhs: Self) -> (Self, bool) {
                let (sum, overflow) = (self as $signed).overflowing_add(rhs as $signed);
                (sum as Self, overflow)
            }
        }
    };
}

integer!(u8, i8);
integer!(u16, i16);
integer!(u32, i32);
