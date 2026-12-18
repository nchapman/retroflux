# From level changes to stereo samples

`retroflux-signal` is an optional, dependency-free helper for emulator cores.
A pulse edge, a DAC write or a change in a wavetable value can all change a
held level. The core decides **when** that happens and computes the new stereo
level, including any machine-specific nonlinear mixing. `Integrator` only
averages that signal over output sample intervals. It doesn't schedule events,
model a chip or change normal playback.

```rust
use retroflux_signal::Integrator;

// Ten ticks/second, four stereo frames/second. The first bin ends at tick 2.5.
let mut signal = Integrator::new(10, 4, [100, -100])?;
let mut frames = Vec::new();
// Change at 1; advance to 5 without changing the level again.
for (tick, level) in [(1, [0, 0]), (5, [0, 0])] {
    loop {
        let mut buffer = [[0; 2]; 1];
        let progress = signal.transition(tick, level, &mut buffer)?;
        frames.extend_from_slice(&buffer[..progress.written]);
        if progress.complete {
            break;
        }
    }
}
assert_eq!(frames, [[40, -40], [0, 0]]);
# Ok::<(), &'static str>(())
```

Use nondecreasing absolute `u64` ticks from reset. The old level applies up to
but not including the timestamp; a change exactly on a bin boundary affects
only the next bin. At equal timestamps the last level wins. To finish a video
frame, advance to its end with the current level. Keep the unfinished bin for
the next frame rather than padding it or rounding the frame's sample count.

## Units and precision

For positive integer rates `T` ticks/second and `S` stereo frames/second, one
tick spans `S` time units and one output bin spans `T` units. The position is
`tick * S` in `u128` at each completed transition. Each channel accumulates
`level * duration` in `i64`; a completed bin emits `area / T` rounded toward
zero. Only that final division loses precision. The time remainder
`position % T` and partial area survive arbitrary chunk boundaries.

Input and output use the same caller-defined `[left, right]` `i32` units.
Averages stay within the input range. There is no clipping, gain or conversion
to a host format. This is a box filter, not band-limited synthesis; fast edges
can alias.

## Backpressure and save states

Each call writes at most the supplied number of frames. An empty slice can
accept a change that finishes no bin. If `complete` is false, consume the
written frames and retry **the same event** with nonempty output space. The
integrator can pause between input ticks and still holds the old level.

Save all fields of `state()` alongside the generator state and any pending
event. Use `Integrator::restore` to resume; it checks rates, timestamp range
and area bounds, not whether the snapshot matches your machine. Don't replay
already delivered frames. To reset, construct a new integrator with the desired
rates and initial level. This discards any partial bin and starts at tick zero.
