//! Pool actual samples, never averages of case rates or percentiles.
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct Stats {
    pub frames: usize,
    pub elapsed_ns: u128,
    pub fps: f64,
    pub mean_ns: f64,
    pub median_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
}

#[derive(Default)]
pub(super) struct Pool {
    elapsed_ns: u128,
    samples: Vec<u64>,
}

impl Pool {
    pub fn add(&mut self, elapsed_ns: u64, samples: &[u64]) {
        self.elapsed_ns += u128::from(elapsed_ns);
        self.samples.extend_from_slice(samples);
    }

    pub fn slowest_window(&self, from_frame: u64, frames: usize) -> Option<Window> {
        let trials: Vec<_> = self.samples.chunks_exact(frames).collect();
        slowest(from_frame, &trials)
    }

    pub fn finish(mut self) -> Stats {
        self.samples.sort_unstable();
        let frames = self.samples.len();
        let rank = |p: usize| self.samples[(frames * p).div_ceil(100) - 1];
        let mean_ns = self.elapsed_ns as f64 / frames as f64;
        Stats {
            frames,
            elapsed_ns: self.elapsed_ns,
            fps: 1e9 / mean_ns,
            mean_ns,
            median_ns: rank(50),
            p95_ns: rank(95),
            p99_ns: rank(99),
        }
    }
}

#[derive(Serialize)]
pub(super) struct Window {
    pub from_frame: u64,
    pub frames: usize,
    pub median_total_ns: u128,
}

// Rank contiguous stretches by the median of their sums across trials. One
// scheduler hiccup shouldn't decide where to attach a profiler next.
fn slowest(from_frame: u64, trials: &[&[u64]]) -> Option<Window> {
    const WIDTH: usize = 60;
    let frames = trials.first()?.len();
    if frames <= WIDTH {
        return None;
    }
    let mut sums: Vec<u128> = trials
        .iter()
        .map(|t| t[..WIDTH].iter().copied().map(u128::from).sum())
        .collect();
    let mut ordered = Vec::with_capacity(sums.len());
    let mut best = Window {
        from_frame,
        frames: WIDTH,
        median_total_ns: 0,
    };
    for start in 0..=frames - WIDTH {
        if start != 0 {
            for (sum, trial) in sums.iter_mut().zip(trials) {
                *sum -= u128::from(trial[start - 1]);
                *sum += u128::from(trial[start + WIDTH - 1]);
            }
        }
        ordered.clone_from(&sums);
        let median = *ordered.select_nth_unstable((sums.len() - 1) / 2).1;
        if median > best.median_total_ns {
            best.from_frame = from_frame + start as u64;
            best.median_total_ns = median;
        }
    }
    Some(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_elapsed_loop_time_and_pool_unequal_lengths() {
        let mut pool = Pool::default();
        pool.add(200, &[100]);
        pool.add(9800, &(1..100).rev().collect::<Vec<_>>());
        let stats = pool.finish();
        assert_eq!(stats.frames, 100);
        assert_eq!(stats.fps, 10_000_000.0);
        assert_eq!((stats.median_ns, stats.p95_ns, stats.p99_ns), (50, 95, 99));
    }

    #[test]
    fn window_uses_recording_offsets_and_rejects_a_single_outlier_trial() {
        let mut normal = [1; 120];
        normal[60..].fill(2);
        let mut noisy = normal;
        noisy[0] = u64::MAX;
        let best = slowest(4500, &[&normal, &noisy, &normal]).unwrap();
        assert_eq!((best.from_frame, best.median_total_ns), (4560, 120));
        assert!(slowest(1, &[&normal[..60]]).is_none());
    }
}
