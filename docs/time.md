# Clock domains and repeatable external inputs

`retroflux-time` is an optional Rust library. Add a path dependency on
`crates/retroflux-time` from the consuming crate. The SDK also exposes a wall clock
service, separate from the machine's emulated time.

## Convert elapsed ticks, not calls

Give every domain a marker and state what one tick means. Pass the master
rate along with tick counts: a count alone doesn't specify elapsed time.
Here the master ticks at 10 MHz, and an audio tick is **one sample frame**,
not one scalar channel sample. The peripheral counts its own clock edges.

```rust
use retroflux_time::{Converter, Rate, Rounding, Ticks};

fn main() -> Result<(), retroflux_time::TimeError> {
    #[derive(Debug, PartialEq, Eq)]
    enum Master {}
    enum AudioFrame {}
    enum Peripheral {}

    let master = Rate::<Master>::hz(10_000_000)?;
    let mut audio = Converter::new(master, Rate::<AudioFrame>::hz(48_000)?);
    let mut port = Converter::new(master, Rate::<Peripheral>::hz(1_000_000)?);

    let delta = Ticks::<Master>::new(208);
    assert_eq!(audio.advance(delta)?.count(), 0);
    assert_eq!(port.advance(delta)?.count(), 20);
    assert_eq!(audio.advance(Ticks::new(1))?.count(), 1);
    // The port need not run at the same boundaries as audio.
    assert_eq!(port.advance(Ticks::new(2))?.count(), 1);
    assert_eq!(audio.convert(Ticks::new(625), Rounding::Exact)?.count(), 3);
    Ok(())
}
```

- `Rate::new(n, d)` means `n / d` ticks per second, with positive `u32`
  components. `ratio()` returns the reduced pair. For example, use
  `Rate::new(60_000, 1_001)` instead of rounding a refresh rate to 60 Hz.
- `convert` computes `ticks × target rate / source rate` from zero phase.
  Choose `Exact` to reject fractional ticks, `Floor` for completed ticks or
  `Ceil` for a boundary no earlier than the requested duration.
- `advance` takes a **delta**, not a cumulative position. It retains the
  remainder, so splitting an interval doesn't lose ticks. Keep a converter
  per consumer. Save `rates()` (or a fixed configuration identity) and `phase()`
  across checkpoints. `Converter::resume` rejects a mismatched phase grid
  or carry outside that grid. Repeatedly flooring
  a fresh conversion instead would lose all the audio in 208-tick chunks.
- Counts are `u64`; products use `u128`. An unrepresentable whole result
  returns `TimeError::Overflow` without consuming the interval.

At a rate change, advance the old interval first. Call `change_rates` on
**each affected converter** before advancing the next interval. Choose
`PhaseChange::Reset` to discard the fraction or `PreserveExact` to keep
that fraction of an output tick (not a duration in seconds). For example,
a half tick fits a new grid of quarters but not thirds. In the latter case,
`TimeError::Inexact` leaves both rates and phase unchanged. If several
consumers must change together, try the changes on clones before replacing
any live state. Record the boundary, rates and policy for replay.

For example, with a 100 Hz source and 10 Hz target, one input tick leaves
1/10 of an output tick pending (10 ms). Changing the target to 5 Hz with
`PreserveExact` retains 2/20 of a tick, now **20 ms**. If the device must
preserve elapsed time instead, track the pending duration in the source
domain. `Reset` discards that duration; it doesn't preserve it either.

## Control external observations

Inject a `WallClock` when a device needs a calendar reading. `UnixNanos` is
signed nanoseconds since the Unix epoch. `FixedClock` always returns its
supplied timestamp. `EmulatedClock` starts at a supplied epoch and advances
only on explicit deltas, carrying sub-nanosecond fractions. Each delta must
fit in `u64` whole nanoseconds. Use `change_rate` at clock boundaries.
The optional `host-clock` feature exposes `HostClock`; reading it explicitly
uses system time, which can go backwards. Never substitute it on replay.

An SDK embedder can pass a shared source to a load:

```rust
use retroflux_sdk::{Content, FixedClock, Load, SessionClock, UnixNanos};

let clock = SessionClock::new(FixedClock(UnixNanos(1_700_000_000_000_000_000)));
let load = Load::content(Content::None).clock(&clock);
```

The core reads `config.clock()` at construction and `frame.clock()` during
execution. `unix_seconds()?` rejects dates before 1970. The default is system
time, read only on request. The session retains the source; a reset or snapshot
restore doesn't rewind it. Neither libretro nor a Lab workload conveys this
injection. Use a core's deterministic clock mode for exported replay.

Use `SeededBytes` for reproducible test data, not security. The same seed
produces the same SplitMix64 byte stream regardless of read sizes. To
reproduce actual external readings, capture each request and response in
order instead. Use keys that identify the observation, including a tick,
channel or requested byte count where relevant.

```rust
use retroflux_time::{EmulatedClock, Rate, Replay, SeededBytes, Ticks, UnixNanos, WallClock};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Debug, PartialEq, Eq)]
    enum Master {}
    let at = Ticks::<Master>::new(3);
    let mut rtc = EmulatedClock::new(UnixNanos(0), Rate::<Master>::hz(3)?);
    rtc.advance(at)?;
    let mut bytes = [0; 4];
    SeededBytes::new(42).fill(&mut bytes);
    let samples = [((at, "sensor"), (rtc.now(), bytes))];

    let mut replay = Replay::new(&samples);
    let (time, data) = replay.read(&(at, "sensor"))?;
    assert_eq!(*time, UnixNanos(1_000_000_000));
    assert_eq!(*data, bytes);
    replay.finish()?;
    Ok(())
}
```

`Replay` borrows your slice; it doesn't prescribe a file format. Every read
must match the next key. A mismatch or extra read fails permanently at that
zero-based index. Always call `finish()` to catch omitted reads too. No
fallback values, clock reads or random draws occur on error.
