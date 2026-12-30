//! Revisit the original hypotheses by symbol, never by a repeat's rank.
use super::super::Profile;
use super::{Contrast, Counts, MAX_BYTES, Serialize, parse_budgeted};

pub(super) fn parse(inputs: &[(&[u8], &[u8])]) -> Result<Vec<(Profile, Profile)>, String> {
    if !(1..=8).contains(&inputs.len()) {
        return Err("expected 1–8 target/control pairs".into());
    }
    let mut bytes = MAX_BYTES;
    let mut cells = MAX_BYTES / 2;
    let mut read = |input: &[u8]| {
        bytes = bytes
            .checked_sub(input.len())
            .ok_or("combined captures exceed 32 MiB")?;
        let p = parse_budgeted(&[input], &mut cells)?;
        if p.cases.len() != 1 {
            return Err("window contrast requires a single route per capture".to_owned());
        }
        Ok(p)
    };
    let mut pairs: Vec<(Profile, Profile)> = Vec::new();
    for &(target, control) in inputs {
        let (a, b) = (read(target)?, read(control)?);
        for p in [&a, &b] {
            let base = pairs.first().map_or(&a, |pair| &pair.0);
            let (x, y) = (&base.cases[0], &p.cases[0]);
            if p.project != base.project
                || p.revision != base.revision
                || p.toolchain != base.toolchain
                || p.pairing.is_some()
                || p.pair_id.is_some()
                || x.name != y.name
                || x.content_id != y.content_id
                || x.recording_checksum != y.recording_checksum
            {
                return Err(
                    "expected unpaired windows of the same route, recording, build and toolchain"
                        .into(),
                );
            }
        }
        for (prev_a, prev_b) in &pairs {
            for (side, p, prev) in [("target", &a, prev_a), ("control", &b, prev_b)] {
                let (x, y) = (&p.cases[0], &prev.cases[0]);
                if x.first != y.first
                    || x.trials[0].len() != y.trials[0].len()
                    || x.digest != y.digest
                    || x.counters != y.counters
                {
                    return Err(format!(
                        "run {} {side}: interval, digest or frame counters changed",
                        pairs.len() + 1
                    ));
                }
                if x.trials == y.trials && x.stacks == y.stacks {
                    return Err(format!(
                        "run {} {side}: duplicate capture; collect an independent repeat",
                        pairs.len() + 1
                    ));
                }
            }
        }
        pairs.push((a, b));
    }
    Ok(pairs)
}

#[derive(Serialize)]
pub(in crate::profile::analysis) struct Study {
    pub summary: String,
    pub runs: Vec<Run>,
    pub leads: Vec<Trace>,
}

#[derive(Serialize)]
pub(in crate::profile::analysis) struct Run {
    pub mean_ns: [f64; 2],
    pub delta_ns: f64,
    pub trials: [usize; 2],
    pub samples: [u64; 2],
    pub top: Option<String>,
}

#[derive(Serialize)]
pub(in crate::profile::analysis) struct Trace {
    pub symbol: String,
    pub observations: Vec<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_summary: Option<String>,
    pub summary: String,
}

#[derive(Serialize)]
pub(in crate::profile::analysis) struct Observation {
    pub rank: Option<usize>,
    pub hits: [u64; 2],
    pub delta_ns: Option<f64>,
    pub self_ns: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_ratio: Option<f64>,
}

impl Study {
    pub(super) fn new(first: &Contrast) -> Self {
        let leads = first
            .leaves
            .iter()
            .filter(Contrast::eligible)
            .take(3)
            .map(|row| Trace {
                symbol: row.name.clone(),
                observations: vec![],
                event_summary: None,
                summary: String::new(),
            })
            .collect();
        let mut study = Self {
            summary: String::new(),
            runs: vec![],
            leads,
        };
        study.record(first);
        study
    }

    pub(super) fn record(&mut self, contrast: &Contrast) {
        let (a, b) = (&contrast.target, &contrast.control);
        let ranked = || contrast.leaves.iter().filter(Contrast::eligible);
        self.runs.push(Run {
            mean_ns: [a.mean_ns, b.mean_ns],
            delta_ns: a.mean_ns - b.mean_ns,
            trials: [a.trials, b.trials],
            samples: [a.samples, b.samples],
            top: ranked().next().map(|row| row.name.clone()),
        });
        for trace in &mut self.leads {
            let row = contrast.leaves.iter().find(|r| r.name == trace.symbol);
            trace.observations.push(Observation {
                rank: ranked().position(|r| r.name == trace.symbol).map(|i| i + 1),
                hits: row.map_or([0, 0], |r| r.hits),
                delta_ns: row.map(|r| r.delta_ns),
                self_ns: row.map_or([0., 0.], |r| [r.target_ns, r.control_ns]),
                event_ratio: None,
            });
        }
    }

    pub(super) fn finish(&mut self, focus: Option<(&Counts, usize)>) {
        let n = self.runs.len();
        let positive = self.runs.iter().filter(|r| r.delta_ns > 0.).count();
        let low = self
            .runs
            .iter()
            .map(|r| r.delta_ns)
            .fold(f64::INFINITY, f64::min);
        let high = self
            .runs
            .iter()
            .map(|r| r.delta_ns)
            .fold(f64::NEG_INFINITY, f64::max);
        self.summary = format!(
            "Target slower in {positive}/{n} runs · measured gap {:+.2} to {:+.2} µs/frame. Intervals, digests and frame counters matched across runs.",
            low / 1000.,
            high / 1000.
        );
        for (i, trace) in self.leads.iter_mut().enumerate() {
            let first = trace
                .observations
                .iter()
                .filter(|o| o.rank == Some(1))
                .count();
            let supported = trace
                .observations
                .iter()
                .filter(|o| o.hits.iter().all(|h| *h >= 10))
                .count();
            let increases = trace
                .observations
                .iter()
                .filter(|o| o.delta_ns.is_some_and(|d| d > 0.))
                .count();
            trace.summary = format!(
                "Ranked first {first}/{n} · estimated increase {increases}/{n} · ≥10 hits on both sides {supported}/{n}"
            );
            if let Some((counts, _)) = focus.filter(|(_, lead)| *lead == i + 1) {
                for o in &mut trace.observations {
                    o.event_ratio = counts.rate(o.self_ns, o.hits).map(|rate| rate.ratio);
                }
                let ratios: Vec<_> = trace
                    .observations
                    .iter()
                    .filter_map(|o| o.event_ratio)
                    .collect();
                let direction = if ratios.iter().any(|v| *v > 1.) && ratios.iter().any(|v| *v < 1.)
                {
                    "direction reversed"
                } else if ratios.len() < 2 {
                    "insufficient repeats"
                } else if ratios.iter().all(|v| *v > 1.) {
                    "higher in all supported runs"
                } else if ratios.iter().all(|v| *v < 1.) {
                    "lower in all supported runs"
                } else {
                    "includes equal estimates"
                };
                trace.event_summary = Some(format!(
                    "Per event: {direction} · {}/{n} supported",
                    ratios.len()
                ));
            }
        }
    }
}
