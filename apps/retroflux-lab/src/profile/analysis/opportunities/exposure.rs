use super::{BTreeMap, Case, LIMIT, MIN_GAMES, Signal, Value, json};

#[derive(Clone, Copy, Default)]
pub(super) struct Coverage {
    pub games: usize,
    frames: usize,
    twice_ns: u128,
}

impl Coverage {
    pub fn add(&mut self, other: Self) {
        self.games += other.games;
        self.frames += other.frames;
        self.twice_ns += other.twice_ns;
    }

    // Aggregate durations can exceed both JS-safe integers and u64.
    fn ns(self) -> String {
        let whole = self.twice_ns / 2;
        if self.twice_ns.is_multiple_of(2) {
            whole.to_string()
        } else {
            format!("{whole}.5")
        }
    }
}

#[derive(Default)]
struct Weighted {
    self_games: usize,
    inclusive_games: usize,
    self_weight: f64,
    inclusive_weight: f64,
}

#[derive(Default)]
pub(super) struct Exposure {
    pub current: Coverage,
    all: Coverage,
    sampled: Coverage,
    symbols: BTreeMap<String, Weighted>,
    subsystems: super::subsystems::Subsystems,
}

impl Exposure {
    // inspect registers one route before visiting each of its distinct counters.
    pub fn route<'a>(&mut self, case: &'a Case, times: &[u64]) -> (u64, BTreeMap<&'a String, u64>) {
        self.current = Coverage {
            games: 1,
            frames: times.len(),
            twice_ns: times.iter().copied().map(u128::from).sum(),
        };
        self.all.add(self.current);
        let mut leaves = BTreeMap::new();
        let mut inclusive = BTreeMap::new();
        let mut total = 0;
        for (index, stack) in case.stacks.iter().enumerate() {
            total += stack.count;
            *leaves.entry(stack.frames.last().unwrap()).or_insert(0u64) += stack.count;
            for symbol in &stack.frames {
                // Count a recursive symbol only once per sampled stack.
                let (last, count) = inclusive.entry(symbol).or_insert((None, 0u64));
                if *last != Some(index) {
                    *last = Some(index);
                    *count += stack.count;
                }
            }
        }
        if total != 0 {
            self.sampled.add(self.current);
            self.subsystems.route(
                &case.name,
                self.current.twice_ns,
                times.len(),
                total,
                &leaves,
            );
            let weight = |count| self.current.twice_ns as f64 * (count as f64 / total as f64);
            for (symbol, (_, count)) in inclusive {
                let shares = self.symbols.entry(symbol.clone()).or_default();
                shares.inclusive_games += 1;
                shares.inclusive_weight += weight(count);
                if let Some(&count) = leaves.get(symbol) {
                    shares.self_games += 1;
                    shares.self_weight += weight(count);
                }
            }
        }
        (total, leaves)
    }

    fn shares(&self, select: fn(&Weighted) -> (usize, f64)) -> Vec<Value> {
        // A stack may have hundreds of distinct callers. Keep only the top
        // rows, breaking ties by symbol (the map's iteration order).
        let mut rows = Vec::with_capacity(LIMIT);
        for (symbol, shares) in &self.symbols {
            let (games, weight) = select(shares);
            if games == 0 {
                continue;
            }
            let rank = rows.partition_point(|&(_, _, w)| w >= weight);
            if rank < LIMIT {
                if rows.len() == LIMIT {
                    rows.pop();
                }
                rows.insert(rank, (symbol, games, weight));
            }
        }
        rows.into_iter().map(|(symbol, games, weight)| json!({
            "symbol":symbol, "games":games, "share_pct":100. * (weight / self.sampled.twice_ns as f64).min(1.)
        })).collect()
    }

    pub fn summary(&self, signals: &BTreeMap<String, Signal>) -> Value {
        let mut rows = Vec::new();
        for (counter, signal) in signals {
            for (direction, affected) in
                [("positive", signal.positive), ("negative", signal.negative)]
            {
                if affected.games >= MIN_GAMES {
                    rows.push((counter, direction, affected, signal.observed));
                }
            }
        }
        // Stable ties retain counter order, then positive before negative.
        rows.sort_by_key(|row| std::cmp::Reverse(row.2.twice_ns));
        let signals: Vec<_> = rows
            .into_iter()
            .take(LIMIT)
            .map(|(counter, direction, c, observed)| {
                json!({
                    "counter":counter, "direction":direction, "observed_games":observed.games,
                    "observed_frames":observed.frames, "observed_time_ns":observed.ns(),
                    "games":c.games, "frames":c.frames, "time_ns":c.ns(),
                    "time_pct":100. * (c.twice_ns as f64 / self.all.twice_ns as f64)
                })
            })
            .collect();
        json!({
            "games":self.all.games, "frames":self.all.frames, "time_ns":self.all.ns(),
            "signals":signals,
            "subsystems":self.subsystems.summary(self.sampled.twice_ns, self.sampled.games),
            "sampled_games":self.sampled.games, "sampled_frames":self.sampled.frames,
            "sampled_time_ns":self.sampled.ns(),
            "self_shares":self.shares(|s| (s.self_games, s.self_weight)),
            "inclusive_shares":self.shares(|s| (s.inclusive_games, s.inclusive_weight)),
            "interpretation":"Time is the sum of frame medians across whole routes. Signals overlap; do not add them or attribute route time to counters. Sample shares weight each sampled route by its time, independently of counters. Inclusive shares overlap. Subsystems group leaf modules heuristically; estimated ns/frame scales sample share by mean frame time, not measured cycles or savings."
        })
    }
}
