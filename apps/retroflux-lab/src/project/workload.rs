//! Resolve a complete, verified native workload before disclosing any paths.
use std::fs::File;
use std::io::{self, Read, Write};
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
        .arg(Arg::new("v2").long("v2").action(ArgAction::SetTrue)
            .help("Export native content kind, controller layout and pinned firmware (requires --local for firmware)"))
        .arg(Arg::new("reject-shutdown").long("reject-shutdown").action(ArgAction::SetTrue)
            .help("Reject selected recordings where the frozen reference requested shutdown"))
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

struct Identity {
    id: [u8; 32],
    kind: &'static str,
    member: Option<String>,
}

fn file_id(path: &Path) -> AppResult<[u8; 32]> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut reader = file.take(size.saturating_add(1));
    let id = content_id(Some(&mut reader))?;
    if size == 0 || reader.limit() != 1 {
        return Err("empty content or size changed while hashing".into());
    }
    Ok(id)
}

fn identity(
    path: Option<&Path>,
    extensions: &[String],
    v2_pin: Option<&str>,
) -> AppResult<Identity> {
    let Some(path) = path else {
        return Ok(Identity {
            id: content_id(None::<File>)?,
            kind: "none",
            member: None,
        });
    };
    if !path.is_file() {
        return Err(format!("missing content: {}", path.display()).into());
    }
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    // As in RetroArch 4e439082 tasks/task_content.c, block_extract keeps
    // the parent archive intact. Here the frozen ID, not a loaded core,
    // tells us whether to pass the container or select a member.
    if let Some(pin) = v2_pin
        && ext.eq_ignore_ascii_case("zip")
    {
        let id = file_id(path)?;
        if blake3::Hash::from(id).to_string() == pin {
            return Ok(Identity {
                id,
                kind: "intact_zip",
                member: None,
            });
        }
    }
    if retroflux_libretro::is_archive_extension(ext) {
        let (name, data) = retroflux_libretro::read_archive_member(path, extensions)?;
        Ok(Identity {
            id: content_id(Some(data.as_slice()))?,
            kind: "member",
            member: Some(name),
        })
    } else {
        let id = if v2_pin.is_some() {
            file_id(path)?
        } else {
            content_id(Some(File::open(path)?))?
        };
        let kind = if ext.eq_ignore_ascii_case("chd") {
            "chd"
        } else {
            "bytes"
        };
        Ok(Identity {
            id,
            kind,
            member: None,
        })
    }
}

fn firmware(project: &Project, pins: &crate::firmware::Pins) -> AppResult<Vec<Value>> {
    let sources = &project.paths.firmware;
    let verified = crate::firmware::Firmware::verified(sources, pins)?;
    verified
        .pins
        .iter()
        .map(|(name, pin)| {
            let path = serde_json::to_value(sources[name].canonicalize()?)?;
            Ok(json!({"name":name,"pin":pin,"path":path}))
        })
        .collect()
}

fn verify(
    project: &Project,
    suite: &Suite,
    name: &str,
    case: &Case,
    pin: &Pin,
    extensions: &[String],
    v2_firmware: Option<&[Value]>,
) -> AppResult<Value> {
    let root = project.workspace(suite);
    let recording =
        project.pinned_path(&root.strip_prefix(&project.root)?.join(&case.recording))?;
    let replay = open_recording(&recording, case, Some(pin))?;
    replay.check_controllers(v2_firmware.is_some() && case.single_pad)?;
    // Content may be linked to a private collection. Preserve the logical
    // filename, including the extension used to select the archive policy.
    let content = case.content.as_ref().map(|path| root.join(path));
    let Identity { id, member, kind } = identity(
        content.as_deref(),
        extensions,
        v2_firmware.map(|_| pin.content.as_str()),
    )?;
    replay.check_content(id)?;
    if blake3::Hash::from(id).to_string() != pin.content {
        return Err("content differs from frozen lock".into());
    }
    let mut row = json!({
        "suite":name,"group":suite.group,"mode":suite.mode,"id":case.id,
        "content":serde_json::to_value(content)?,"zip_member":member,"content_id":pin.content,
        "recording":serde_json::to_value(recording)?,"encoding":replay.encoding(),
        "recording_checksum":pin.recording_checksum,"frames":pin.frames,
        "reference_options":pin.options,"candidate_options":project.modes[&suite.mode].candidate_options,
    });
    if let Some(files) = v2_firmware {
        row["native"] = json!({"kind":kind,"firmware":files,"single_pad":case.single_pad});
    }
    Ok(row)
}

pub(super) fn run(project: &Project, args: &ArgMatches) -> AppResult<u8> {
    let v2 = args.get_flag("v2");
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
        let files = if v2 {
            if !lock.plan.firmware.is_empty() && !args.contains_id("local") {
                return Err("pinned firmware requires an explicit trusted --local file".into());
            }
            Some(firmware(project, &lock.plan.firmware)?)
        } else {
            if !lock.plan.firmware.is_empty() {
                return Err("native workload v1 cannot represent pinned firmware".into());
            }
            None
        };
        let start = cases.len();
        for case in &lock.plan.cases {
            if (fast && !case.fast) || single.is_some_and(|id| id != &case.id) {
                continue;
            }
            let pin = &lock.expected[&case.id];
            if args.get_flag("reject-shutdown") && pin.shutdown {
                return Err(
                    format!("{name}/{}: frozen reference requested shutdown", case.id).into(),
                );
            }
            let row = verify(
                project,
                suite,
                name,
                case,
                pin,
                &extensions,
                files.as_deref(),
            )
            .map_err(|e| format!("{name}/{}: {e}", case.id))?;
            cases.push(row);
        }
        if cases.len() == start {
            return Err(format!("{name}: no matching cases").into());
        }
    }
    let schema = if v2 {
        "retroflux.workload.v2"
    } else {
        "retroflux.workload.v1"
    };
    let report = json!({"schema":schema,"project":project.project.name,"cases":cases});
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intact_zip_and_chd_use_the_whole_file_not_an_archive_member() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("set.ZIP");
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        for name in ["a.bin", "b.bin"] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"rom").unwrap();
        }
        writer.finish().unwrap();
        let chd = dir.path().join("game.CHD");
        std::fs::write(&chd, b"disc").unwrap();
        assert!(identity(Some(&zip), &[], None).is_err());
        for (path, kind) in [(zip, "intact_zip"), (chd, "chd")] {
            let id = content_id(Some(File::open(&path).unwrap())).unwrap();
            let pin = blake3::Hash::from(id).to_string();
            let selected = identity(Some(&path), &[], Some(&pin)).unwrap();
            assert_eq!(selected.kind, kind);
            assert_eq!(selected.id, id);
            assert!(selected.member.is_none());
        }
    }
}
