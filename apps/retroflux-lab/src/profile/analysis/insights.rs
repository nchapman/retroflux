//! Investigative leads, deliberately separate from paired timing verdicts.
use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use super::{Case, opportunities::Suite};

// A cap on output, not on the counters considered by suite analysis.
pub(super) const LIMIT: usize = 12;

#[derive(Serialize)]
pub(super) struct Association<'a> {
    pub active_frames: usize,
    pub counter: &'a str,
    pub delta_r: Option<f64>,
    pub r: f64,
    pub slow_mean: f64,
    pub typical_mean: f64,
}

// Center around the first observation before accumulating moments. Counts
// near the JS-safe limit can differ by only one. Never assign r=0 to a
// constant series: it has no defined correlation.
fn pearson(pairs: impl Iterator<Item = (i64, i64)>) -> Option<f64> {
    let mut origin = None;
    let (mut n, mut x, mut y, mut xx, mut yy, mut xy) = (0., 0., 0., 0., 0., 0.);
    for (a, b) in pairs {
        let &(a0, b0) = &*origin.get_or_insert((a, b));
        let (u, v) = ((a - a0) as f64, (b - b0) as f64);
        n += 1.;
        x += u;
        y += v;
        xx += u * u;
        yy += v * v;
        xy += u * v;
    }
    let (vx, vy) = (xx - x * x / n, yy - y * y / n);
    (vx > 0. && vy > 0.).then(|| ((xy - x * y / n) / (vx * vy).sqrt()).clamp(-1., 1.))
}

fn changes(series: &[u64]) -> impl Iterator<Item = i64> + '_ {
    series.windows(2).map(|w| w[1] as i64 - w[0] as i64)
}

fn mean(series: &[u64], ranks: &[usize]) -> f64 {
    ranks.iter().map(|&i| u128::from(series[i])).sum::<u128>() as f64 / ranks.len() as f64
}

struct Cohorts {
    slow: Vec<usize>,
    typical: Vec<usize>,
}

impl Cohorts {
    fn new(times: &[u64], warnings: &mut Vec<&str>) -> Option<Self> {
        let size = times.len() / 10;
        if size < 2 {
            warnings.push("Fewer than 20 frames: widen the interval for slow/typical contrasts.");
            return None;
        }
        let mut ranks: Vec<_> = (0..times.len()).collect();
        ranks.sort_unstable_by_key(|&i| (times[i], i));
        let mid = (times.len() - size) / 2;
        let typical = ranks[mid..mid + size].to_vec();
        let slow = ranks.split_off(times.len() - size);
        if times[slow[0]] == times[*typical.last().unwrap()] {
            warnings.push("Slow and typical timings overlap at a tie; no distinct cohorts.");
            return None;
        }
        Some(Self { slow, typical })
    }
}

#[derive(Serialize)]
pub(super) struct LocalSignal {
    pub counter: String,
    pub delta_r: f64,
    pub r: f64,
    pub same_counts: Vec<String>,
}

// Re-screen all counters inside the exception, not just the route's top 12.
pub(super) fn local_signals(
    case: &super::CaseReport,
    range: std::ops::Range<usize>,
) -> Vec<LocalSignal> {
    let times: Vec<_> = case.ns.as_array().unwrap()[range.clone()]
        .iter()
        .map(|t| (2. * t.as_f64().unwrap()) as u64)
        .collect();
    let Some(cohorts) = Cohorts::new(&times, &mut vec![]) else {
        return vec![];
    };
    let mut signals: Vec<_> = case
        .counters
        .iter()
        .filter_map(|(key, series)| {
            let counts = &series[range.clone()];
            let link = cohorts.link(
                key,
                &times,
                counts,
                counts.iter().filter(|&&n| n != 0).count(),
            )?;
            let delta_r = link.delta_r?;
            (link.r >= 0.5
                && delta_r >= 0.3
                && link.active_frames >= 5
                && link.slow_mean > link.typical_mean)
                .then(|| LocalSignal {
                    counter: key.clone(),
                    r: link.r,
                    delta_r,
                    same_counts: vec![],
                })
        })
        .collect();
    signals.sort_by(|a, b| (b.r + b.delta_r).total_cmp(&(a.r + a.delta_r)));
    // Identical traces can't distinguish hypotheses. Keep their names
    // available for plotting, without spending three slots on one shape.
    let mut distinct: Vec<LocalSignal> = Vec::new();
    for signal in signals {
        let series = &case.counters[&signal.counter][range.clone()];
        if let Some(other) = distinct
            .iter_mut()
            .find(|s| &case.counters[&s.counter][range.clone()] == series)
        {
            if other.same_counts.len() < 3 {
                other.same_counts.push(signal.counter);
            }
        } else if distinct.len() < 3 {
            distinct.push(signal);
        }
    }
    distinct
}

impl Cohorts {
    fn link<'a>(
        &self,
        counter: &'a str,
        times: &[u64],
        counts: &[u64],
        active_frames: usize,
    ) -> Option<Association<'a>> {
        Some(Association {
            counter,
            active_frames,
            r: pearson(
                times
                    .iter()
                    .zip(counts)
                    .map(|(&a, &b)| (a as i64, b as i64)),
            )?,
            delta_r: pearson(changes(times).zip(changes(counts))),
            slow_mean: mean(counts, &self.slow),
            typical_mean: mean(counts, &self.typical),
        })
    }
}

// Distribution groups are a naming convention on v1 counter series. A
// missing series is never added to a denominator as an observed zero.
pub(super) fn bucket(key: &str) -> Option<(&str, &str)> {
    let (group, name) = key.strip_prefix("dist.")?.rsplit_once('.')?;
    (!group.is_empty() && !name.is_empty()).then_some((group, name))
}

pub(super) fn distributions(
    case: &Case,
    range: std::ops::Range<usize>,
    include: impl Fn(&str) -> bool,
    mut suite: Option<&mut Suite>,
) -> Value {
    let mut groups: BTreeMap<_, BTreeMap<_, u128>> = BTreeMap::new();
    for (key, series) in &case.counters {
        if let Some((group, name)) = bucket(key)
            && include(group)
        {
            groups.entry(group).or_default().insert(
                name,
                series[range.clone()].iter().copied().map(u128::from).sum(),
            );
        }
    }
    let mut result = json!({});
    for (group, entries) in groups {
        let total = entries.values().sum::<u128>();
        let mut buckets = json!({});
        for (name, count) in entries {
            let pct = (total > 0).then(|| 100. * count as f64 / total as f64);
            if let Some(suite) = suite.as_deref_mut() {
                suite.bucket(&case.name, group, name, pct);
            }
            // Even individually JS-safe counts can overflow a u64 in aggregate.
            buckets[name] = json!({"count": count.to_string(), "pct": pct});
        }
        result[group] = json!({"total":total.to_string(), "buckets":buckets});
    }
    result
}

pub(super) fn inspect(case: &Case, times: &[u64], suite: &mut Suite, focus: Option<&str>) -> Value {
    let mut warnings = Vec::new();
    if case.trials.len() == 1 {
        warnings.push("Single timing trial: rerun to check host noise.");
    }
    if case.counters.is_empty() {
        warnings.push(
            "No work counters. Recapture with instrumentation before inferring guest behavior.",
        );
    }
    let groups = distributions(case, 0..times.len(), |_| true, Some(suite));
    if groups == json!({}) && !case.counters.is_empty() {
        warnings.push(
            "No contextual distributions. Totals can hide short runs or concentrated activity.",
        );
    }
    let samples = suite.samples(case, times);
    if samples == 0 {
        warnings.push(
            "No native samples. Work counts do not identify host cost; sample a relevant window.",
        );
    } else if samples < 100 {
        warnings.push("Fewer than 100 native samples: repeat sampling before ranking hot paths.");
    }
    let cohorts = Cohorts::new(times, &mut warnings);
    let mut links = Vec::new();
    let mut selected = None;
    for (key, counts) in &case.counters {
        let active = counts.iter().filter(|&&x| x != 0).count();
        let link = cohorts
            .as_ref()
            .and_then(|c| c.link(key, times, counts, active));
        suite.counter(&case.name, key, active, link.as_ref());
        if focus == Some(key) {
            let sum = counts.iter().copied().map(u128::from).sum::<u128>();
            let peak = counts.iter().max().unwrap();
            let i = counts.iter().position(|v| v == peak).unwrap();
            selected = Some(
                json!({"counter":key, "active_frames":active, "mean":sum as f64 / counts.len() as f64,
                "peak":peak, "first_peak_frame":case.first+i as u64, "association":link}),
            );
        }
        if let Some(link) = link {
            links.push(link);
        }
    }
    if cohorts.is_some() && !case.counters.is_empty() && links.is_empty() {
        warnings.push("All recorded counters are constant. Constant work can still be expensive.");
    }
    links.sort_by(|a, b| b.r.abs().total_cmp(&a.r.abs()));
    let tested = links.len();
    links.truncate(LIMIT);
    let cohort =
        |which: fn(&Cohorts) -> &[usize]| cohorts.as_ref().map(|c| mean(times, which(c)) / 2.);
    json!({
        "cohort_frames":cohorts.as_ref().map_or(0, |c| c.slow.len()),
        "slow_mean_ns":cohort(|c| &c.slow), "typical_mean_ns":cohort(|c| &c.typical),
        "associations":links, "tested_counters":tested, "focus":selected,
        "distributions":groups, "samples":samples, "warnings":warnings,
        "interpretation":"Descriptive only. Slowest vs middle tenth by median frame time. Pearson r can reflect shared phases or outliers; compare adjacent changes (delta_r), inspect callers and test a paired build."
    })
}
