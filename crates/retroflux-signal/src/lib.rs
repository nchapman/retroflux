#![doc = include_str!("../../../docs/signal.md")]

/// A checkpoint, including the rate configuration and any partial output bin.
/// Stereo pairs are `[left, right]` in caller-defined integer units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub ticks_per_second: u32,
    pub samples_per_second: u32,
    /// Elapsed time in units of 1 / samples_per_second of one input tick.
    pub position: u128,
    /// Integrated level times elapsed units in the unfinished bin.
    pub area: [i64; 2],
    /// Level held until the next accepted transition.
    pub level: [i32; 2],
}

/// Progress through a transition. Only `output[..written]` was changed.
#[must_use = "retry the same transition if not complete"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub written: usize,
    /// False means the new level has not been installed. Supply more space.
    pub complete: bool,
}

/// Integrates one already-mixed stereo signal without allocating.
#[derive(Clone, Debug)]
pub struct Integrator(State);

impl Integrator {
    /// Start at tick zero. Both rates must be positive.
    pub fn new(
        ticks_per_second: u32,
        samples_per_second: u32,
        level: [i32; 2],
    ) -> Result<Self, &'static str> {
        Self::restore(State {
            ticks_per_second,
            samples_per_second,
            position: 0,
            area: [0; 2],
            level,
        })
    }

    pub fn state(&self) -> State {
        self.0
    }

    /// Reject invalid rates, unreachable times and impossible partial areas.
    pub fn restore(state: State) -> Result<Self, &'static str> {
        if state.ticks_per_second == 0 || state.samples_per_second == 0 {
            return Err("signal rates must be positive");
        }
        if state.position > u128::from(u64::MAX) * u128::from(state.samples_per_second) {
            return Err("signal position exceeds the timestamp range");
        }
        let elapsed = (state.position % u128::from(state.ticks_per_second)) as i64;
        let range = i64::from(i32::MIN) * elapsed..=i64::from(i32::MAX) * elapsed;
        if !state.area.iter().all(|area| range.contains(area)) {
            return Err("signal area exceeds the partial bin bounds");
        }
        Ok(Self(state))
    }

    /// Hold the current level up to (but excluding) `tick`, then install `level`.
    /// To advance without a change, pass the current level. Equal timestamps are
    /// allowed; going backwards fails without modifying state or output.
    ///
    /// Writes complete bin averages, rounded toward zero. Work is bounded by
    /// `output.len() + 1`. Retry an incomplete transition with the same arguments
    /// and fresh output space, even after restoring a checkpoint.
    pub fn transition(
        &mut self,
        tick: u64,
        level: [i32; 2],
        output: &mut [[i32; 2]],
    ) -> Result<Progress, &'static str> {
        let state = &mut self.0;
        // In common time units, one tick spans samples_per_second units and
        // one sample spans ticks_per_second units. No rounded period to drift.
        let target = u128::from(tick) * u128::from(state.samples_per_second);
        if target < state.position {
            return Err("signal timestamp moved backwards");
        }
        let width = u128::from(state.ticks_per_second);
        let mut written = 0;
        while state.position < target {
            let remaining = width - state.position % width;
            let span = remaining.min(target - state.position);
            if span == remaining && written == output.len() {
                return Ok(Progress {
                    written,
                    complete: false,
                });
            }
            // Even a full bin of i32::MIN times u32::MAX fits in i64.
            for (area, value) in state.area.iter_mut().zip(state.level) {
                *area += i64::from(value) * span as i64;
            }
            state.position += span;
            if span == remaining {
                output[written] = state.area.map(|area| (area / width as i64) as i32);
                written += 1;
                state.area = [0; 2];
            }
        }
        state.level = level;
        Ok(Progress {
            written,
            complete: true,
        })
    }
}
