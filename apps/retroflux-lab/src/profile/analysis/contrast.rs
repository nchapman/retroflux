//! Find a follow-up comparison, not a cost estimate for a counter.
use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{Case, drilldown::Drilldown, identifier, insights, parse_set, stats};

// Bound the exhaustive search independently of the capture byte budget.
const MAX_WINDOWS: usize = 2048;
const MAX_COUNTERS: usize = 16;

struct Window<'a> {
    case: &'a Case,
    start: usize,
    frames: usize,
    twice_ns: u128,
    work: Vec<u128>,
}

fn total(values: &[u64]) -> u128 {
    values.iter().copied().map(u128::from).sum()
}

impl Window<'_> {
    fn describe(&self, counters: &[&str]) -> Value {
        let mut means = json!({});
        for (key, sum) in counters.iter().zip(&self.work) {
            means[*key] = json!(*sum as f64 / self.frames as f64);
        }
        json!({
            "name":self.case.name, "first":self.case.first + self.start as u64,
            "frames":self.frames, "mean_ns":self.twice_ns as f64 / (2 * self.frames) as f64,
            "per_frame":means
        })
    }

    fn counter(&self, key: &str) -> Option<u128> {
        let values = self.case.counters.get(key)?;
        Some(total(&values[self.start..self.start + self.frames]))
    }
}

struct Pair<'a> {
    faster: &'a Window<'a>,
    slower: &'a Window<'a>,
    // Exact gap in half-nanoseconds, including for unequal route lengths.
    gap: u128,
    denominator: u128,
}

impl Pair<'_> {
    fn wider_than(&self, other: &Self) -> bool {
        // Comparing the full fractions by cross multiplication can overflow.
        // Remainders and denominators are at most (10^6 frames)^2 each.
        let (a, b) = (self.denominator, other.denominator);
        (self.gap / a, self.gap % a * b) > (other.gap / b, other.gap % b * a)
    }

    fn describe(&self, counters: &[&str], hints: &[Drilldown]) -> Value {
        let (a, b) = (self.faster, self.slower);
        let keys: BTreeSet<_> = a
            .case
            .counters
            .keys()
            .chain(b.case.counters.keys())
            .collect();
        let mut differences = json!({});
        for key in keys {
            if counters.contains(&key.as_str()) {
                continue;
            }
            let (x, y) = (a.counter(key), b.counter(key));
            if x.map(|n| n * b.frames as u128) != y.map(|n| n * a.frames as u128) {
                differences[key] = json!({
                    "faster_per_frame":x.map(|n| n as f64 / a.frames as f64),
                    "slower_per_frame":y.map(|n| n as f64 / b.frames as f64)
                });
            }
        }
        let mut result = json!({
            "faster":a.describe(counters), "slower":b.describe(counters),
            "gap_ns":self.gap as f64 / (2 * self.denominator) as f64,
            "other_counters":differences
        });
        let selected: Vec<_> = hints
            .iter()
            .filter(|h| counters.contains(&h.counter.as_str()))
            .collect();
        if !selected.is_empty() {
            let groups: BTreeSet<_> = selected
                .iter()
                .flat_map(|h| h.groups.iter().map(String::as_str))
                .collect();
            result["drilldowns"] = json!(selected);
            result["distributions"] = self.distributions(groups);
        }
        result
    }

    // Only inspect the winning windows. Several leads can share one reason group.
    fn distributions(&self, groups: BTreeSet<&str>) -> Value {
        let inspect = |window: &Window<'_>| {
            insights::distributions(
                window.case,
                window.start..window.start + window.frames,
                |group| groups.contains(group),
                None,
            )
        };
        let faster = inspect(self.faster);
        let slower = inspect(self.slower);
        let mut result = json!({});
        for group in groups {
            let (a, b) = (&faster[group], &slower[group]);
            let different = match (a["buckets"].as_object(), b["buckets"].as_object()) {
                (Some(x), Some(y)) => x.keys().ne(y.keys()),
                _ => false,
            };
            result[group] = json!({"faster":a, "slower":b, "different_bucket_sets":different});
        }
        result
    }
}

/// Suggest the largest absolute gap in mean frame-median times at similar work.
/// Without `frames`, compare whole cases. Otherwise include complete, disjoint
/// windows starting at each case's first frame, even within the same case.
/// Every selected mean must differ by at most `tolerance_pct` of the larger.
/// Equal gaps retain the first pair in capture order; no contrast yields a null pair.
pub(in crate::profile) fn contrast(
    inputs: &[&[u8]],
    counters: &[&str],
    frames: Option<usize>,
    tolerance_pct: u32,
) -> Result<Value, String> {
    if !(1..=MAX_COUNTERS).contains(&counters.len())
        || counters.iter().any(|key| !identifier(key))
        || counters.iter().collect::<BTreeSet<_>>().len() != counters.len()
    {
        return Err(format!("expected 1–{MAX_COUNTERS} distinct counter names"));
    }
    if frames == Some(0) || tolerance_pct > 100 {
        return Err("expected positive frames and tolerance in 0–100 percent".into());
    }
    let profile = parse_set(inputs)?;
    let mut missing = json!({});
    let mut too_short = Vec::new();
    let mut windows = Vec::new();
    for case in &profile.cases {
        let absent: Vec<_> = counters
            .iter()
            .filter(|&&key| !case.counters.contains_key(key))
            .collect();
        if !absent.is_empty() {
            missing[&case.name] = json!(absent);
            continue;
        }
        let len = case.trials[0].len();
        let width = frames.unwrap_or(len);
        if len < width {
            too_short.push(&case.name);
            continue;
        }
        if len / width > MAX_WINDOWS - windows.len() {
            return Err(format!(
                "contrast exceeds {MAX_WINDOWS} windows; increase --frames"
            ));
        }
        let times = stats::medians(case);
        for (i, chunk) in times.chunks_exact(width).enumerate() {
            let start = i * width;
            windows.push(Window {
                case,
                start,
                frames: width,
                twice_ns: total(chunk),
                work: counters
                    .iter()
                    .map(|&key| total(&case.counters[key][start..start + width]))
                    .collect(),
            });
        }
    }

    let mut best = None;
    let mut matched_pairs = 0usize;
    for (i, a) in windows.iter().enumerate() {
        for b in &windows[i + 1..] {
            // Compare means without rounding. Validated samples are < 2^54,
            // lengths <= 10^6, and percentages <= 100, so products fit u128.
            let (m, n) = (a.frames as u128, b.frames as u128);
            if !a.work.iter().zip(&b.work).all(|(&x, &y)| {
                let (x, y) = (x * n, y * m);
                x.abs_diff(y) * 100 <= x.max(y) * u128::from(tolerance_pct)
            }) {
                continue;
            }
            matched_pairs += 1;
            let (x, y) = (a.twice_ns * n, b.twice_ns * m);
            if x == y {
                continue;
            }
            let (faster, slower) = if x < y { (a, b) } else { (b, a) };
            let pair = Pair {
                faster,
                slower,
                gap: x.abs_diff(y),
                denominator: m * n,
            };
            if best.as_ref().is_none_or(|old| pair.wider_than(old)) {
                best = Some(pair);
            }
        }
    }
    Ok(json!({
        "schema":"retroflux.profile-contrast.v1", "project":profile.project, "revision":profile.revision,
        "criteria":{
            "counters":counters, "frames":frames, "tolerance_pct":tolerance_pct,
            "match":"Each absolute difference in work per frame must be within tolerance of the larger mean.",
            "selection":"Largest nonzero absolute gap in mean frame-median time; first pair in capture order wins ties."
        },
        "windows":windows.len(), "matched_pairs":matched_pairs, "missing":missing, "too_short":too_short,
        "pair":best.map(|pair| pair.describe(counters, &profile.drilldowns)),
        "interpretation":"Suggested windows for explain, not cost attribution. Null counter means unrecorded, not zero."
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_SAFE, explain};
    use super::*;

    fn capture(name: &str, trials: Value, counters: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "schema":"retroflux.profile.v1", "project":"probe", "revision":"abc", "toolchain":"rustc",
            "cases":[{"name":name, "first":12, "trials":trials, "counters":counters,
                "content_id":"a".repeat(64), "recording_checksum":"b".repeat(64), "digest":"c".repeat(64)}]
        })).unwrap()
    }

    #[test]
    fn all_means_must_match_and_missing_is_not_zero() {
        let a = capture(
            "a",
            json!([[4, 6]]),
            json!({"work":[8,10], "idle":[0,0], "extra":[0,0], "same":[1,3]}),
        );
        let b = capture(
            "b",
            json!([[6]]),
            json!({"work":[10], "idle":[0], "same":[2]}),
        );
        let c = capture("c", json!([[100]]), json!({"work":[10], "idle":[1]}));
        let d = capture("d", json!([[200]]), json!({"work":[10]}));
        let run = |pct| contrast(&[&a, &b, &c, &d], &["work", "idle"], None, pct).unwrap();
        assert_eq!(run(9)["pair"], Value::Null);
        let report = run(10);
        assert_eq!(report["missing"], json!({"d":["idle"]}));
        assert_eq!(report["matched_pairs"], 1);
        let pair = &report["pair"];
        assert_eq!(pair["faster"]["name"], "a");
        assert_eq!(pair["faster"]["per_frame"]["work"], 9.0);
        assert_eq!(pair["slower"]["name"], "b");
        assert_eq!(pair["gap_ns"], 1.0);
        assert_eq!(
            pair["other_counters"],
            json!({"extra":{"faster_per_frame":0.0,"slower_per_frame":null}})
        );
    }

    #[test]
    fn disjoint_windows_use_capture_offsets_medians_and_first_tie() {
        let a = capture(
            "a",
            json!([[3, 3, 1, 1, 3, 3, 999], [4, 4, 1, 1, 4, 4, 999]]),
            json!({"work":[1,1,2,0,1,1,1]}),
        );
        let b = capture("b", json!([[99]]), json!({"work":[1]}));
        assert_eq!(contrast(&[&a], &["work"], None, 0).unwrap()["windows"], 1);
        let report = contrast(&[&a, &b], &["work"], Some(2), 0).unwrap();
        assert_eq!(report["windows"], 3);
        assert_eq!(report["too_short"], json!(["b"]));
        assert_eq!(report["matched_pairs"], 3);
        let pair = &report["pair"];
        assert_eq!(pair["slower"]["first"], 12);
        assert_eq!(pair["slower"]["frames"], 2);
        assert_eq!(pair["faster"]["first"], 14);
        assert_eq!(pair["gap_ns"], 2.5);
        assert_eq!(
            contrast(&[&a], &["work"], Some(1), 0).unwrap()["pair"]["slower"]["first"],
            18
        );
    }

    #[test]
    fn selected_drilldowns_compare_window_buckets_and_keep_missing_distinct() {
        let input = |name, trials, counters| {
            let mut data: Value = serde_json::from_slice(&capture(name, trials, counters)).unwrap();
            data["drilldowns"] = json!([
                {"counter":"rows", "groups":["path","miss"], "recipe":"detail"},
                {"counter":"cpu", "groups":["path"]},
                {"counter":"other", "groups":["unused"]}
            ]);
            serde_json::to_vec(&data).unwrap()
        };
        let a = input(
            "a",
            json!([[9, 9, 1, 1]]),
            json!({
                "rows":[1,1,1,1], "cpu":[2,2,2,2], "dist.path.a":[9,9,1,2],
                "dist.path.b":[0,0,0,1], "dist.miss.write":[8,8,0,0], "dist.unused.x":[1,1,1,1]
            }),
        );
        let b = input(
            "b",
            json!([[10, 10]]),
            json!({
                "rows":[1,1], "cpu":[2,2], "dist.path.a":[2,2]
            }),
        );
        let result = contrast(&[&a, &b], &["rows", "cpu"], Some(2), 0).unwrap();
        let pair = &result["pair"];
        assert_eq!(pair["drilldowns"].as_array().unwrap().len(), 2);
        let groups = &pair["distributions"];
        assert_eq!(groups.as_object().unwrap().len(), 2);
        let explained = explain(&a, None, Some(14), Some(2), Some("rows")).unwrap();
        assert_eq!(
            groups["path"]["faster"],
            explained["insights"]["distributions"]["path"]
        );
        assert_eq!(groups["path"]["faster"]["buckets"]["a"]["pct"], 75.);
        assert_eq!(groups["path"]["different_bucket_sets"], true);
        assert_eq!(groups["miss"]["faster"]["total"], "0");
        assert_eq!(
            groups["miss"]["faster"]["buckets"]["write"]["pct"],
            Value::Null
        );
        assert_eq!(groups["miss"]["slower"], Value::Null);
    }

    #[test]
    fn exact_means_and_gaps_across_lengths() {
        let a = capture(
            "a",
            json!([[2, 2, 2]]),
            json!({"x":[MAX_SAFE,MAX_SAFE,MAX_SAFE]}),
        );
        let b = capture("b", json!([[2, 2]]), json!({"x":[MAX_SAFE,MAX_SAFE-1]}));
        let c = capture("c", json!([[3]]), json!({"x":[MAX_SAFE]}));
        let d = capture("d", json!([[1, 2]]), json!({"x":[MAX_SAFE,MAX_SAFE]}));
        let run = |inputs: &[&[u8]], pct| contrast(inputs, &["x"], None, pct).unwrap();
        assert_eq!(run(&[&a, &b], 0)["matched_pairs"], 0);
        assert_eq!(run(&[&a, &b], 1)["pair"], Value::Null);
        let report = run(&[&a, &c, &d], 0);
        assert_eq!(report["pair"]["gap_ns"], 1.5);
        assert_eq!(report["pair"]["faster"]["name"], "d");
    }

    #[test]
    fn rejects_invalid_criteria_and_excessive_search() {
        let a = capture(
            "a",
            json!([vec![1; MAX_WINDOWS + 1]]),
            json!({"x":vec![0; MAX_WINDOWS+1]}),
        );
        assert!(contrast(&[&a], &[], None, 0).is_err());
        assert!(contrast(&[&a], &["x", "x"], None, 0).is_err());
        assert!(contrast(&[&a], &["x"], Some(0), 0).is_err());
        assert!(contrast(&[&a], &["x"], None, 101).is_err());
        assert!(
            contrast(&[&a], &["x"], Some(1), 0)
                .unwrap_err()
                .contains("windows")
        );
    }
}
