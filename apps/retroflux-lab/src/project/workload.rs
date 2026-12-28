//! Resolve a complete, verified native workload before disclosing any paths.
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use clap::{Arg, ArgAction, ArgMatches, Command};
use retroflux_recording::content_id;
use serde_json::{Value, json};

use super::{Project, Suite, group_arg, json_arg, replay};
use crate::{
    AppResult,
    diff::suite::{
        manifest::{Case, Pin},
        open_recording,
    },
};

pub fn command(single: Arg) -> Command {
    Command::new("workload")
        .about("Export verified frozen inputs for native replay or benchmarking (private absolute paths; no cores loaded)")
        .arg(json_arg().required(true).help("Write the private workload as JSON to stdout"))
        .arg(Arg::new("suite").long("suite").value_name("NAME"))
        .arg(group_arg().help("Project group (default: acceptance)"))
        .arg(
            Arg::new("all").long("all")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["suite","group"])
                .help("Select all groups; live suites block export"),
        )
        .arg(single)
        .arg(
            Arg::new("fast").long("fast")
                .action(ArgAction::SetTrue)
                .conflicts_with("case")
                .help("Only cases marked fast"),
        )
        .arg(
            Arg::new("zip-extension").long("zip-extension")
                .value_name("EXT")
                .action(ArgAction::Append)
                .help("Match the first ZIP, 7z or .zst member by extension (repeatable; default: only regular file)"),
        )
}

fn identity(path: Option<&Path>, extensions: &[String]) -> AppResult<([u8; 32], Option<String>)> {
    let Some(path) = path else {
        return Ok((content_id(None::<File>)?, None));
    };
    if !path.is_file() {
        return Err(format!("missing content: {}", path.display()).into());
    }
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(retroflux_libretro::is_archive_extension)
    {
        let (name, data) = retroflux_libretro::read_archive_member(path, extensions)?;
        Ok((content_id(Some(data.as_slice()))?, Some(name)))
    } else {
        Ok((content_id(Some(File::open(path)?))?, None))
    }
}

fn verify(
    project: &Project,
    suite: &Suite,
    name: &str,
    case: &Case,
    pin: &Pin,
    extensions: &[String],
) -> AppResult<Value> {
    let root = project.workspace(suite);
    let recording =
        project.pinned_path(&root.strip_prefix(&project.root)?.join(&case.recording))?;
    let replay = open_recording(&recording, case, Some(pin))?;
    replay.check_controllers(false)?;
    // Content may be linked to a private collection. Preserve the logical
    // filename, including the extension used to select the archive policy.
    let content = case.content.as_ref().map(|path| root.join(path));
    let (id, member) = identity(content.as_deref(), extensions)?;
    replay.check_content(id)?;
    if blake3::Hash::from(id).to_string() != pin.content {
        return Err("content differs from frozen lock".into());
    }
    Ok(json!({
        "suite":name,"group":suite.group,"mode":suite.mode,"id":case.id,
        "content":serde_json::to_value(content)?,"zip_member":member,"content_id":pin.content,
        "recording":serde_json::to_value(recording)?,"encoding":replay.encoding(),
        "recording_checksum":pin.recording_checksum,"frames":pin.frames,
        "reference_options":pin.options,"candidate_options":project.modes[&suite.mode].candidate_options,
    }))
}

pub(super) fn run(project: &Project, args: &ArgMatches) -> AppResult<u8> {
    let single = args.get_one::<String>("case");
    let fast = args.get_flag("fast");
    let extensions: Vec<_> = args
        .get_many::<String>("zip-extension")
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let mut cases = Vec::new();
    for (name, suite) in replay::select(project, "workload", args)? {
        if suite.kind != "frozen" {
            return Err(format!("{name}: cannot export a live suite").into());
        }
        let (_, lock) = project
            .verified_suite(suite)
            .map_err(|e| format!("{name}: {e}"))?;
        let lock = lock.ok_or("missing frozen suite")?;
        if !lock.plan.firmware.is_empty() {
            return Err("native workload v1 cannot represent pinned firmware".into());
        }
        let start = cases.len();
        for case in &lock.plan.cases {
            if (fast && !case.fast) || single.is_some_and(|id| id != &case.id) {
                continue;
            }
            let row = verify(
                project,
                suite,
                name,
                case,
                &lock.expected[&case.id],
                &extensions,
            )
            .map_err(|e| format!("{name}/{}: {e}", case.id))?;
            cases.push(row);
        }
        if cases.len() == start {
            return Err(format!("{name}: no matching cases").into());
        }
    }
    let report =
        json!({"schema":"retroflux.workload.v1","project":project.project.name,"cases":cases});
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(0)
}
