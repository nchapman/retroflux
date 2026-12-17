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
            let totals = probes
                .get_mut(name)
                .ok_or_else(|| format!("unknown or unrequested transition probe {name:?}"))?;
            let count = count
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("minimum exercised cases must be a positive integer")?;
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

    pub(super) fn print(&self) {
        println!("Transition coverage (outcomes per probe; exercised cases count once):");
        for (name, t) in &self.probes {
            println!(
                "  {name}: {} pass, {} fail, {} blocked, {} skip; {}/{} cases exercised, {} not started",
                t.pass,
                t.fail,
                t.blocked,
                t.skip,
                t.exercised_cases,
                self.selected_cases,
                t.not_started_cases
            );
            for (reason, count) in &t.skip_reasons {
                println!("    skipped {count}: {reason}");
            }
        }
        for detail in &self.unmet {
            println!("BLOCKED coverage: {detail}");
        }
    }
}
