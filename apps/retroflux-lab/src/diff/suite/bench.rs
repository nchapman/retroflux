//! Coordinator only: never load a plugin or time a socket round trip here.
mod comparison;
mod stats;
pub(crate) mod worker;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command, value_parser};
use serde::Serialize;

use super::{AppResult, Case, Core, Difference, Frozen, Pin, digest, evaluate, parent};
use comparison::Comparison;
use stats::{Pool, Stats, Window};
use worker::{Measurement, Request};

pub(super) fn command(cmd: Command) -> Command {
    let count = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .value_name("N")
            .value_parser(value_parser!(u64).range(1..))
    };
    cmd.group(
        ArgGroup::new("cores")
            .args(["reference", "candidate", "suite"])
            .required(true)
            .multiple(true),
    )
    .mut_arg("candidate-option", |arg| arg.requires("candidate"))
    .arg(
        Arg::new("paired")
            .long("paired")
            .requires("suite")
            .conflicts_with("wait-for-profiler")
            .action(ArgAction::SetTrue)
            .help("Also time the project's pinned reference (default: candidate only)"),
    )
    .arg(
        Arg::new("verify-first")
            .long("verify-first")
            .conflicts_with("wait-for-profiler")
            .action(ArgAction::SetTrue)
            .help("Require both cores to match each complete selected route before timing"),
    )
    .arg(
        Arg::new("trials")
            .long("trials")
            .value_name("N")
            .value_parser(value_parser!(u32).range(1..))
            .help("Fresh runs per core and case (default 5, or 1 with --wait-for-profiler)"),
    )
    .arg(
        count("from-frame")
            .default_value("1")
            .help("First measured frame, one-based; replay earlier inputs untimed"),
    )
    .arg(count("frames").help("Exact number of measured frames per recording (default: to end)"))
    .arg(
        Arg::new("per-frame")
            .long("per-frame")
            .requires("json")
            .action(ArgAction::SetTrue)
            .help("Include individual recording frame numbers and timings in JSON"),
    )
    .mut_arg("verbose-core-logs", |arg| {
        arg.help("Include DEBUG and INFO core logs in workers (can distort timings)")
    })
    .arg(
        Arg::new("wait-for-profiler")
            .long("wait-for-profiler")
            .requires("case")
            .action(ArgAction::SetTrue)
            .help("Show PID and wait for Enter after pre-roll (one core, case and trial)"),
    )
}

type Side = &'static str;

pub(crate) struct ProjectBench<'a> {
    pub lock: &'a Path,
    pub reference: Option<&'a Path>,
    pub candidate: &'a Path,
    pub options: &'a [String],
}

struct Library<'a> {
    side: Side,
    path: &'a Path,
    options: &'a [String],
    hash: String,
}

impl Library<'_> {
    fn checked(&self) -> AppResult<()> {
        if digest(self.path)? != self.hash {
            return Err(format!("{} library changed during benchmark", self.side).into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Verification<'a> {
    compare: &'a str,
    frames: u64,
    candidate_options: BTreeMap<String, String>,
    differences: Vec<Difference>,
}

#[derive(Serialize)]
struct Sample {
    frame: u64,
    ns: u64,
}

#[derive(Serialize)]
struct Trial {
    trial: u32,
    side: Side,
    pid: u32,
    pre_roll: u64,
    measured_frames: usize,
    shutdown: bool,
    effective_options: BTreeMap<String, String>,
    stats: Option<Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    samples: Option<Vec<Sample>>,
}

#[derive(Serialize)]
struct CaseReport<'a> {
    id: &'a str,
    from_frame: u64,
    frames: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    verification: Option<Verification<'a>>,
    trials: Vec<Trial>,
    summary: BTreeMap<Side, Stats>,
    slowest_window: BTreeMap<Side, Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl CaseReport<'_> {
    fn record(&mut self, trial: u32, side: Side, result: &Measurement, raw: bool) -> AppResult<()> {
        let times = &result.frame_ns;
        let stats = (!times.is_empty() && result.elapsed_ns > 0).then(|| {
            let mut pool = Pool::default();
            pool.add(result.elapsed_ns, times);
            pool.finish()
        });
        let samples = raw.then(|| {
            (self.from_frame..)
                .zip(times)
                .map(|(frame, &ns)| Sample { frame, ns })
                .collect()
        });
        self.trials.push(Trial {
            trial,
            side,
            pid: result.pid,
            pre_roll: result.pre_roll,
            measured_frames: times.len(),
            shutdown: result.shutdown,
            effective_options: result.options.clone(),
            stats,
            samples,
        });
        if result.pre_roll != self.from_frame - 1 || times.len() as u64 != self.frames {
            return Err(format!(
                "short replay: pre-roll {}/{}, measured {}/{} frames",
                result.pre_roll,
                self.from_frame - 1,
                times.len(),
                self.frames
            )
            .into());
        }
        if result.elapsed_ns == 0 {
            return Err("no elapsed time; select a longer interval".into());
        }
        Ok(())
    }
}

struct Bench<'a> {
    root: &'a Path,
    cores: Vec<Library<'a>>,
    trials: u32,
    wait: bool,
    raw: bool,
    verbose: bool,
    firmware: &'a crate::firmware::Firmware,
}

impl Bench<'_> {
    fn verify<'a>(&'a self, case: &'a Case, pin: &Pin) -> AppResult<Verification<'a>> {
        let [reference, candidate] = self.cores.as_slice() else {
            return Err("--verify-first requires both cores".into());
        };
        let core = |library: &'a Library<'a>| Core {
            path: library.path,
            options: library.options,
            firmware: self.firmware,
        };
        reference.checked()?;
        candidate.checked()?;
        let outcome = evaluate(
            self.root,
            case,
            &core(reference),
            Some(&core(candidate)),
            Some(pin),
            Some(self.verbose),
        )?;
        Ok(Verification {
            compare: &case.compare,
            frames: outcome.frame,
            candidate_options: outcome.candidate_options,
            differences: outcome.differences,
        })
    }

    fn measure(
        &self,
        case: &Case,
        pin: &Pin,
        row: &mut CaseReport<'_>,
        totals: &mut BTreeMap<Side, Pool>,
    ) -> AppResult<()> {
        let rumble =
            super::super::channels(&case.compare)?.contains(&super::super::Channel::Rumble);
        let mut order: Vec<_> = self.cores.iter().collect();
        let mut pools: BTreeMap<Side, Pool> = BTreeMap::new();
        for trial in 1..=self.trials {
            // AB, BA, AB ...; never overlap two sessions, even for pre-roll.
            for core in &order {
                let side = core.side;
                core.checked()?;
                let request = Request {
                    rumble,
                    reference: side == "reference",
                    core: core.path.to_owned(),
                    options: core.options.to_vec(),
                    content: case.content.as_ref().map(|p| self.root.join(p)),
                    recording: self.root.join(&case.recording),
                    recording_checksum: pin.recording_checksum.clone(),
                    recording_frames: pin.frames,
                    content_id: pin.content.clone(),
                    expected_options: if side == "reference" {
                        Some(pin.options.clone())
                    } else if let Some(verified) = &row.verification {
                        Some(verified.candidate_options.clone())
                    } else {
                        row.trials
                            .iter()
                            .find(|t| t.side == side)
                            .map(|t| t.effective_options.clone())
                    },
                    from_frame: row.from_frame,
                    frames: row.frames,
                };
                let measurement = worker::measure(&request, self.wait, self.verbose, self.firmware)
                    .map_err(|e| format!("{side} trial {trial}: {e}"))?;
                row.record(trial, side, &measurement, self.raw)
                    .map_err(|e| format!("{side} trial {trial}: {e}"))?;
                pools
                    .entry(side)
                    .or_default()
                    .add(measurement.elapsed_ns, &measurement.frame_ns);
                totals
                    .entry(side)
                    .or_default()
                    .add(measurement.elapsed_ns, &measurement.frame_ns);
            }
            order.reverse();
        }
        for (&side, pool) in &pools {
            if let Some(window) = pool.slowest_window(row.from_frame, usize::try_from(row.frames)?)
            {
                row.slowest_window.insert(side, window);
            }
        }
        row.summary = summarize(pools);
        Ok(())
    }
}

fn summarize(pools: BTreeMap<Side, Pool>) -> BTreeMap<Side, Stats> {
    pools
        .into_iter()
        .map(|(side, pool)| (side, pool.finish()))
        .collect()
}

#[derive(Serialize)]
struct Report<'a> {
    version: u8,
    action: &'static str,
    verification_requested: bool,
    correctness_checked: bool,
    timing_unit: &'static str,
    profiler_wait: bool,
    core_log_level: &'static str,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    firmware: &'a crate::firmware::Pins,
    lock_checksum: &'a str,
    core_blake3: BTreeMap<Side, String>,
    trials_per_core: u32,
    cases: Vec<CaseReport<'a>>,
    aggregate: Option<BTreeMap<Side, Stats>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Comparison<'a>>,
    exit_code: u8,
}

fn print_header() {
    println!(
        "  {:>15} {:>9} {:>10} {:>10} {:>10} {:>10} {:>10}",
        "core", "frames", "fps", "mean µs", "median µs", "p95 µs", "p99 µs"
    );
}

fn print_stats(label: &str, stats: &Stats) {
    println!(
        "  {label:>15} {:>9} {:>10.1} {:>10.2} {:>10.2} {:>10.2} {:>10.2}",
        stats.frames,
        stats.fps,
        stats.mean_ns / 1000.,
        stats.median_ns as f64 / 1000.,
        stats.p95_ns as f64 / 1000.,
        stats.p99_ns as f64 / 1000.
    );
}

fn print_summary(summary: &BTreeMap<Side, Stats>) {
    for (side, stats) in summary {
        print_stats(side, stats);
    }
    if let (Some(reference), Some(candidate)) = (summary.get("reference"), summary.get("candidate"))
    {
        println!(
            "  Candidate time per frame: {:.2}× reference",
            candidate.mean_ns / reference.mean_ns
        );
    }
}

impl Report<'_> {
    fn print(&self) {
        println!(
            "{}\nSuite {}",
            if self.correctness_checked {
                "Parity checked on complete selected routes before timing."
            } else if self.verification_requested {
                "Verification failed or blocked — no timings collected."
            } else {
                "Timing only — use suite run for correctness."
            },
            self.lock_checksum
        );
        for (side, hash) in &self.core_blake3 {
            println!("{side} {hash}");
        }
        for case in &self.cases {
            println!(
                "\n{} · frames {}–{}",
                case.id,
                case.from_frame,
                case.from_frame + (case.frames - 1)
            );
            if let Some(check) = &case.verification {
                println!("  Parity check: frame {} ({})", check.frames, check.compare);
                for difference in &check.differences {
                    println!("  DIFFERENCE: {difference}");
                }
            }
            if !case.trials.is_empty() {
                print_header();
            }
            for t in &case.trials {
                if let Some(stats) = &t.stats {
                    print_stats(&format!("#{} {}", t.trial, t.side), stats);
                }
            }
            if let Some(error) = &case.error {
                println!("  BLOCKED: {error}");
                continue;
            }
            if self.trials_per_core > 1 || case.summary.len() > 1 {
                print_summary(&case.summary);
            }
            for (side, window) in &case.slowest_window {
                println!(
                    "  Slowest {side} window: --case {} --from-frame {} --frames {}",
                    case.id, window.from_frame, window.frames
                );
            }
        }
        if self.cases.len() > 1
            && let Some(totals) = &self.aggregate
        {
            println!("\nAll selected cases (frame-weighted)");
            print_header();
            print_summary(totals);
        }
        if let Some(comparison) = &self.comparison {
            comparison.print();
        }
    }
}

pub(crate) fn run(
    args: &ArgMatches,
    project: Option<ProjectBench<'_>>,
    local: Option<&crate::firmware::Sources>,
) -> AppResult<u8> {
    let path = match &project {
        Some(project) => project.lock,
        None => args.get_one::<PathBuf>("manifest").unwrap(),
    };
    let frozen = Frozen::load(path)?;
    let firmware = crate::firmware::Firmware::suite(args, local, &frozen.plan.firmware)?;
    let candidate_options = match &project {
        Some(project) => project.options.to_vec(),
        None => args
            .get_many::<String>("candidate-option")
            .into_iter()
            .flatten()
            .cloned()
            .collect(),
    };
    let mut cores = Vec::new();
    let mut hashes = BTreeMap::new();
    for (side, options) in [
        ("reference", &frozen.plan.reference_options),
        ("candidate", &candidate_options),
    ] {
        let library = match &project {
            Some(project) if side == "reference" => project.reference,
            Some(project) => Some(project.candidate),
            None => args.get_one::<PathBuf>(side).map(PathBuf::as_path),
        };
        if let Some(path) = library {
            let hash = digest(path)?;
            if side == "reference" && hash != frozen.reference_blake3 {
                return Err("reference library differs from frozen build".into());
            }
            hashes.insert(side, hash.clone());
            cores.push(Library {
                hash,
                side,
                path,
                options,
            });
        }
    }
    let verify = args.get_flag("verify-first");
    if verify && cores.len() != 2 {
        return Err("--verify-first requires --paired or both --reference and --candidate".into());
    }
    let wait = args.get_flag("wait-for-profiler");
    let trials = args
        .get_one::<u32>("trials")
        .copied()
        .unwrap_or(if wait { 1 } else { 5 });
    if wait && (cores.len() != 1 || trials != 1) {
        return Err("--wait-for-profiler requires one core and one trial".into());
    }
    let bench = Bench {
        firmware: &firmware,
        root: parent(path),
        cores,
        trials,
        wait,
        raw: args.get_flag("per-frame"),
        verbose: args.get_flag("verbose-core-logs"),
    };
    let from_frame = *args.get_one::<u64>("from-frame").unwrap();
    let single = args.get_one::<String>("case");
    let mut selected = Vec::new();
    for case in &frozen.plan.cases {
        if (args.get_flag("fast") && !case.fast) || single.is_some_and(|id| id != &case.id) {
            continue;
        }
        let pin = &frozen.expected[&case.id];
        let available = pin.frames.saturating_sub(from_frame - 1);
        let frames = args.get_one::<u64>("frames").copied().unwrap_or(available);
        if frames == 0 || frames > available {
            return Err(format!(
                "{}: interval outside recording ({} frames)",
                case.id, pin.frames
            )
            .into());
        }
        selected.push((case, pin, frames));
    }
    if selected.is_empty() {
        return Err("no cases match this selection".into());
    }
    let mut totals = BTreeMap::new();
    let mut cases = Vec::new();
    let mut exit_code = 0;
    for &(case, pin, frames) in &selected {
        let mut row = CaseReport {
            id: &case.id,
            from_frame,
            frames,
            verification: None,
            trials: Vec::new(),
            summary: BTreeMap::new(),
            slowest_window: BTreeMap::new(),
            error: None,
        };
        if verify {
            match bench.verify(case, pin) {
                Ok(check) => {
                    if !check.differences.is_empty() {
                        exit_code = exit_code.max(1);
                    }
                    row.verification = Some(check);
                }
                Err(error) => {
                    row.error = Some(error.to_string());
                    exit_code = 2;
                }
            }
        }
        cases.push(row);
    }
    let correctness_checked = verify && exit_code == 0;
    if exit_code == 0 {
        for ((case, pin, _), row) in selected.into_iter().zip(&mut cases) {
            if let Err(error) = bench.measure(case, pin, row, &mut totals) {
                row.error = Some(error.to_string());
                exit_code = 2;
            }
        }
    }
    let aggregate = (exit_code == 0).then(|| summarize(totals));
    let comparison = aggregate
        .as_ref()
        .and_then(|all| Comparison::new(all, &cases, trials));
    let report = Report {
        version: 1,
        action: "bench",
        firmware: &firmware.pins,
        verification_requested: verify,
        correctness_checked,
        timing_unit: "ns",
        profiler_wait: wait,
        core_log_level: if bench.verbose { "debug" } else { "warn" },
        lock_checksum: &frozen.checksum,
        core_blake3: hashes,
        trials_per_core: trials,
        cases,
        aggregate,
        comparison,
        exit_code,
    };
    if args.get_flag("json") {
        serde_json::to_writer(std::io::stdout().lock(), &report)?;
        println!();
    } else {
        crate::firmware::print(&firmware.pins);
        report.print();
    }
    Ok(exit_code)
}
