//! Investigate one frozen replay. A diagnostic capture never changes the
//! comparison, its pinned inputs or the channels used to produce the verdict.
use std::fs::{self, File};
use std::io::{self, Seek, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_core::Location;
use retroflux_trace::investigate::Target;
use serde_json::{Value, json};

use super::{Project, adapter, replay};
use crate::AppResult;
use crate::diff::suite::manifest::Frozen;
use crate::trace::captured::{self, Stream, Window};

pub(crate) fn command(command: Command) -> Command {
    command
        .arg(
            Arg::new("case")
                .long("case")
                .value_name("ID")
                .help("Replay one frozen project case; capture on divergence"),
        )
        .arg(Arg::new("suite").long("suite").requires("case"))
        .arg(
            Arg::new("events")
                .long("events")
                .requires("case")
                .value_parser(value_parser!(u32).range(1..=250_000))
                .help("Capture budget per adapter (default 100000)"),
        )
        .arg(
            Arg::new("lookback")
                .long("lookback")
                .requires("case")
                .value_parser(value_parser!(u32))
                .help("Begin capture this many steps before the first difference (default 2)"),
        )
        .arg(
            Arg::new("output-dir")
                .long("output-dir")
                .requires("case")
                .value_parser(value_parser!(PathBuf))
                .help("Keep validated captures in a new private directory"),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .help("Emit JSON (always enabled)"),
        )
}

pub(crate) fn run(args: &ArgMatches) -> ExitCode {
    let mut out =
        json!({"schema":"retroflux.case-investigation.v1", "case":args.get_one::<String>("case")});
    let code = match investigate(args, &mut out) {
        Ok(code) => code,
        Err(error) => {
            out["error"] = json!(error.to_string());
            2
        }
    };
    out["status"] = json!(match code {
        0 => "matched",
        1 => "different",
        _ => "blocked",
    });
    if let Err(error) = writeln!(io::stdout().lock(), "{out}") {
        eprintln!("cannot write investigation: {error}");
        return ExitCode::from(2);
    }
    ExitCode::from(code)
}

fn investigate(args: &ArgMatches, out: &mut Value) -> AppResult<u8> {
    let path = |key| args.get_one::<PathBuf>(key).map(PathBuf::as_path);
    let project = Project::load(path("project"), path("local"))?;
    let selection = replay::select(&project, "investigate", args)?;
    let [(name, suite)] = selection.as_slice() else {
        return Err("select exactly one suite".into());
    };
    if suite.kind != "frozen" {
        return Err("investigation requires a frozen suite".into());
    }
    out["suite"] = json!(name);
    out["mode"] = json!(suite.mode);
    let (code, replay) = replay::investigate(&project, suite, args)?;
    let row = &replay["cases"][0];
    out["replay"] = json!({
        "status":row["status"], "frame":row["frame"], "channels":row["compare"],
        "differences":row["differences"], "details":row["details"],
        "reference_blake3":replay["reference_blake3"], "candidate_blake3":replay["candidate_blake3"],
        "lock_checksum":replay["lock_checksum"],
    });
    if let Some(pins) = replay.get("firmware") {
        out["replay"]["firmware"] = pins.clone();
    }
    if code != 1 {
        out["execution"] = json!({"status":"not_requested"});
        return Ok(code);
    }
    if replay.get("firmware").is_some() {
        out["execution"] = json!({"status":"unavailable", "reason":"trace adapters cannot receive pinned firmware"});
        return Ok(1);
    }
    let frame = row["frame"].as_u64().ok_or("missing divergent frame")?;
    let paths = &project.paths;
    if frame == 0 || (paths.reference_adapter.is_none() && paths.candidate_adapter.is_none()) {
        let reason = if frame == 0 {
            "difference before the first input step"
        } else {
            "no trace adapters configured in --local"
        };
        out["execution"] = json!({"status":"unavailable", "reason":reason});
        return Ok(1);
    }
    let root = project.workspace(suite);
    let lock = Frozen::load(&root.join("lock.json"))?;
    if replay["lock_checksum"] != lock.checksum {
        return Err("lock changed during replay".into());
    }
    let case = lock
        .plan
        .cases
        .iter()
        .find(|c| row["id"] == c.id)
        .ok_or("missing frozen case")?;
    let pin = &lock.expected[&case.id];
    let content = case.content.as_ref().map(|p| root.join(p));
    let lookback = args.get_one::<u32>("lookback").copied().unwrap_or(2);
    let window = Window {
        content: content.as_deref(),
        content_id: &pin.content,
        divergent: frame,
        checksum: &pin.recording_checksum,
        frames: pin.frames,
        first: frame.saturating_sub(u64::from(lookback)).max(1),
        count: args.get_one::<u32>("events").copied().unwrap_or(100_000),
    };
    let target = target(args, &row["differences"]);
    let request = json!({
        "schema":"retroflux.capture.v1", "mode":suite.mode, "case":case.id,
        "content":serde_json::to_value(&content)?, "content_id":pin.content, "recording":serde_json::to_value(root.join(&case.recording))?,
        "recording_checksum":pin.recording_checksum, "frames":pin.frames,
        "first_frame":window.first,"event_count":window.count, "divergent_frame":frame,
    });
    out["window"] = json!({"first_frame":window.first, "event_count":window.count,
        "recording_checksum":pin.recording_checksum, "content_id":pin.content});
    out["target"] = match target {
        Some(Target::Address(address)) => json!({"address":address}),
        Some(Target::Physical(l)) => json!({"region":l.region,"offset":l.offset}),
        None => Value::Null,
    };
    let pair = Capture {
        project: &project,
        request,
        window,
        replay: &replay,
    };
    let history = *args.get_one::<u32>("history").unwrap() as usize;
    out["execution"] = json!({"status":"blocked"});
    out["execution"] = pair.compare(target, history, path("output-dir"))?;
    Ok(1)
}

fn target(args: &ArgMatches, differences: &Value) -> Option<Target> {
    if let Some(address) = args.get_one::<u64>("address") {
        return Some(Target::Address(*address));
    }
    if let Some(offset) = args.get_one::<u64>("system-offset") {
        return Some(Target::Physical(Location {
            region: "system",
            offset: *offset,
        }));
    }
    differences.as_array()?.iter().find_map(|item| {
        Some(Target::Physical(Location {
            region: captured::memory_region(item["channel"].as_str()?)?,
            offset: item["offset"].as_u64()?,
        }))
    })
}

struct Capture<'a> {
    project: &'a Project,
    request: Value,
    window: Window<'a>,
    replay: &'a Value,
}

impl Capture<'_> {
    fn side(&self, side: &str, executable: &Path, core: &Path) -> AppResult<(File, Stream)> {
        let mut request = self.request.clone();
        request["side"] = json!(side);
        request["core"] = serde_json::to_value(core)?;
        request["core_blake3"] = self.replay[format!("{side}_blake3")].clone();
        request["options"] = self.replay[format!("{side}_options")].clone();
        let id = blake3::hash(&serde_json::to_vec(&request)?).to_string();
        request["request_id"] = json!(id);
        let file = adapter::capture(
            executable,
            &request,
            2048 * (1 + u64::from(self.window.count)),
        )?;
        let stream = captured::decode(file.try_clone()?, &self.window, &id)?;
        Ok((file, stream))
    }

    fn compare(
        self,
        target: Option<Target>,
        history: usize,
        output: Option<&Path>,
    ) -> AppResult<Value> {
        let paths = &self.project.paths;
        let (Some(left), Some(right)) = (&paths.reference_adapter, &paths.candidate_adapter) else {
            return Err(
                "both reference_adapter and candidate_adapter are required in local paths".into(),
            );
        };
        let (a, reference) = self
            .side("reference", left, self.project.reference()?)
            .map_err(|e| format!("reference capture: {e}"))?;
        let (b, candidate) = self
            .side("candidate", right, self.project.candidate()?)
            .map_err(|e| format!("candidate capture: {e}"))?;
        let mut report = captured::compare(reference, candidate, target, history, &self.window)?;
        if let Some(dir) = output {
            publish(dir, a, b, &mut report)?;
        }
        Ok(report)
    }
}

fn publish(dir: &Path, a: File, b: File, report: &mut Value) -> AppResult<()> {
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    let mut created = Vec::new();
    let result = (|| {
        for (name, mut file) in [("reference", a), ("candidate", b)] {
            file.rewind()?;
            let path = dir.join(name);
            report[name]["path"] = serde_json::to_value(&path)?;
            let mut output = File::create_new(&path)?;
            created.push(path);
            io::copy(&mut file, &mut output)?;
        }
        Ok(())
    })();
    if result.is_err() {
        for path in created {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(dir);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_second_copy_does_not_leave_partial_evidence() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("captures");
        let a = tempfile::tempfile().unwrap();
        let b = File::open(root.path()).unwrap(); // directories cannot be copied as files
        assert!(publish(&dir, a, b, &mut json!({})).is_err());
        assert!(!dir.exists());
    }
}
