//! Batch preparation and offline acceptance for local gameplay recordings.
pub(crate) mod bench;
pub(crate) mod boot;
mod coverage;
mod evaluate;
mod fast_mode;
mod replay_memory;
pub(crate) use bench::worker as bench_worker;
pub(crate) mod manifest;
mod transitions;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_libretro::CoreLogLevel;
use serde::Serialize;
use serde_json::json;

use super::{AppResult, Difference, Replay, playtest};
pub(crate) use evaluate::{Core, open_recording};
use evaluate::{Views, evaluate};
use manifest::{Case, Frozen, Inspection, Pin, Plan, parent};

pub(crate) fn verbose_core_logs() -> Arg {
    Arg::new("verbose-core-logs")
        .long("verbose-core-logs")
        .action(ArgAction::SetTrue)
        .help("Include DEBUG and INFO core logs in replay workers")
}

pub(super) fn replay_log_level(verbose: bool) -> CoreLogLevel {
    if verbose {
        CoreLogLevel::Debug
    } else {
        CoreLogLevel::Warn
    }
}

pub(super) fn command(reference: Arg, candidate: Arg, candidate_option: Arg) -> Command {
    let action = |name: &'static str, about: &'static str| {
        let mut manifest = Arg::new("manifest");
        if name != "bench" {
            manifest = manifest.requires("reference");
        }
        if matches!(name, "run" | "transitions") {
            manifest = manifest.requires("candidate");
        }
        if name == "freeze" {
            manifest = manifest.requires_all(["review", "output"]);
        }
        Command::new(name)
            .about(about)
            .arg(crate::project::suite_arg())
            .arg(crate::firmware::argument().requires("manifest"))
            .arg(
                manifest
                    .help(if matches!(name, "run" | "transitions" | "bench") {
                        "Frozen suite from 'suite freeze'"
                    } else {
                        "Local suite plan (JSON)"
                    })
                    .value_name(if matches!(name, "run" | "transitions" | "bench") {
                        "LOCK"
                    } else {
                        "PLAN"
                    })
                    .value_parser(value_parser!(PathBuf)),
            )
            .arg(reference.clone().required(false).requires("manifest"))
            .arg(
                Arg::new("json")
                    .long("json")
                    .action(ArgAction::SetTrue)
                    .help("Write the batch report as JSON to stdout"),
            )
    };
    let single = Arg::new("case")
        .long("case")
        .value_name("ID")
        .help("Select one case by ID");
    let replay = |name, about| {
        action(name, about)
            .arg(verbose_core_logs())
            .arg(candidate.clone().required(false).requires("manifest"))
            .arg(candidate_option.clone().requires("manifest"))
            .arg(single.clone())
            .arg(
                Arg::new("fast")
                    .long("fast")
                    .action(ArgAction::SetTrue)
                    .conflicts_with("case")
                    .help("Run only cases marked fast"),
            )
    };
    Command::new("suite")
        .about("Generate, review, freeze and compare local gameplay suites")
        .subcommand_required(true)
        .subcommand(fast_mode::command(candidate.clone(), candidate_option.clone(), single.clone()))
        .subcommand(crate::project::list_command())
        .subcommand(crate::project::saves_command())
        .subcommand(crate::project::workload::command(single.clone()))
        .subcommand(
            action(
                "generate",
                "Create verified recordings at the paths in a trusted plan",
            )
            .arg(single.clone())
            .arg(crate::project::trial_arg())
            .arg(Arg::new("mode").long("mode").requires("trial"))
            .arg(
                Arg::new("player")
                    .long("player")
                    .default_value("novelty")
                    .value_parser(["first", "novelty", "model"]),
            )
            .args(playtest::endpoint_args()),
        )
        .subcommand(action(
            "inspect",
            "Replay the reference twice and review coverage before freezing",
        ).arg(crate::project::trial_arg()))
        .subcommand(
            action(
                "freeze",
                "Pin reviewed cases after two matching reference replays",
            )
            .arg(crate::project::trial_arg())
            .arg(
                Arg::new("expect-lock-sha256")
                    .long("expect-lock-sha256")
                    .requires("manifest")
                    .value_name("HEX")
                    .value_parser(|value: &str| {
                        if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
                            Ok(value.to_owned())
                        } else {
                            Err("expected a 64-digit SHA-256")
                        }
                    })
                    .help("Restore only an exact approved lock (current or legacy format)"),
            )
            .arg(
                Arg::new("review")
                    .long("review")
                    .requires("manifest")
                    .value_parser(value_parser!(PathBuf))
                    .value_name("REPORT")
                    .help("Approved JSON report from suite inspect --json"),
            )
            .arg(
                Arg::new("output")
                    .long("output")
                    .requires("manifest")
                    .value_parser(value_parser!(PathBuf))
                    .value_name("NEW_LOCK")
                    .help("New lock file in the plan directory"),
            ),
        )
        .subcommand(bench::command(replay(
            "bench",
            "Time frozen gameplay; optionally compare both cores before timing",
        )))
        .subcommand(crate::project::selection(replay(
            "run",
            "Compare a candidate against a frozen suite without a player",
        )))
        .subcommand(
            crate::project::selection(replay(
                "transitions",
                "Check reset, state replay and battery persistence on frozen recordings",
            ))
            .after_help("Examples (append to the required arguments):
  --case intro --checkpoint 0 --checkpoint 120 --replay-length 30
  --host-owned-saves --discover-save-change --min-exercised save-ownership=1

Exit: 0 passed (may include skips), 1 mismatch, 2 blocked or coverage unmet.")
            .arg(
                Arg::new("verbose")
                    .short('v')
                    .long("verbose")
                    .action(ArgAction::SetTrue)
                    .help("Show full hashes, sizes and timings (always in JSON)"),
            )
            .arg(
                Arg::new("min-exercised")
                    .long("min-exercised")
                    .help_heading("Coverage")
                    .value_name("PROBE=CASES")
                    .action(ArgAction::Append)
                    .help("Require distinct cases per probe (repeatable)\nDefault probes: reset, state, battery"),
            )
            .arg(
                Arg::new("replay-memory")
                    .long("replay-memory")
                    .help_heading("Restore checks")
                    .value_name("CHANNELS")
                    .help("Check memory on restore and every step\nComma-separated: system,vram,save,rtc\nSave and RTC require full-context replay"),
            )
            .arg(
                Arg::new("checkpoint")
                    .long("checkpoint")
                    .help_heading("Replay window")
                    .action(ArgAction::Append)
                    .value_name("STEP")
                    .value_parser(value_parser!(u64))
                    .help("Capture after STEP steps (0 = load)\nDefault: halfway. Repeat up to 16 times"),
            )
            .arg(
                Arg::new("discover-save-change")
                    .long("discover-save-change")
                    .help_heading("Replay window")
                    .action(ArgAction::SetTrue)
                    .conflicts_with("checkpoint")
                    .help("End at the first save RAM or RTC change\nUse instead of --checkpoint"),
            )
            .arg(
                Arg::new("replay-length")
                    .long("replay-length")
                    .help_heading("Replay window")
                    .value_name("STEPS")
                    .value_parser(value_parser!(u64).range(1..=3600))
                    .default_value("60")
                    .help("Maximum live steps per window (1–3600)"),
            )
            .arg(
                Arg::new("full-context")
                    .long("full-context")
                    .help_heading("Restore checks")
                    .action(ArgAction::SetTrue)
                    .help("Add full-context: restore save RAM and RTC before state"),
            )
            .arg(
                Arg::new("host-owned-saves")
                    .long("host-owned-saves")
                    .help_heading("Restore checks")
                    .conflicts_with("full-context")
                    .action(ArgAction::SetTrue)
                    .help("Replace state with save-ownership and full-context\nCheck that state load preserves live saves"),
            ),
        )
}

pub(crate) fn run(args: &ArgMatches) -> ExitCode {
    let (action, args) = args.subcommand().expect("required by clap");
    if matches!(action, "list" | "saves" | "workload") || !args.contains_id("manifest") {
        return crate::project::exit(crate::project::run(action, args));
    }
    if action == "fast-mode" {
        return crate::project::exit(fast_mode::run(args));
    }
    if action == "bench" {
        return crate::project::exit(bench::run(args, None, None));
    }
    let verbose =
        matches!(action, "run" | "transitions").then(|| args.get_flag("verbose-core-logs"));
    crate::project::exit(
        batch(action, args, None, None, verbose).map(|(code, report)| {
            if let Some(report) = report {
                println!("{report}");
            }
            code
        }),
    )
}

// Edited input cannot use the frozen observations or route annotations.
// Keep the ordinary cold comparison, including content and teardown checks.
pub(crate) fn variant(
    root: &Path,
    case: &Case,
    pin: &Pin,
    recording: &Path,
    reference: &Core<'_>,
    candidate: &Core<'_>,
) -> AppResult<serde_json::Value> {
    let mut edited = case.clone();
    edited.recording = recording.canonicalize()?;
    edited.decisions = None;
    edited.hold = None;
    edited.milestones.clear();
    let outcome = evaluate(root, &edited, reference, Some(candidate), None, None)?;
    if outcome.pin.content != pin.content || outcome.pin.options != pin.options {
        return Err("reference content or options changed since freeze".into());
    }
    let details: Vec<_> = outcome
        .differences
        .iter()
        .map(ToString::to_string)
        .collect();
    Ok(
        json!({"frame": outcome.frame, "differences": outcome.differences, "details": details,
        "recording_checksum": outcome.pin.recording_checksum}),
    )
}

pub(crate) fn digest(path: &Path) -> AppResult<String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(blake3::Hasher::new()
        .update_reader(file)?
        .finalize()
        .to_string())
}

// Parse with the ordinary playtest command so choices, limits and trust
// checks cannot drift. No shell, plugin path or endpoint supplied by JSON.
fn generate(
    root: &Path,
    case: &Case,
    core: &Core<'_>,
    args: &ArgMatches,
    endpoint: Option<&str>,
) -> AppResult<()> {
    let (decisions, hold) = case
        .decisions
        .zip(case.hold)
        .ok_or("generation requires decisions and hold")?;
    let player = args.get_one::<String>("player").unwrap();
    let mut argv = vec![
        "playtest".into(),
        "--core".into(),
        core.path.as_os_str().to_owned(),
        "--record-input".into(),
        root.join(&case.recording).into_os_string(),
        format!("--decisions={decisions}").into(),
        format!("--hold={hold}").into(),
        format!("--player={player}").into(),
    ];
    if let Some(endpoint) = endpoint {
        argv.push(format!("--goal={}", case.goal).into());
        argv.push(format!("--endpoint={endpoint}").into());
    }
    if super::channels(&case.compare)?.contains(&super::Channel::Rumble) {
        argv.push("--rumble".into());
    }
    if case.single_pad {
        argv.push("--single-pad".into());
    }
    for value in &case.reference_controllers {
        argv.push(format!("--reference-controller={value}").into());
    }
    for value in &case.candidate_controllers {
        argv.push(format!("--candidate-controller={value}").into());
    }
    for choice in &case.choices {
        argv.push(format!("--choice={choice}").into());
    }
    for value in core.options {
        argv.push(format!("--set-option={value}").into());
    }
    if let Some(content) = &case.content {
        argv.push("--".into());
        argv.push(root.join(content).into_os_string());
    }
    let matches = crate::cli()
        .find_subcommand("playtest")
        .unwrap()
        .clone()
        .try_get_matches_from(argv)?;
    playtest::run_with_firmware(&matches, core.firmware)
}

#[derive(Serialize)]
struct Row<'a> {
    id: &'a str,
    status: &'static str,
    frame: Option<u64>,
    expected_frames: Option<u64>,
    compare: &'a str,
    details: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    differences: Vec<Difference>,
    tags: &'a BTreeSet<String>,
    milestones: &'a [manifest::Milestone],
    video: Option<Views>,
    duplicate_of: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    transitions: Vec<transitions::Probe>,
}

impl<'a> Row<'a> {
    fn new(case: &'a Case) -> Self {
        Self {
            id: &case.id,
            status: "pass",
            frame: None,
            expected_frames: case.decisions.zip(case.hold).map(|(n, h)| u64::from(n * h)),
            compare: &case.compare,
            details: vec![],
            differences: vec![],
            tags: &case.tags,
            milestones: &case.milestones,
            video: None,
            duplicate_of: None,
            transitions: Vec::new(),
        }
    }

    fn print(&self, verbose: bool) {
        print!("{} {}", self.status.to_uppercase(), self.id);
        if let Some(frame) = self.frame {
            print!(" at frame {frame}");
            if let Some(end) = self.expected_frames
                && end != frame
            {
                print!("/{end}");
            }
            print!(" ({})", self.compare);
        }
        if let Some(views) = &self.video {
            print!(
                "; {} distinct video observations, {} unchanged final frames",
                views.distinct, views.unchanged_tail
            );
        }
        if let Some(other) = &self.duplicate_of {
            print!("; same recording as {other}");
        }
        println!();
        for probe in &self.transitions {
            probe.print(verbose);
        }
        for detail in &self.details {
            println!("  {detail}");
        }
    }
}

#[derive(Default)]
struct Evidence {
    pin: Option<Pin>,
    review_id: Option<String>,
    checksum: Option<String>,
}

#[derive(Default)]
struct Results {
    pins: BTreeMap<String, Pin>,
    reviewed: BTreeMap<String, String>,
    recordings: BTreeMap<String, String>,
    covered: BTreeSet<String>,
}

impl Results {
    // Merge in manifest order, not completion order: the first successful
    // occurrence of a recording owns all later duplicate references.
    fn record(&mut self, row: &mut Row<'_>, evidence: Evidence) {
        if let Some(pin) = evidence.pin {
            self.pins.insert(row.id.to_owned(), pin);
        }
        if let Some(review) = evidence.review_id {
            self.reviewed.insert(row.id.to_owned(), review);
        }
        if let Some(checksum) = evidence.checksum {
            if let Some(previous) = self.recordings.get(&checksum) {
                row.duplicate_of = Some(previous.clone());
            } else {
                self.recordings.insert(checksum, row.id.to_owned());
            }
            self.covered.extend(row.tags.iter().cloned());
        }
    }
}

// Claim one case at a time so short routes need not wait for a long chunk.
// Each slot has a single owner; the lock is never held during core execution.
fn run_cases<T: Send>(
    slots: &mut [T],
    jobs: usize,
    visit: impl Fn(&mut T) + Sync,
) -> std::io::Result<()> {
    let workers = jobs.min(slots.len());
    if workers <= 1 {
        slots.iter_mut().for_each(visit);
        return Ok(());
    }
    let pending = std::sync::Mutex::new(slots.iter_mut());
    let drain = || loop {
        let next = pending.lock().unwrap().next();
        let Some(slot) = next else { break };
        visit(slot);
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            std::thread::Builder::new().spawn_scoped(scope, drain)?;
        }
        drain();
        Ok(())
    })
}

#[test]
fn two_jobs_overlap_and_reuse_workers_without_reordering_slots() {
    let (tx, rx) = std::sync::mpsc::channel();
    let rx = std::sync::Mutex::new(rx);
    let mut slots: Vec<_> = (0..10).map(|i| (i, None)).collect();
    run_cases(&mut slots, 2, |(index, owner)| {
        assert!(owner.replace(std::thread::current().id()).is_none());
        match *index {
            0 => rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
            1 => tx.send(()).unwrap(),
            _ => {}
        }
    })
    .unwrap();
    let owners: std::collections::HashSet<_> =
        slots.into_iter().map(|(_, owner)| owner.unwrap()).collect();
    assert_eq!(owners.len(), 2);
}

struct Batch<'a> {
    verbose_core_logs: Option<bool>,
    action: &'a str,
    args: &'a ArgMatches,
    root: &'a Path,
    reference: Core<'a>,
    candidate: Option<Core<'a>>,
    expected: &'a BTreeMap<String, Pin>,
    review: Option<Inspection>,
    endpoint: Option<String>,
    replay_memory: Vec<super::Channel>,
}

impl Batch<'_> {
    fn visit(&self, case: &Case, row: &mut Row<'_>, evidence: &mut Evidence) -> AppResult<()> {
        if self.action == "transitions" {
            return transitions::run(self, case, row);
        }
        let checksum = if self.action == "generate" {
            generate(
                self.root,
                case,
                &self.reference,
                self.args,
                self.endpoint.as_deref(),
            )?;
            let recording = Replay::open(&self.root.join(&case.recording))?;
            row.frame = Some(recording.frames());
            if Some(recording.frames()) != row.expected_frames {
                return Err(
                    "core stopped before the generation budget; review the short recording".into(),
                );
            }
            blake3::Hash::from(recording.checksum()).to_string()
        } else {
            if self.action == "freeze" && case.milestones.is_empty() {
                return Err("review the recording and supply at least one milestone".into());
            }
            let expected = self.expected.get(&case.id);
            if let Some(pin) = expected {
                row.expected_frames = Some(pin.frames);
            }
            let outcome = evaluate(
                self.root,
                case,
                &self.reference,
                self.candidate.as_ref(),
                expected,
                self.verbose_core_logs,
            )?;
            row.frame = Some(outcome.frame);
            row.video = outcome.views;
            if !outcome.differences.is_empty() {
                row.details = outcome
                    .differences
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                if self.candidate.is_some() {
                    row.status = "fail";
                    row.differences = outcome.differences;
                } else {
                    row.status = "blocked";
                    row.details.push("unstable reference replays".into());
                }
                return Ok(());
            }
            let checksum = outcome.pin.recording_checksum.clone();
            if let Some(report) = &self.review {
                let approved = report
                    .reviewed
                    .get(&case.id)
                    .ok_or("case not in successful inspections")?;
                if *approved != outcome.pin.review_id(case, &self.reference.firmware.pins)? {
                    return Err(
                        "recording, settings or observations changed since inspection".into(),
                    );
                }
                evidence.pin = Some(outcome.pin);
            } else if self.action == "inspect" {
                evidence.review_id =
                    Some(outcome.pin.review_id(case, &self.reference.firmware.pins)?);
            }
            checksum
        };
        evidence.checksum = Some(checksum);
        Ok(())
    }
}

pub(crate) fn batch(
    action: &str,
    args: &ArgMatches,
    live_root: Option<&Path>,
    local: Option<&crate::firmware::Sources>,
    verbose_core_logs: Option<bool>,
) -> AppResult<(u8, Option<serde_json::Value>)> {
    let path = args.get_one::<PathBuf>("manifest").unwrap();
    let root = live_root.unwrap_or_else(|| parent(path));
    let reference = args.get_one::<PathBuf>("reference").unwrap();
    let reference_hash = digest(reference)?;
    let replay = matches!(action, "run" | "transitions");
    let (plan, expected, mut lock) = if replay && live_root.is_none() {
        let frozen = Frozen::load(path)?;
        if frozen.reference_blake3 != reference_hash {
            return Err("reference library differs from frozen build".into());
        }
        (frozen.plan, frozen.expected, Some(frozen.checksum))
    } else {
        (Plan::load(path)?, BTreeMap::new(), None)
    };
    let firmware = crate::firmware::Firmware::suite(args, local, &plan.firmware)?;
    let output = (action == "freeze").then(|| args.get_one::<PathBuf>("output").unwrap());
    if let Some(output) = output
        && (parent(output).canonicalize()? != root.canonicalize()? || output.try_exists()?)
    {
        return Err("expected a new lock file in the plan directory".into());
    }
    // Resolve once so every case uses the same trusted destination.
    let endpoint = if action == "generate" {
        playtest::decision_url(args)?
    } else {
        None
    };
    let options: Vec<_> = if replay {
        args.get_many::<String>("candidate-option")
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    } else {
        vec![]
    };
    let candidate = replay.then(|| Core {
        firmware: &firmware,
        path: args.get_one::<PathBuf>("candidate").unwrap(),
        options: &options,
    });
    let candidate_hash = candidate.as_ref().map(|c| digest(c.path)).transpose()?;
    let mut coverage = (action == "transitions")
        .then(|| coverage::Coverage::new(args))
        .transpose()?;
    let batch = Batch {
        verbose_core_logs,
        replay_memory: if action == "transitions" {
            replay_memory::parse(args)?
        } else {
            vec![]
        },
        endpoint,
        action,
        args,
        root,
        reference: Core {
            firmware: &firmware,
            path: reference,
            options: &plan.reference_options,
        },
        candidate,
        expected: &expected,
        review: if action == "freeze" {
            Some(Inspection::load(
                args.get_one::<PathBuf>("review").unwrap(),
                &reference_hash,
            )?)
        } else {
            None
        },
    };
    let fast = replay && args.get_flag("fast");
    let single = if replay || action == "generate" {
        args.get_one::<String>("case")
    } else {
        None
    };
    let jobs = if replay {
        *args.get_one::<u32>("jobs").unwrap() as usize
    } else {
        1
    };
    let mut selected: Vec<_> = plan
        .cases
        .iter()
        .filter(|case| (!fast || case.fast) && single.is_none_or(|id| id == &case.id))
        .map(|case| (case, Row::new(case), Evidence::default()))
        .collect();
    run_cases(&mut selected, jobs, |(case, row, evidence)| {
        if let Err(error) = batch.visit(case, row, evidence) {
            row.status = "blocked";
            row.details.push(error.to_string());
        }
    })?;
    let mut results = Results::default();
    let mut rows = Vec::with_capacity(selected.len());
    for (_, mut row, evidence) in selected {
        results.record(&mut row, evidence);
        rows.push(row);
    }
    if rows.is_empty() {
        return Err("no cases match this selection".into());
    }
    let missing: Vec<_> = plan.required_tags.difference(&results.covered).collect();
    let passed = rows.iter().filter(|r| r.status == "pass").count();
    let failed = rows.iter().filter(|r| r.status == "fail").count();
    let blocked = rows.len() - passed - failed;
    if let Some(summary) = &mut coverage {
        summary.summarize(&rows);
    }
    let code = if blocked > 0
        || coverage
            .as_ref()
            .is_some_and(coverage::Coverage::insufficient)
        || (action == "freeze" && !missing.is_empty())
    {
        2
    } else if failed > 0 {
        1
    } else {
        0
    };
    if let Some(output) = output
        && code == 0
    {
        lock = Some(Frozen::publish(
            plan.clone(),
            reference_hash.clone(),
            results.pins,
            output,
            args.get_one::<String>("expect-lock-sha256")
                .map(String::as_str),
        )?);
    }
    let selection = if fast {
        "fast"
    } else if single.is_some() {
        "case"
    } else {
        "all"
    };
    if args.get_flag("json") {
        let mut report = json!({
            "selection": selection, "case_id": single, "full_suite": selection == "all",
            "selected": rows.len(), "total": plan.cases.len(),
            "reviewed": results.reviewed,
            "version": 1, "action": action, "lock_checksum": lock,
            "reference_blake3": reference_hash, "candidate_blake3": candidate_hash,
            "reference_options": plan.reference_options, "candidate_options": options,
            "cases": rows, "passed": passed, "failed": failed, "blocked": blocked,
            "covered_tags": results.covered, "missing_tags": missing,
            "exit_code": code,
        });
        if !plan.firmware.is_empty() {
            report["firmware"] = json!(plan.firmware);
        }
        if let Some(summary) = coverage {
            report["transition_coverage"] = serde_json::to_value(summary)?;
            report["replay_memory"] = json!(
                batch
                    .replay_memory
                    .iter()
                    .map(|c| c.name())
                    .collect::<Vec<_>>()
            );
        }
        return Ok((code, Some(report)));
    } else {
        crate::firmware::print(&plan.firmware);
        let verbose = coverage.is_some() && args.get_flag("verbose");
        let compact = coverage.is_some() && !verbose;
        if compact {
            println!(
                "Suite {}  Reference {}  Candidate {}",
                &lock.as_ref().unwrap()[..12],
                &reference_hash[..12],
                &candidate_hash.as_ref().unwrap()[..12]
            );
        } else if let Some(lock) = lock {
            println!("Suite {lock}");
        }
        if selection != "all" {
            println!(
                "Subset: {} of {} cases ({selection})",
                rows.len(),
                plan.cases.len()
            );
        }
        if !compact {
            println!("Reference {reference_hash}");
            if let Some(hash) = candidate_hash {
                println!("Candidate {hash}");
            }
        }
        if coverage.is_some() {
            if let Some(memory) = args.get_one::<String>("replay-memory") {
                println!("Replay memory: {memory} (save and RTC only on full-context replay)");
            }
            println!();
        }
        for row in &rows {
            row.print(verbose);
        }
        if let Some(summary) = coverage {
            summary.print();
            let verdict = match code {
                0 => "PASS",
                1 => "FAIL",
                _ => "BLOCKED",
            };
            let note = if summary.insufficient() {
                " (coverage minimum unmet)"
            } else if code == 0 && summary.has_skips() {
                " (with skipped probes)"
            } else {
                ""
            };
            println!(
                "\n{verdict}  Cases: {passed} passed, {failed} failed, {blocked} blocked{note}"
            );
        } else {
            println!("{passed} passed, {failed} failed, {blocked} blocked");
            println!("Covered tags: {:?}", results.covered);
        }
        if action != "transitions" && !missing.is_empty() {
            println!("Missing tags: {missing:?}");
        }
    }
    Ok((code, None))
}
