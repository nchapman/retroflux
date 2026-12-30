//! Keep equal-game evidence independent of the time-ranked exposure view.
//! Neither counter associations nor sampled shares predict savings.
mod exposure;
mod subsystems;
pub(super) use subsystems::subsystem;

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{
    Case,
    insights::{Association, LIMIT},
};

use exposure::{Coverage, Exposure};

const MIN_GAMES: usize = 2;

#[derive(Default)]
struct Signal {
    observed: Coverage,
    active: usize,
    positive: Coverage,
    movement: Movement,
    negative: Coverage,
    example: String,
    r: f64,
}

// Keep this screen separate from the broader positive/negative associations.
// Score every counter before the per-game display limit is applied.
#[derive(Default)]
struct Movement {
    sum: f64,
    hits: Vec<(String, f64, f64)>,
}

impl Movement {
    fn observe(&mut self, game: &str, link: &Association<'_>) {
        let Some(delta) = link.delta_r else { return };
        if delta < 0.3 || link.active_frames < 5 {
            return;
        }
        self.sum += link.r + delta;
        self.hits.push((game.to_owned(), link.r, delta));
    }
}

#[derive(Default)]
struct Shares {
    games: usize,
    active: usize,
    sum: f64,
    peak: f64,
    example: String,
}

impl Shares {
    fn add(&mut self, game: &str, pct: f64) {
        self.games += 1;
        self.active += usize::from(pct > 0.);
        self.sum += pct;
        if pct > self.peak {
            self.peak = pct;
            self.example = game.to_owned();
        }
    }
}

#[derive(Default)]
pub(super) struct Suite {
    games: usize,
    instrumented: usize,
    sampled: usize,
    signals: BTreeMap<String, Signal>,
    exposure: Exposure,
    leaves: BTreeMap<String, Shares>,
    buckets: BTreeMap<String, Shares>,
}

impl Suite {
    pub fn samples(&mut self, case: &Case, times: &[u64]) -> u64 {
        self.games += 1;
        self.instrumented += usize::from(!case.counters.is_empty());
        let (total, leaves) = self.exposure.route(case, times);
        self.sampled += usize::from(total != 0);
        for (symbol, count) in leaves {
            self.leaves
                .entry(symbol.clone())
                .or_default()
                .add(&case.name, 100. * count as f64 / total as f64);
        }
        total
    }

    pub fn bucket(&mut self, game: &str, group: &str, name: &str, pct: Option<f64>) {
        if let Some(pct) = pct {
            self.buckets
                .entry(format!("dist.{group}.{name}"))
                .or_default()
                .add(game, pct);
        }
    }

    pub fn counter(
        &mut self,
        game: &str,
        key: &str,
        active: usize,
        link: Option<&Association<'_>>,
    ) {
        let signal = self.signals.entry(key.to_owned()).or_default();
        signal.observed.add(self.exposure.current);
        signal.active += usize::from(active > 0);
        let Some(link) = link else { return };
        if link.r >= 0.5 && link.slow_mean > link.typical_mean {
            signal.positive.add(self.exposure.current);
            signal.movement.observe(game, link);
        } else if link.r <= -0.5 && link.slow_mean < link.typical_mean {
            signal.negative.add(self.exposure.current);
        } else {
            return;
        }
        if link.r.abs() > signal.r.abs() {
            signal.example = game.to_owned();
            signal.r = link.r;
        }
    }

    pub fn summary(self) -> Value {
        let exposure = self.exposure.summary(&self.signals);
        let mut moving: Vec<_> = self
            .signals
            .iter()
            .filter(|(_, s)| !s.movement.hits.is_empty())
            .collect();
        moving.sort_by(|a, b| {
            let (x, y) = (&a.1.movement, &b.1.movement);
            y.hits
                .len()
                .cmp(&x.hits.len())
                .then_with(|| y.sum.total_cmp(&x.sum))
        });
        let moving: Vec<_> = moving
            .into_iter()
            .take(5)
            .map(|(counter, s)| {
                let m = &s.movement;
                let (example, r, delta) = m
                    .hits
                    .iter()
                    .max_by(|a, b| (a.1 + a.2).total_cmp(&(b.1 + b.2)))
                    .unwrap();
                let hits: Vec<_> = m
                    .hits
                    .iter()
                    .map(|(game, r, delta)| json!({"game":game,"r":r,"delta_r":delta}))
                    .collect();
                json!({"counter":counter,"games":hits.len(),"observed_games":s.observed.games,
                "example":example,"r":r,"delta_r":delta,"hits":hits})
            })
            .collect();
        let mut signals: Vec<_> = self
            .signals
            .into_iter()
            .filter(|(_, s)| s.positive.games.max(s.negative.games) >= MIN_GAMES)
            .collect();
        signals.sort_by_key(|(_, s)| std::cmp::Reverse(s.positive.games.max(s.negative.games)));
        let signals: Vec<_> = signals.into_iter().take(LIMIT).map(|(counter,s)| json!({
            "counter":counter, "observed_games":s.observed.games, "active_games":s.active,
            "positive_games":s.positive.games, "negative_games":s.negative.games, "example":s.example, "r":s.r
        })).collect();
        let mut leaves: Vec<_> = self.leaves.into_iter().collect();
        leaves.sort_by(|a, b| b.1.sum.total_cmp(&a.1.sum));
        let hotspots: Vec<_> = leaves
            .into_iter()
            .take(LIMIT)
            .map(|(symbol, s)| {
                json!({
                    "symbol":symbol, "games":s.games, "example":s.example,
                    "mean_self_pct":s.sum / self.sampled as f64, "peak_self_pct":s.peak
                })
            })
            .collect();
        // Constant but common work is invisible to correlation analysis.
        let mut buckets: Vec<_> = self
            .buckets
            .into_iter()
            .filter(|(_, s)| s.active > 0)
            .collect();
        buckets.sort_by(|a, b| b.1.sum.total_cmp(&a.1.sum));
        let buckets: Vec<_> = buckets.into_iter().take(32).map(|(counter,s)| json!({
            "counter":counter, "measured_games":s.games, "active_games":s.active, "example":s.example,
            "mean_share_pct":s.sum / s.games as f64, "peak_share_pct":s.peak
        })).collect();
        json!({"games":self.games, "instrumented_games":self.instrumented, "sampled_games":self.sampled,
            "exposure":exposure, "moving_counters":moving, "signals":signals, "hotspots":hotspots, "common_buckets":buckets,
            "interpretation":"Screening leads, not savings. Signals need two games with same direction, |r| >= 0.5 and matching slow/typical difference. Self shares average over sampled games only. Bucket shares use nonempty groups only. Confirm on a contrasting game and with paired timings."})
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_SAFE, insights, stats};
    use super::*;

    fn inspect(suite: &mut Suite, name: &str, trials: Value, counters: Value, stacks: Value) {
        let case: Case = serde_json::from_value(json!({
            "name":name, "first":1, "content_id":"", "recording_checksum":"", "digest":"",
            "trials":trials, "counters":counters, "stacks":stacks
        }))
        .unwrap();
        insights::inspect(&case, &stats::medians(&case), suite, None);
    }

    #[test]
    fn exposure_ranks_directions_before_truncating_and_never_sums_leads() {
        let mut suite = Suite::default();
        let up: Vec<_> = (1..=20).collect();
        let down: Vec<_> = (1..=20).rev().collect();
        let slow: Vec<_> = (1..=20).map(|i| i * 10).collect();
        for name in ["a", "b", "c"] {
            let mut counters = json!({"flip":up});
            for i in 0..LIMIT {
                counters[format!("common{i}")] = json!(up);
            }
            inspect(&mut suite, name, json!([up]), counters, json!([]));
        }
        for name in ["d", "e"] {
            let mut counters = json!({"flip":down, "rare":up});
            if name == "d" {
                counters["once"] = json!(up);
            }
            inspect(&mut suite, name, json!([slow, slow]), counters, json!([]));
        }
        inspect(
            &mut suite,
            "idle",
            json!([[70]]),
            json!({"flip":[0]}),
            json!([]),
        );
        inspect(&mut suite, "missing", json!([[100]]), json!({}), json!([]));
        let result = suite.summary();
        assert_eq!(result["signals"][0]["positive_games"], 3);
        assert!(
            result["signals"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["counter"] != "rare")
        );
        let exp = &result["exposure"];
        assert_eq!(exp["frames"], 102);
        assert_eq!(exp["time_ns"], "5000");
        assert_eq!(exp["signals"].as_array().unwrap().len(), LIMIT);
        assert_eq!(
            exp["signals"][0],
            json!({"counter":"flip", "direction":"negative",
            "games":2, "observed_games":6, "observed_frames":101, "observed_time_ns":"4900",
            "frames":40, "time_ns":"4200", "time_pct":84.})
        );
        assert_eq!(exp["signals"][1]["counter"], "rare");
        assert_eq!(exp["signals"][1]["direction"], "positive");
        assert_eq!(exp["signals"][1]["observed_frames"], 40);
        assert_eq!(exp["signals"][1]["observed_time_ns"], "4200");
        assert_eq!(exp["signals"][2]["time_ns"], "630");
        assert_eq!(exp["self_shares"], json!([]));
        assert_eq!(exp["inclusive_shares"], json!([]));
    }

    #[test]
    fn sampled_shares_weight_routes_not_counts_and_deduplicate_recursion() {
        let mut suite = Suite::default();
        inspect(
            &mut suite,
            "a",
            json!([[30]]),
            json!({}),
            json!([
                {"frames":["root","recur","inner","recur"],"count":3},
                {"frames":["root","inner"],"count":1}
            ]),
        );
        inspect(
            &mut suite,
            "b",
            json!([[5, 5]]),
            json!({}),
            json!([
                {"frames":["root","other"],"count":1000}
            ]),
        );
        inspect(&mut suite, "c", json!([[100], [101]]), json!({}), json!([]));
        let result = suite.summary();
        assert_eq!(result["hotspots"][0]["mean_self_pct"], 50.);
        let exp = &result["exposure"];
        assert_eq!(exp["time_ns"], "140.5");
        assert_eq!(exp["sampled_time_ns"], "40");
        assert_eq!(exp["sampled_games"], 2);
        assert_eq!(exp["sampled_frames"], 3);
        assert_eq!(
            exp["self_shares"],
            json!([
                {"symbol":"recur","games":1,"share_pct":56.25},
                {"symbol":"other","games":1,"share_pct":25.},
                {"symbol":"inner","games":1,"share_pct":18.75}
            ])
        );
        assert_eq!(
            exp["inclusive_shares"],
            json!([
                {"symbol":"root","games":2,"share_pct":100.},
                {"symbol":"inner","games":1,"share_pct":75.},
                {"symbol":"recur","games":1,"share_pct":56.25},
                {"symbol":"other","games":1,"share_pct":25.}
            ])
        );
    }

    #[test]
    fn exposure_keeps_large_totals_exact() {
        let mut suite = Suite::default();
        inspect(
            &mut suite,
            "large",
            json!([vec![MAX_SAFE; 3000]]),
            json!({}),
            json!([]),
        );
        assert_eq!(
            suite.summary()["exposure"]["time_ns"],
            (u128::from(MAX_SAFE) * 3000).to_string()
        );
    }
}
