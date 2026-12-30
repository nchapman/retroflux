//! Contrast absolute counter volumes with the corresponding distribution shares.
use serde::Serialize;
use serde_json::{Value, json};

use super::{insights::bucket, parse_set};

#[derive(Serialize)]
struct Volume<'a> {
    name: &'a str,
    frames: usize,
    active_frames: usize,
    total: String,
    per_frame: f64,
    peak: u64,
    first_peak_frame: u64,
    group_total: Option<String>,
    share_pct: Option<f64>,
}

/// Compare one recorded counter across routes, ordered by events per frame.
/// Shares use the recorded buckets of each case, never inferred zeroes.
pub(in crate::profile) fn breakdown(inputs: &[&[u8]], counter: &str) -> Result<Value, String> {
    let profile = parse_set(inputs)?;
    let group = bucket(counter).map(|(group, _)| group);
    let mut missing = Vec::new();
    let mut rows = Vec::new();
    let mut first_group = None;
    let mut different_buckets = false;
    for case in &profile.cases {
        let Some(series) = case.counters.get(counter) else {
            missing.push(&case.name);
            continue;
        };
        let total: u128 = series.iter().copied().map(u128::from).sum();
        let group_total = group.map(|group| {
            let mut names = Vec::new();
            let mut sum = 0u128;
            for (key, values) in &case.counters {
                if let Some((other, name)) = bucket(key)
                    && other == group
                {
                    names.push(name);
                    sum += values.iter().copied().map(u128::from).sum::<u128>();
                }
            }
            if let Some(previous) = &first_group {
                different_buckets |= previous != &names;
            } else {
                first_group = Some(names);
            }
            sum
        });
        let peak = *series.iter().max().unwrap();
        rows.push(Volume {
            name: &case.name,
            frames: series.len(),
            active_frames: series.iter().filter(|&&v| v != 0).count(),
            total: total.to_string(),
            per_frame: total as f64 / series.len() as f64,
            peak,
            first_peak_frame: case.first + series.iter().position(|&v| v == peak).unwrap() as u64,
            group_total: group_total.map(|n| n.to_string()),
            share_pct: group_total
                .filter(|&n| n != 0)
                .map(|n| 100. * total as f64 / n as f64),
        });
    }
    if rows.is_empty() {
        return Err("counter not recorded in any case".into());
    }
    rows.sort_by(|a, b| b.per_frame.total_cmp(&a.per_frame).then(a.name.cmp(b.name)));
    Ok(json!({
        "schema":"retroflux.profile-breakdown.v1", "project":profile.project,
        "revision":profile.revision, "counter":counter, "group":group,
        "cases":rows, "missing":missing, "different_bucket_sets":different_buckets,
        "interpretation":"Work per frame, not host cost. Shares use only recorded buckets; check bucket sets before comparing."
    }))
}
