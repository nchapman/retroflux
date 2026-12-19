//! Compare total elapsed time for the same inputs, not averages of case ratios.
use super::{BTreeMap, CaseReport, Serialize, Side, Stats};

#[derive(Serialize)]
pub(super) struct Comparison<'a> {
    speedup: f64,
    ranked_cases: Vec<Ranking<'a>>,
}

#[derive(Serialize)]
struct Ranking<'a> {
    id: &'a str,
    speedup: f64,
    extra_ms_per_trial: f64,
}

impl<'a> Comparison<'a> {
    pub fn new(all: &BTreeMap<Side, Stats>, cases: &[CaseReport<'a>], trials: u32) -> Option<Self> {
        let speedup = all.get("candidate")?.fps / all.get("reference")?.fps;
        let mut ranked_cases = Vec::with_capacity(cases.len());
        for case in cases {
            let reference = case.summary.get("reference")?;
            let candidate = case.summary.get("candidate")?;
            let extra_ns = candidate.elapsed_ns as f64 - reference.elapsed_ns as f64;
            ranked_cases.push(Ranking {
                id: case.id,
                speedup: candidate.fps / reference.fps,
                extra_ms_per_trial: extra_ns / f64::from(trials) / 1e6,
            });
        }
        ranked_cases.sort_by(|a, b| b.extra_ms_per_trial.total_cmp(&a.extra_ms_per_trial));
        Some(Self {
            speedup,
            ranked_cases,
        })
    }

    pub fn print(&self) {
        println!("\nCandidate throughput: {:.2}× reference", self.speedup);
        println!("Candidate minus reference per trial (largest cost first)");
        for case in &self.ranked_cases {
            println!(
                "  {:+10.3} ms  {:6.2}× throughput  {}",
                case.extra_ms_per_trial, case.speedup, case.id
            );
        }
    }
}
