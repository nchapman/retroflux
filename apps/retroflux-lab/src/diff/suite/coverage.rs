//! Lifecycle evidence is independent of the case verdict and coverage tags.
use std::collections::BTreeMap;

use clap::ArgMatches;
use serde::Serialize;

use super::{AppResult, Row, transitions};

#[derive(Default, Serialize)]
struct Totals {
    pass: usize,
    fail: usize,
    blocked: usize,
    skip: usize,
    skip_reasons: BTreeMap<String, usize>,
    not_started_cases: usize,
    exercised_cases: usize,
    minimum_cases: Option<usize>,
}

#[derive(Serialize)]
pub(super) struct Coverage {
    selected_cases: usize,
    probes: BTreeMap<&'static str, Totals>,
    unmet: Vec<String>,
}

impl Coverage {
    pub(super) fn new(args: &ArgMatches) -> AppResult<Self> {
        let mut probes: BTreeMap<_, _> = transitions::requested(args)
            .into_iter()
            .map(|name| (name, Totals::default()))
            .collect();
        for requirement in args
            .get_many::<String>("min-exercised")
            .into_iter()
            .flatten()
        {
            let (name, count) = requirement
                .split_once('=')
                .ok_or("expected --min-exercised PROBE=CASES")?;
            let totals = probes.get_mut(name).ok_or_else(|| {
                let hint = match name {
                    "save-ownership" => "enable it with --host-owned-saves",
                    "full-context" => "add --full-context or --host-owned-saves",
                    "state" => "--host-owned-saves replaces state with save-ownership",
                    _ => "choose a probe in this run",
                };
                let available = transitions::requested(args).join(", ");
                format!(
                    "--min-exercised: invalid probe {name:?}; {hint}. Active probes: {available}"
                )
            })?;
            let count = count
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("--min-exercised: expected PROBE=CASES with a positive case count")?;
            if totals.minimum_cases.replace(count).is_some() {
                return Err(format!("duplicate --min-exercised for {name}").into());
            }
        }
        Ok(Self {
            selected_cases: 0,
            probes,
            unmet: vec![],
        })
    }

    pub(super) fn summarize(&mut self, rows: &[Row<'_>]) {
        self.selected_cases = rows.len();
        for (name, totals) in &mut self.probes {
            for row in rows {
                let mut started = false;
                let mut exercised = false;
                for probe in row.transitions.iter().filter(|p| p.name == *name) {
                    started = true;
                    match probe.status {
                        "pass" => totals.pass += 1,
                        "fail" => totals.fail += 1,
                        "blocked" => totals.blocked += 1,
                        "skip" => {
                            totals.skip += 1;
                            *totals.skip_reasons.entry(probe.detail.clone()).or_default() += 1;
                        }
                        _ => unreachable!("unknown transition outcome"),
                    }
                    exercised |= probe.exercised;
                }
                totals.not_started_cases += usize::from(!started);
                totals.exercised_cases += usize::from(exercised);
            }
            if let Some(minimum) = totals.minimum_cases
                && totals.exercised_cases < minimum
            {
                self.unmet.push(format!(
                    "{name}: exercised {} of {} selected cases; need at least {minimum}",
                    totals.exercised_cases, self.selected_cases
                ));
            }
        }
    }

    pub(super) fn insufficient(&self) -> bool {
        !self.unmet.is_empty()
    }

    pub(super) fn has_skips(&self) -> bool {
        self.probes.values().any(|t| t.skip > 0)
    }

    pub(super) fn print(&self) {
        println!("\nTransition coverage (outcomes by probe; exercised cases count once)");
        println!(
            "{:<15} {:>5}  {:>5}  {:>7}  {:>5}  {:>11}  {:>11}",
            "Probe", "Pass", "Fail", "Blocked", "Skip", "Exercised", "Not started"
        );
        for (name, t) in &self.probes {
            println!(
                "{name:<15} {:>5}  {:>5}  {:>7}  {:>5}  {:>11}  {:>11}",
                t.pass,
                t.fail,
                t.blocked,
                t.skip,
                format!("{}/{}", t.exercised_cases, self.selected_cases),
                t.not_started_cases
            );
        }
        for (name, t) in &self.probes {
            for (reason, count) in &t.skip_reasons {
                println!("  {name}: skipped {count} — {reason}");
            }
        }
        for detail in &self.unmet {
            println!("BLOCKED coverage: {detail}");
        }
    }
}
