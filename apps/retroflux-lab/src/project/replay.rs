//! Resolve policy once per selected suite. Use the same engine, options and
//! exit codes as explicit locks; never infer a verdict from human output.
use std::ffi::OsString;
use std::path::Path;

use clap::ArgMatches;
use serde_json::{Value, json};

use super::{Project, Suite, load_plan};
use crate::{AppResult, diff::suite};

type Selection<'a> = Vec<(&'a String, &'a Suite)>;

pub(super) fn select<'a>(
    project: &'a Project,
    action: &str,
    args: &ArgMatches,
) -> AppResult<Selection<'a>> {
    let value = |s| args.try_get_one::<String>(s).ok().flatten();
    if let Some(name) = value("suite") {
        return Ok(vec![
            project
                .suites
                .get_key_value(name)
                .ok_or_else(|| format!("unknown suite {name}"))?,
        ]);
    }
    let all = args.try_get_one::<bool>("all").ok().flatten() == Some(&true);
    let mut group = value("group").map(String::as_str);
    let case = value("case");
    if !all && group.is_none() && case.is_none() {
        group = Some("acceptance");
    }
    let mut selected: Selection<'_> = vec![];
    let implicit_case = case.is_some() && !all && group.is_none();
    let mut candidates: Selection<'_> = project.suites.iter().collect();
    candidates.sort_by_key(|(_, s)| match s.group.as_str() {
        "acceptance" => 0,
        "compatibility" => 1,
        _ => 2,
    });
    for (name, suite) in candidates {
        // A regression lookup must never silently become a live observation.
        if implicit_case && suite.kind == "live" {
            continue;
        }
        // Lower-priority plans cannot change a unique acceptance choice.
        if implicit_case
            && suite.group != "acceptance"
            && selected
                .first()
                .is_some_and(|(_, s)| s.group == "acceptance")
        {
            break;
        }
        if group.is_some_and(|g| suite.group != g) || (action == "saves" && suite.saves.is_none()) {
            continue;
        }
        if let Some(id) = case
            && !load_plan(project, suite)?.cases.iter().any(|c| &c.id == id)
        {
            continue;
        }
        selected.push((name, suite));
    }

    if selected.is_empty() {
        if implicit_case {
            return Err("no frozen case matches; select live diagnostics explicitly with --suite or --group diagnostics".into());
        }
        return Err("no project suites match this selection".into());
    }
    if implicit_case && selected.len() > 1 {
        return Err("ambiguous case; specify --suite NAME".into());
    }
    Ok(selected)
}

fn lifecycle(
    flags: &mut Vec<OsString>,
    policy: &super::config::Transitions,
    suite: &Suite,
    action: &str,
    count: usize,
    subset: bool,
) -> AppResult<()> {
    flags.push(
        if policy.host_owned_saves {
            "--host-owned-saves"
        } else {
            "--full-context"
        }
        .into(),
    );
    flags.push(format!("--replay-length={}", policy.replay_length).into());
    let mut memory = policy.replay_memory.clone();
    if action == "saves" {
        let minimum = suite
            .saves
            .as_ref()
            .ok_or("no save coverage configured for this suite")?
            .minimum_routes;
        flags.push("--discover-save-change".into());
        if !memory.iter().any(|m| m == "save") {
            memory.push("save".into());
        }
        for probe in ["save-ownership", "battery", "full-context"] {
            flags.push(format!("--min-exercised={probe}={minimum}").into());
        }
    } else if !subset {
        for probe in ["reset", "full-context"] {
            flags.push(format!("--min-exercised={probe}={count}").into());
        }
    }
    if !memory.is_empty() {
        flags.push(format!("--replay-memory={}", memory.join(",")).into());
    }
    Ok(())
}

struct Replay<'a> {
    project: &'a Project,
    reference: &'a Path,
    candidate: &'a Path,
    action: &'a str,
    args: &'a ArgMatches,
}

pub(super) fn investigate(
    project: &Project,
    suite: &Suite,
    args: &ArgMatches,
) -> AppResult<(u8, Value)> {
    let replay = Replay {
        project,
        reference: project.reference()?,
        candidate: project.candidate()?,
        action: "investigate",
        args,
    };
    let (code, report) = replay.execute(suite)?;
    Ok((code, report.ok_or("missing frozen replay report")?))
}

impl Replay<'_> {
    fn execute(&self, suite: &Suite) -> AppResult<(u8, Option<Value>)> {
        let live = suite.kind == "live";
        let transitions = matches!(self.action, "transitions" | "saves");
        if live && transitions {
            return Err("lifecycle probes need a frozen lock".into());
        }
        let count = self.project.check_pins(suite)?;
        let dir = self.project.workspace(suite);
        let manifest = if live {
            self.project.root.join(&suite.plan)
        } else {
            dir.join("lock.json")
        };
        let action = if transitions { "transitions" } else { "run" };
        // Parse synthesized policy through the explicit command's validators,
        // without spawning another coordinator or accepting config-supplied flags.
        let mut flags: Vec<OsString> = vec![
            "retroflux-lab".into(),
            "suite".into(),
            action.into(),
            manifest.into(),
            "--reference".into(),
            self.reference.into(),
            "--candidate".into(),
            self.candidate.into(),
        ];
        for option in &self.project.modes[&suite.mode].candidate_options {
            flags.push(format!("--candidate-option={option}").into());
        }
        if let Ok(Some(jobs)) = self.args.try_get_one::<u32>("jobs") {
            flags.push(format!("--jobs={jobs}").into());
        }
        let mut subset = false;
        for key in ["fast", "json", "verbose"] {
            if (key == "json" && self.action == "investigate")
                || self.args.try_get_one::<bool>(key).ok().flatten() == Some(&true)
            {
                flags.push(format!("--{key}").into());
                subset |= key == "fast";
            }
        }
        if let Ok(Some(case)) = self.args.try_get_one::<String>("case") {
            flags.push(format!("--case={case}").into());
            subset = true;
        }
        if transitions {
            lifecycle(
                &mut flags,
                &self.project.transitions,
                suite,
                self.action,
                count,
                subset,
            )?;
        }
        let cli = crate::cli().try_get_matches_from(flags)?;
        let args = cli
            .subcommand_matches("suite")
            .unwrap()
            .subcommand_matches(action)
            .unwrap();
        let verbose = (!live && self.action != "investigate")
            .then(|| self.args.get_flag("verbose-core-logs"));
        suite::batch(
            action,
            args,
            live.then_some(dir.as_path()),
            Some(&self.project.paths.firmware),
            verbose,
        )
    }
}

pub fn run(project: &Project, action: &str, args: &ArgMatches) -> AppResult<u8> {
    if action == "transitions" {
        for key in [
            "checkpoint",
            "replay-length",
            "replay-memory",
            "host-owned-saves",
            "full-context",
            "discover-save-change",
            "min-exercised",
        ] {
            if args.value_source(key) == Some(clap::parser::ValueSource::CommandLine) {
                return Err(format!(
                    "--{key} requires an explicit lock; project runs use configured policy"
                )
                .into());
            }
        }
    }
    let selected = select(project, action, args)?;
    if action == "bench" {
        let [(_, suite)] = selected.as_slice() else {
            return Err("benchmarking requires one --suite NAME".into());
        };
        if suite.kind == "live" {
            return Err("benchmarking requires a frozen suite".into());
        }
        project.check_pins(suite)?;
        return suite::bench::run(
            args,
            Some(suite::bench::ProjectBench {
                lock: &project.workspace(suite).join("lock.json"),
                candidate: project.candidate()?,
                options: &project.modes[&suite.mode].candidate_options,
                reference: args
                    .get_flag("paired")
                    .then(|| project.reference())
                    .transpose()?,
            }),
            Some(&project.paths.firmware),
        );
    }
    let replay = Replay {
        project,
        reference: project.reference()?,
        candidate: project.candidate()?,
        action,
        args,
    };
    let json = args.get_flag("json");
    let mut results = vec![];
    let mut status = 0;
    for (name, suite) in selected {
        if !json {
            println!("\n{} / {name} ({})", suite.group, suite.mode);
            if let Some(reason) = &suite.reason {
                println!("Live observations only: {reason}");
            }
        }
        let (code, report) = match replay.execute(suite) {
            Ok(result) => result,
            Err(e) => {
                if !json {
                    eprintln!("{name}: {e}");
                }
                (2, Some(json!({"error":e.to_string()})))
            }
        };
        status = status.max(code);
        if json {
            results.push(json!({"suite":name,"group":suite.group,"kind":suite.kind,"reason":suite.reason,"exit_code":code,"report":report}));
        } else {
            let label = match code {
                0 => "matched",
                1 => "difference",
                _ => "blocked",
            };
            println!(
                "{name}: {label}{}",
                if suite.kind == "live" {
                    " (live only, not parity)"
                } else {
                    ""
                }
            );
        }
    }
    if json {
        println!(
            "{}",
            json!({"version":1,"action":action,"suites":results,"exit_code":status})
        );
    }
    Ok(status)
}
