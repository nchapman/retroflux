//! Batch preparation and offline acceptance for local gameplay movies.
mod bench;
mod coverage;
mod evaluate;
mod replay_memory;
pub(crate) use bench::worker as bench_worker;
mod manifest;
mod transitions;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde::Serialize;
use serde_json::json;

use super::{AppResult, Replay, playtest};
use evaluate::{Core, Views, evaluate};
use manifest::{Case, Frozen, Inspection, Pin, Plan, parent};

pub(super) fn command(reference: Arg, candidate: Arg, candidate_option: Arg) -> Command {
    let action = |name: &'static str, about: &'static str| {
        Command::new(name)
            .about(about)
            .arg(
                Arg::new("manifest")
                    .required(true)
                    .value_name(if matches!(name, "run" | "transitions" | "bench") {
                        "LOCK"
                    } else {
                        "PLAN"
                    })
                    .value_parser(value_parser!(PathBuf)),
            )
            .arg(reference.clone().required(name != "bench"))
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
            .arg(candidate.clone().required(name != "bench"))
            .arg(candidate_option.clone())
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
        .subcommand(
            action(
                "generate",
                "Record new verified movies at the paths in a trusted plan",
            )
            .arg(single.clone())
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
        ))
        .subcommand(
            action(
                "freeze",
                "Pin reviewed cases after two matching reference replays",
            )
            .arg(
                Arg::new("review")
                    .long("review")
                    .required(true)
                    .value_parser(value_parser!(PathBuf))
                    .value_name("REPORT")
                    .help("Approved JSON report from suite inspect --json"),
            )
            .arg(
                Arg::new("output")
                    .long("output")
                    .required(true)
                    .value_parser(value_parser!(PathBuf))
                    .value_name("NEW_LOCK")
                    .help("New lock file in the plan directory"),
            ),
        )
        .subcommand(bench::command(replay(
            "bench",
            "Time frozen gameplay without checking parity (use suite run for correctness)",
        )))
        .subcommand(replay(
            "run",
            "Compare a candidate against a frozen suite without a player",
        ))
        .subcommand(
            replay(
                "transitions",
                "Probe reset, state replay and battery RAM on frozen inputs",
            )
            .arg(
                Arg::new("min-exercised")
                    .long("min-exercised")
                    .value_name("PROBE=CASES")
                    .action(ArgAction::Append)
                    .help("Require this many distinct cases exercising a requested probe (repeatable)"),
            )
            .arg(
                Arg::new("replay-memory")
                    .long("replay-memory")
                    .value_name("CHANNELS")
                    .help("Also check candidate system,vram on replay; save,rtc only in full context"),
            )
            .arg(
                Arg::new("checkpoint")
                    .long("checkpoint")
                    .action(ArgAction::Append)
                    .value_name("STEP")
                    .value_parser(value_parser!(u64))
                    .help("Capture after STEP live steps (0 = after load, before last live step; repeat up to 16; default halfway)"),
            )
            .arg(
                Arg::new("discover-save-change")
                    .long("discover-save-change")
                    .action(ArgAction::SetTrue)
                    .conflicts_with("checkpoint")
                    .help("End replay on the first live candidate step changing save RAM or RTC"),
            )
            .arg(
                Arg::new("replay-length")
                    .long("replay-length")
                    .value_name("STEPS")
                    .value_parser(value_parser!(u64).range(1..=3600))
                    .default_value("60")
                    .help("Replay up to this many steps per checkpoint (1–3600), excluding terminal shutdown"),
            )
            .arg(
                Arg::new("full-context")
                    .long("full-context")
                    .action(ArgAction::SetTrue)
                    .help("Also replay with save RAM and RTC restored before state"),
            )
            .arg(
                Arg::new("host-owned-saves")
                    .long("host-owned-saves")
                    .conflicts_with("full-context")
                    .action(ArgAction::SetTrue)
                    .help("Check that state load preserves current save RAM and RTC; replay with full context"),
            ),
        )
}

pub(crate) fn run(args: &ArgMatches) -> ExitCode {
    let (action, args) = args.subcommand().expect("required by clap");
    match batch(action, args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn digest(path: &Path) -> AppResult<String> {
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
        root.join(&case.movie).into_os_string(),
        format!("--decisions={decisions}").into(),
        format!("--hold={hold}").into(),
        format!("--player={player}").into(),
    ];
    if let Some(endpoint) = endpoint {
        argv.push(format!("--goal={}", case.goal).into());
        argv.push(format!("--endpoint={endpoint}").into());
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
    playtest::run(&matches)
}

#[derive(Serialize)]
struct Row<'a> {
    id: &'a str,
    status: &'static str,
    frame: Option<u64>,
    expected_frames: Option<u64>,
    compare: &'a str,
    details: Vec<String>,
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
            tags: &case.tags,
            milestones: &case.milestones,
            video: None,
            duplicate_of: None,
            transitions: Vec::new(),
        }
    }

    fn print(&self) {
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
            print!("; same movie as {other}");
        }
        println!();
        for probe in &self.transitions {
            probe.print();
        }
        for detail in &self.details {
            println!("  {detail}");
        }
    }
}

#[derive(Default)]
struct Results {
    pins: BTreeMap<String, Pin>,
    reviewed: BTreeMap<String, String>,
    movies: BTreeMap<String, String>,
    covered: BTreeSet<String>,
}

struct Batch<'a> {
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
    fn visit(&self, case: &Case, row: &mut Row<'_>, results: &mut Results) -> AppResult<()> {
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
            let movie = Replay::open(&self.root.join(&case.movie))?;
            row.frame = Some(movie.frames);
            if Some(movie.frames) != row.expected_frames {
                return Err(
                    "core stopped before the generation budget; review the short movie".into(),
                );
            }
            blake3::Hash::from(movie.checksum).to_string()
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
                self.candidate.as_ref().unwrap_or(&self.reference),
                expected,
            )?;
            row.frame = Some(outcome.frame);
            row.video = outcome.views;
            if !outcome.differences.is_empty() {
                row.status = if self.candidate.is_some() {
                    "fail"
                } else {
                    "blocked"
                };
                row.details = outcome.differences;
                if self.candidate.is_none() {
                    row.details.push("unstable reference replays".into());
                }
                return Ok(());
            }
            let checksum = outcome.pin.movie_checksum.clone();
            if let Some(report) = &self.review {
                let approved = report
                    .reviewed
                    .get(&case.id)
                    .ok_or("case not in successful inspections")?;
                if *approved != outcome.pin.review_id(case)? {
                    return Err(
                        "recording, settings or observations changed since inspection".into(),
                    );
                }
                results.pins.insert(case.id.clone(), outcome.pin);
            } else if self.action == "inspect" {
                results
                    .reviewed
                    .insert(case.id.clone(), outcome.pin.review_id(case)?);
            }
            checksum
        };
        if let Some(previous) = results.movies.get(&checksum) {
            row.duplicate_of = Some(previous.clone());
        } else {
            results.movies.insert(checksum, case.id.clone());
        }
        results.covered.extend(case.tags.iter().cloned());
        Ok(())
    }
}

fn batch(action: &str, args: &ArgMatches) -> AppResult<u8> {
    if action == "bench" {
        return bench::run(args);
    }
    let path = args.get_one::<PathBuf>("manifest").unwrap();
    let root = parent(path);
    let reference = args.get_one::<PathBuf>("reference").unwrap();
    let reference_hash = digest(reference)?;
    let replay = matches!(action, "run" | "transitions");
    let (plan, expected, mut lock) = if replay {
        let frozen = Frozen::load(path)?;
        if frozen.reference_blake3 != reference_hash {
            return Err("reference library differs from frozen build".into());
        }
        (frozen.plan, frozen.expected, Some(frozen.checksum))
    } else {
        (Plan::load(path)?, BTreeMap::new(), None)
    };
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
        path: args.get_one::<PathBuf>("candidate").unwrap(),
        options: &options,
    });
    let candidate_hash = candidate.as_ref().map(|c| digest(c.path)).transpose()?;
    let mut coverage = (action == "transitions")
        .then(|| coverage::Coverage::new(args))
        .transpose()?;
    let batch = Batch {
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
    let mut results = Results::default();
    let mut rows = vec![];
    for case in &plan.cases {
        if (fast && !case.fast) || single.is_some_and(|id| id != &case.id) {
            continue;
        }
        let mut row = Row::new(case);
        if let Err(error) = batch.visit(case, &mut row, &mut results) {
            row.status = "blocked";
            row.details.push(error.to_string());
        }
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
        println!("{report}");
    } else {
        if let Some(lock) = lock {
            println!("Suite {lock}");
        }
        if selection != "all" {
            println!(
                "Subset: {} of {} cases ({selection})",
                rows.len(),
                plan.cases.len()
            );
        }
        println!("Reference {reference_hash}");
        if let Some(hash) = candidate_hash {
            println!("Candidate {hash}");
        }
        for row in &rows {
            row.print();
        }
        println!("{passed} passed, {failed} failed, {blocked} blocked");
        if let Some(summary) = coverage {
            if let Some(memory) = args.get_one::<String>("replay-memory") {
                println!("Candidate replay memory: {memory} (save/rtc only for full-context)");
            }
            summary.print();
        } else {
            println!("Covered tags: {:?}", results.covered);
        }
        if action != "transitions" && !missing.is_empty() {
            println!("Missing tags: {missing:?}");
        }
    }
    Ok(code)
}
