//! Project policy selects experiments. Explicit PLAN/LOCK invocations stay independent.
mod adapter;
mod config;
pub(crate) mod investigate;
pub(crate) mod minimize;
mod replay;
mod trial;
pub(crate) mod workload;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::json;

use crate::{AppResult, diff::suite::manifest::Plan};
use config::{Project, Suite};

fn json_arg() -> Arg {
    Arg::new("json").long("json").action(ArgAction::SetTrue)
}

pub fn commands(mut cli: Command) -> Command {
    for (name, help) in [
        (
            "project",
            "Project TOML file (default: discover retroflux.toml upward)",
        ),
        (
            "local",
            "Trusted local TOML authorizing native core paths for project commands",
        ),
    ] {
        cli = cli.arg(
            Arg::new(name)
                .long(name)
                .global(true)
                .value_parser(value_parser!(PathBuf))
                .help(help),
        );
    }
    cli.subcommand(
        Command::new("doctor")
            .about("Check core paths and suite pins without loading code (default: all suites)")
            .arg(
                Arg::new("public")
                    .long("public")
                    .action(ArgAction::SetTrue)
                    .help("Check only project metadata, public plans and pin manifests"),
            )
            .arg(
                Arg::new("suite")
                    .long("suite")
                    .value_name("NAME")
                    .help("Check only this project suite"),
            )
            .arg(group_arg().help("Check only this project group"))
            .arg(json_arg()),
    )
    .subcommand(
        Command::new("verify")
            .about("Run every frozen acceptance suite (not lifecycle probes)")
            .arg(jobs_arg())
            .arg(crate::diff::suite::verbose_core_logs())
            .arg(json_arg()),
    )
}

pub fn list_command() -> Command {
    Command::new("list")
        .about("List project suites and pinned artifact availability")
        .arg(json_arg())
}

pub fn suite_arg() -> Arg {
    Arg::new("suite")
        .long("suite")
        .value_name("NAME")
        .conflicts_with("manifest")
        .help("Use a named project suite instead of a manifest path")
}

pub fn trial_arg() -> Arg {
    Arg::new("trial")
        .long("trial")
        .conflicts_with_all(["suite", "manifest"])
        .help("Private project trial name (generate also needs --mode)")
}

fn group_arg() -> Arg {
    Arg::new("group")
        .long("group")
        .value_parser(["acceptance", "compatibility", "diagnostics"])
        .conflicts_with("suite")
}

fn jobs_arg() -> Arg {
    Arg::new("jobs")
        .long("jobs")
        .short('j')
        .value_name("N")
        .value_parser(value_parser!(u32).range(1..=32))
        .default_value("1")
        .help("Replay up to N cases at once per suite (1–32; each may launch multiple core processes)")
}

pub fn selection(command: Command) -> Command {
    command
        .arg(jobs_arg())
        .arg(
            group_arg()
                .conflicts_with("manifest")
                .help("Project group (default: acceptance)"),
        )
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["suite", "group", "manifest"])
                .help("Select every project group"),
        )
}

pub fn saves_command() -> Command {
    Command::new("saves")
        .about("Exercise configured save coverage on complete project suites")
        .arg(jobs_arg())
        .arg(crate::diff::suite::verbose_core_logs())
        .arg(Arg::new("suite").long("suite"))
        .arg(json_arg())
}

pub fn exit(result: AppResult<u8>) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn load_plan(project: &Project, suite: &Suite) -> AppResult<Plan> {
    Plan::load(&project.root.join(&suite.plan))
}

#[derive(serde::Serialize)]
struct InventoryRow<'a> {
    name: &'a str,
    group: &'a str,
    kind: &'a str,
    mode: &'a str,
    cases: usize,
    reason: Option<&'a str>,
    pin_error: Option<String>,
}

#[derive(PartialEq)]
enum Inventory {
    List,
    Public,
    Full,
}

fn inventory(project: &Project, scope: Inventory, args: &ArgMatches) -> AppResult<u8> {
    let doctor = scope != Inventory::List;
    let public = scope == Inventory::Public;
    let suites = if doctor && (args.contains_id("group") || args.contains_id("suite")) {
        replay::select(project, "doctor", args)?
    } else {
        project.suites.iter().collect()
    };
    let mut problems = Vec::new();
    if scope == Inventory::Full {
        for result in [project.reference(), project.candidate()] {
            if let Err(err) = result {
                problems.push(err.to_string());
            }
        }
    }
    if doctor && suites.is_empty() {
        problems.push("no project suites configured".into());
    }
    let mut rows = Vec::new();
    for (name, suite) in suites {
        let plan = if public {
            project.public_plan(suite)
        } else {
            load_plan(project, suite)
        };
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                problems.push(format!("{name}: {error}"));
                rows.push(InventoryRow {
                    name,
                    group: &suite.group,
                    mode: &suite.mode,
                    kind: &suite.kind,
                    cases: 0,
                    reason: suite.reason.as_deref(),
                    pin_error: Some(error.to_string()),
                });
                continue;
            }
        };
        let pins = if public {
            project.check_public_pins(suite, &plan)
        } else {
            project.check_pins(suite).map(|_| ())
        };
        let issue = pins.err().map(|e| e.to_string());
        if doctor {
            if let Some(error) = &issue {
                problems.push(format!("{name}: {error}"));
            } else if !public {
                if let Err(error) =
                    crate::firmware::Firmware::verified(&project.paths.firmware, &plan.firmware)
                {
                    problems.push(format!("{name}: {error}"));
                }
                let root = project.workspace(suite);
                for case in &plan.cases {
                    for path in case.content.iter().chain([&case.recording]) {
                        if !root.join(path).is_file() {
                            problems.push(format!(
                                "{name}/{}: missing {}",
                                case.id,
                                path.display()
                            ));
                        }
                    }
                }
            }
        }
        rows.push(InventoryRow {
            name,
            group: &suite.group,
            kind: &suite.kind,
            mode: &suite.mode,
            cases: plan.cases.len(),
            reason: suite.reason.as_deref(),
            pin_error: issue,
        });
    }
    let code = if problems.is_empty() { 0 } else { 2 };
    if args.get_flag("json") {
        let mut report = json!({
            "project": project.project.name, "system": project.project.system,
            "suites": rows, "problems": problems, "exit_code": code,
        });
        if doctor {
            report["scope"] = json!(if public { "public" } else { "full" });
        }
        println!("{report}");
    } else {
        println!("{} · {}", project.project.name, project.project.system);
        if public {
            println!("Scope: public only; private inputs and core binaries not checked");
        }
        if let Some(reference) = &project.reference {
            println!(
                "Reference: {} {}",
                reference.name,
                reference.revision.as_deref().unwrap_or("")
            );
        }
        let success = if public { "public pins OK" } else { "pins OK" };
        for row in rows {
            println!(
                "{}  {}  {}  {}  {} cases  {}",
                row.name,
                row.group,
                row.mode,
                row.kind,
                row.cases,
                row.pin_error.as_deref().unwrap_or(success)
            );
        }
        for problem in problems {
            eprintln!("{problem}");
        }
    }
    Ok(code)
}

pub fn run(action: &str, args: &ArgMatches) -> AppResult<u8> {
    let path = |key| args.get_one::<PathBuf>(key).map(PathBuf::as_path);
    if action == "doctor" && args.get_flag("public") {
        let project = Project::load(path("project"), None)?;
        return inventory(&project, Inventory::Public, args);
    }
    let project = Project::load(path("project"), path("local"))?;
    match action {
        "doctor" => inventory(&project, Inventory::Full, args),
        "list" => inventory(&project, Inventory::List, args),
        "generate" | "inspect" | "freeze" => {
            if action == "generate"
                && (!args.contains_id("trial")
                    || !args.contains_id("mode")
                    || args.contains_id("env-file"))
            {
                return Err("project generation requires --mode and --trial; use --endpoint for model trials".into());
            }
            trial::run(&project, action, args)
        }
        "workload" => workload::run(&project, args),
        _ => replay::run(&project, action, args),
    }
}
