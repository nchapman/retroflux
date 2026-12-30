# Emulated time and SDK session clocks

Use the machine's clocks to decide when a device runs. Use the SDK's session
clock only when the guest needs an external calendar reading. Pausing the
host, running faster than real time or restoring a snapshot can make these
two notions of time diverge.

## Track emulated time

Define the unit and origin of each counter. When converting between clocks,
advance by elapsed ticks and keep the fractional remainder for the next
interval. For example, the [Lamp example](../crates/retroflux-test-host/examples/lamp.rs)
runs a 150 Hz oscillator at 60 refreshes per second. Each refresh adds five
half-edges, so the oscillator advances by two whole edges, then three.
Rounding down on every refresh would lose one edge every two refreshes.

Save the remainder alongside the counter so restoring a snapshot reproduces
the next edge. At a rate change, finish the old interval at its old rate,
then preserve or reset the pending fraction according to the device's rules.
For [timelines](timelines.md), express all boundaries on a common clock and
record each rate change where it takes effect.

## Control external observations

A native SDK embedder can supply a fixed reading for repeatable tests:

```rust
use retroflux_sdk::{Content, FixedClock, Load, SessionClock, UnixNanos};

let clock = SessionClock::new(FixedClock(UnixNanos(1_700_000_000_000_000_000)));
let load = Load::content(Content::None).clock(&clock);
```

The core reads `config.clock()` at construction and `frame.clock()` during
execution. Import `retroflux_sdk::WallClock` to call `now()` for signed
nanoseconds relative to the Unix epoch, or use `unix_seconds()?` for whole
seconds. The latter rejects pre-epoch readings and values outside `u64`.
Without an injected source, each request reads system time, which can move
backwards.

For changing readings, pass a `WallClock + Send + Sync + 'static` source to
`SessionClock::new`. The session shares that source with the load. Reset and
snapshot restore don't rewind it. For repeatable replay, control the readings
explicitly or derive the guest calendar from a fixed epoch and saved emulated
time. Neither libretro nor a Lab workload conveys the SDK injection. Use the
core's deterministic clock mode for exported replay.
