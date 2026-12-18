use crate::{Converter, PhaseChange, Rate, Ticks, TimeError};

/// Signed nanoseconds relative to 1970-01-01 00:00:00 UTC, ignoring leap seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixNanos(pub i128);

/// Reading the clock never advances emulated time.
pub trait WallClock {
    fn now(&self) -> UnixNanos;
}

#[derive(Clone, Copy, Debug)]
pub struct FixedClock(pub UnixNanos);

impl WallClock for FixedClock {
    fn now(&self) -> UnixNanos {
        self.0
    }
}

#[derive(Debug)]
enum Nanosecond {}

/// A caller-supplied epoch advanced only by explicit clock deltas.
#[derive(Debug)]
pub struct EmulatedClock<S> {
    now: UnixNanos,
    nanos: Converter<S, Nanosecond>,
}

impl<S> EmulatedClock<S> {
    pub fn new(epoch: UnixNanos, rate: Rate<S>) -> Self {
        Self {
            now: epoch,
            nanos: Converter::new(rate, Rate::hz(1_000_000_000).unwrap()),
        }
    }

    /// The delta must fit in u64 whole nanoseconds. On error nothing advances.
    pub fn advance(&mut self, delta: Ticks<S>) -> Result<(), TimeError> {
        let mut nanos = self.nanos.clone();
        let elapsed = nanos.advance(delta)?.count();
        self.now.0 = self
            .now
            .0
            .checked_add(i128::from(elapsed))
            .ok_or(TimeError::Overflow)?;
        self.nanos = nanos;
        Ok(())
    }

    pub fn change_rate(&mut self, rate: Rate<S>, policy: PhaseChange) -> Result<(), TimeError> {
        self.nanos.change_rates(rate, self.nanos.rates().1, policy)
    }
}

impl<S> WallClock for EmulatedClock<S> {
    fn now(&self) -> UnixNanos {
        self.now
    }
}

/// Explicitly nondeterministic. System time can move backwards.
#[cfg(feature = "host-clock")]
#[derive(Clone, Copy, Debug)]
pub struct HostClock;

#[cfg(feature = "host-clock")]
impl WallClock for HostClock {
    fn now(&self) -> UnixNanos {
        use std::time::{SystemTime, UNIX_EPOCH};
        // Duration's u64 seconds always fit in i128 nanoseconds.
        UnixNanos(match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        })
    }
}
