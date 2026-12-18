use std::marker::PhantomData;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TimeError {
    #[error("rate numerator and denominator must both be positive")]
    InvalidRate,
    #[error("fractional tick cannot be represented exactly")]
    Inexact,
    #[error("time value out of range")]
    Overflow,
}

/// A count in domain `D`. Use a distinct marker for each clock, even at equal rates.
///
/// ```compile_fail
/// use retroflux_time::{Ticks, Rate, Converter, Rounding};
/// enum Cpu {}
/// enum Audio {}
/// let c = Converter::new(Rate::<Cpu>::hz(100).unwrap(), Rate::<Audio>::hz(50).unwrap());
/// c.convert(Ticks::<Audio>::new(4), Rounding::Exact).unwrap();
/// ```
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticks<D>(u64, PhantomData<fn() -> D>);

impl<D> Ticks<D> {
    pub const fn new(count: u64) -> Self {
        Self(count, PhantomData)
    }

    pub const fn count(self) -> u64 {
        self.0
    }
}

/// Positive rational ticks per second, reduced to lowest terms.
#[derive(Debug, PartialEq, Eq)]
pub struct Rate<D> {
    numerator: u32,
    denominator: u32,
    domain: PhantomData<fn() -> D>,
}

impl<D> Rate<D> {
    pub fn hz(hz: u32) -> Result<Self, TimeError> {
        Self::new(hz, 1)
    }

    pub fn new(numerator: u32, denominator: u32) -> Result<Self, TimeError> {
        if numerator == 0 || denominator == 0 {
            return Err(TimeError::InvalidRate);
        }
        let divisor = gcd(numerator.into(), denominator.into()) as u32;
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
            domain: PhantomData,
        })
    }

    pub const fn ratio(self) -> (u32, u32) {
        (self.numerator, self.denominator)
    }
}

// Domain markers carry no state and need not be Copy.
impl<D> Copy for Ticks<D> {}
impl<D> Clone for Ticks<D> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<D> Copy for Rate<D> {}
impl<D> Clone for Rate<D> {
    fn clone(&self) -> Self {
        *self
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Exact,
    Floor,
    Ceil,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseChange {
    /// Discard any pending fraction of an output tick.
    Reset,
    /// Keep the fraction of an output tick, or fail without changing state.
    PreserveExact,
}

/// A per-consumer conversion ratio and pending fraction of one output tick.
///
/// ```
/// use retroflux_time::{Converter, Rate, Ticks};
/// enum Master {}
/// enum AudioFrame {}
/// let mut audio = Converter::new(Rate::<Master>::hz(10_000_000)?, Rate::<AudioFrame>::hz(48_000)?);
/// assert_eq!(audio.advance(Ticks::new(208))?.count(), 0);
/// assert_eq!(audio.advance(Ticks::new(1))?.count(), 1);
/// # Ok::<(), retroflux_time::TimeError>(())
/// ```
#[derive(Debug)]
pub struct Converter<S, D> {
    source: Rate<S>,
    target: Rate<D>,
    numerator: u64,
    denominator: u64,
    carry: u64,
}

impl<S, D> Clone for Converter<S, D> {
    fn clone(&self) -> Self {
        Self {
            source: self.source,
            target: self.target,
            numerator: self.numerator,
            denominator: self.denominator,
            carry: self.carry,
        }
    }
}

impl<S, D> Converter<S, D> {
    pub fn new(source: Rate<S>, target: Rate<D>) -> Self {
        // Each cross product fits u64; reducing also defines the phase grid.
        let n = u64::from(target.numerator) * u64::from(source.denominator);
        let d = u64::from(target.denominator) * u64::from(source.numerator);
        let divisor = gcd(n, d);
        Self {
            source,
            target,
            numerator: n / divisor,
            denominator: d / divisor,
            carry: 0,
        }
    }

    /// Resume the exact reduced phase grid emitted by `phase`. The caller
    /// must also verify that the rates belong to this configuration.
    pub fn resume(source: Rate<S>, target: Rate<D>, phase: (u64, u64)) -> Result<Self, TimeError> {
        let mut converter = Self::new(source, target);
        if phase.1 != converter.denominator || phase.0 >= phase.1 {
            return Err(TimeError::Inexact);
        }
        converter.carry = phase.0;
        Ok(converter)
    }

    pub fn rates(&self) -> (Rate<S>, Rate<D>) {
        (self.source, self.target)
    }

    /// Pending output ticks, as (numerator, denominator).
    pub fn phase(&self) -> (u64, u64) {
        (self.carry, self.denominator)
    }

    /// Convert from zero phase without reading or updating the carry.
    pub fn convert(&self, ticks: Ticks<S>, rounding: Rounding) -> Result<Ticks<D>, TimeError> {
        self.scale(ticks, 0, rounding).map(|(whole, _)| whole)
    }

    /// Consume a delta, returning newly completed output ticks. Errors leave phase untouched.
    pub fn advance(&mut self, delta: Ticks<S>) -> Result<Ticks<D>, TimeError> {
        let (whole, carry) = self.scale(delta, self.carry, Rounding::Floor)?;
        self.carry = carry;
        Ok(whole)
    }

    fn scale(
        &self,
        ticks: Ticks<S>,
        carry: u64,
        rounding: Rounding,
    ) -> Result<(Ticks<D>, u64), TimeError> {
        // Even u64::MAX squared plus u64::MAX fits in u128.
        let total = u128::from(ticks.count()) * u128::from(self.numerator) + u128::from(carry);
        let d = u128::from(self.denominator);
        let remainder = (total % d) as u64;
        let mut whole = total / d;
        if remainder != 0 {
            match rounding {
                Rounding::Exact => return Err(TimeError::Inexact),
                Rounding::Ceil => whole += 1,
                Rounding::Floor => (),
            }
        }
        Ok((
            Ticks::new(whole.try_into().map_err(|_| TimeError::Overflow)?),
            remainder,
        ))
    }

    /// Apply both new rates at the current boundary, after advancing the old interval.
    pub fn change_rates(
        &mut self,
        source: Rate<S>,
        target: Rate<D>,
        policy: PhaseChange,
    ) -> Result<(), TimeError> {
        let mut next = Self::new(source, target);
        if policy == PhaseChange::PreserveExact {
            let scaled = u128::from(self.carry) * u128::from(next.denominator);
            let d = u128::from(self.denominator);
            if !scaled.is_multiple_of(d) {
                return Err(TimeError::Inexact);
            }
            next.carry = (scaled / d) as u64;
        }
        *self = next;
        Ok(())
    }
}
