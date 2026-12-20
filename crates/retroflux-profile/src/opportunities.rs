//! Cross-game evidence. Do not pool frames, weight a game by its capture
//! length, or convert counter associations into estimated savings.
use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{
    Case,
    insights::{Association, LIMIT},
};

#[derive(Default)]
struct Signal {
    observed: usize,
    active: usize,
    positive: usize,
    negative: usize,
    example: String,
    r: f64,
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
    leaves: BTreeMap<String, Shares>,
    buckets: BTreeMap<String, Shares>,
}

impl Suite {
    pub fn samples(&mut self, case: &Case) -> u64 {
        self.games += 1;
        self.instrumented += usize::from(!case.counters.is_empty());
        let mut leaves = BTreeMap::new();
        let mut total = 0;
        for stack in &case.stacks {
            total += stack.count;
            *leaves.entry(stack.frames.last().unwrap()).or_insert(0u64) += stack.count;
        }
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
        signal.observed += 1;
        signal.active += usize::from(active > 0);
        let Some(link) = link else { return };
        if link.r >= 0.5 && link.slow_mean > link.typical_mean {
            signal.positive += 1;
        } else if link.r <= -0.5 && link.slow_mean < link.typical_mean {
            signal.negative += 1;
        } else {
            return;
        }
        if link.r.abs() > signal.r.abs() {
            signal.example = game.to_owned();
            signal.r = link.r;
        }
    }

    pub fn summary(self) -> Value {
        let mut signals: Vec<_> = self
            .signals
            .into_iter()
            .filter(|(_, s)| s.positive.max(s.negative) >= 2)
            .collect();
        signals.sort_by_key(|(_, s)| std::cmp::Reverse(s.positive.max(s.negative)));
        let signals: Vec<_> = signals.into_iter().take(LIMIT).map(|(counter,s)| json!({
            "counter":counter, "observed_games":s.observed, "active_games":s.active,
            "positive_games":s.positive, "negative_games":s.negative, "example":s.example, "r":s.r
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
            "signals":signals, "hotspots":hotspots, "common_buckets":buckets,
            "interpretation":"Screening leads, not savings. Signals need two games with same direction, |r| >= 0.5 and matching slow/typical difference. Self shares average over sampled games only. Bucket shares use nonempty groups only. Confirm on a contrasting game and with paired timings."})
    }
}
