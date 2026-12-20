use serde_json::{Value, json};

use super::{Case, MAX_SAFE};

// Twice the median preserves half-nanosecond midpoints until serialization.
fn ns(twice: u64) -> Value {
    if twice.is_multiple_of(2) {
        json!(twice / 2)
    } else {
        json!(twice as f64 / 2.0)
    }
}

/// Twice the median time at each frame, in capture order.
pub(super) fn medians(case: &Case) -> Vec<u64> {
    let n = case.trials.len();
    let mut column = Vec::with_capacity(n);
    let mut times = Vec::with_capacity(case.trials[0].len());
    for i in 0..case.trials[0].len() {
        column.clear();
        column.extend(case.trials.iter().map(|trial| trial[i]));
        column.sort_unstable();
        times.push(column[(n - 1) / 2] + column[n / 2]);
    }
    times
}

/// Nearest-rank percentiles on the per-frame medians. Like the native SDK
/// benchmark, take the earliest maximum over every overlapping 60-frame
/// window (the entire selection if shorter), reporting the sum, not the mean.
pub(super) fn timeline(first: u64, mut times: Vec<u64>) -> Result<(Value, Value), String> {
    let frames = times.len();
    let width = frames.min(60);
    let mut window: u64 = times[..width].iter().sum();
    let (mut start, mut slowest) = (first, window);
    for i in width..frames {
        window = window - times[i - width] + times[i];
        if window > slowest {
            start = first + (i + 1 - width) as u64;
            slowest = window;
        }
    }
    if slowest > 2 * MAX_SAFE {
        return Err("slowest window exceeds JS-safe nanoseconds".into());
    }
    let series = Value::Array(times.iter().copied().map(ns).collect());
    times.sort_unstable();
    let percentile = |p: usize| ns(times[(frames * p).div_ceil(100) - 1]);
    let mean = times.iter().map(|&t| u128::from(t)).sum::<u128>() as f64 / (2 * frames) as f64;
    Ok((
        series,
        json!({
            "mean_ns": mean,
            "p50_ns": percentile(50), "p95_ns": percentile(95), "p99_ns": percentile(99),
            "slowest_start": start, "slowest_ns": ns(slowest),
        }),
    ))
}

/// Median paired percent change in selected trial totals. A distribution-free
/// 95% median interval discards k extremes per side, with the largest k for
/// which P(Binomial(n, 1/2) <= k) <= .025 (inverted two-sided sign test).
/// With fewer than six pairs even the full observed range falls short; expose
/// that range but never declare a winner. Require the entire interval outside
/// a ±2% practical noise band, not merely a nonzero point estimate.
pub(super) fn compare(case: &Case, base: &Case) -> Result<Value, String> {
    let total = |trial: &[u64]| trial.iter().map(|&t| u128::from(t)).sum::<u128>();
    let mut changes = Vec::new();
    for (trial, reference) in case.trials.iter().zip(&base.trials) {
        let before = total(reference);
        let delta = total(trial) as i128 - before as i128;
        let pct = 100.0 * delta as f64 / before as f64;
        if pct > MAX_SAFE as f64 {
            return Err("paired change exceeds JS-safe range".into());
        }
        changes.push(pct);
    }
    changes.sort_unstable_by(f64::total_cmp);
    let n = changes.len();
    let median = (changes[(n - 1) / 2] + changes[n / 2]) / 2.0;
    let mut mass = 0.5_f64.powi(n as i32);
    let mut tail = mass;
    let mut k = 0;
    while tail <= 0.025 {
        mass *= (n - k) as f64 / (k + 1) as f64;
        tail += mass;
        k += 1;
    }
    let trim = k.saturating_sub(1);
    let low = changes[trim];
    let high = changes[n - 1 - trim];
    let verdict = if k > 0 && high < -2.0 {
        "improved"
    } else if k > 0 && low > 2.0 {
        "regressed"
    } else {
        "inconclusive"
    };
    Ok(json!({"change_pct": median, "low_pct": low, "high_pct": high, "verdict": verdict}))
}
