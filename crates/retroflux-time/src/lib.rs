//! Opt-in clock conversion and repeatable external inputs. See `docs/time.md`.

mod clock;
mod input;
mod wall;

pub use clock::{Converter, PhaseChange, Rate, Rounding, Ticks, TimeError};
pub use input::{Replay, ReplayError, SeededBytes};
#[cfg(feature = "host-clock")]
pub use wall::HostClock;
pub use wall::{EmulatedClock, FixedClock, UnixNanos, WallClock};
