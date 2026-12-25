//! Reduce diagnostic input without repinning the route or its observations.
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgMatches, Command, value_parser};
use retroflux_recording::{Frame, Recording, Replay};
use serde_json::{Value, json};

use super::{Project, replay};
use crate::AppResult;
use crate::diff::suite::{self, Core, manifest::Frozen};

pub(crate) fn command() -> Command {
    Command::new("minimize")
        .about("Reduce a frozen project failure to a diagnostic recording (always JSON)")
        .arg(
            Arg::new("case")
                .long("case")
                .value_name("ID")
                .required(true),
        )
        .arg(Arg::new("suite").long("suite").value_name("NAME"))
        .arg(
            Arg::new("output")
                .long("output")
                .required(true)
                .value_name("NEW.rfr")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("attempts")
                .long("attempts")
                .default_value("32")
                .value_parser(value_parser!(u32).range(1..=256))
                .help("Maximum trial comparisons, excluding original and final verification"),
        )
        .arg(super::json_arg())
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<u8> {
    let mut out = json!({"schema":"retroflux.minimize.v1", "acceptance":false,
        "published":false, "attempts":0});
    let code = match minimize(args, &mut out) {
        Ok(()) => {
            out["status"] = json!("reduced");
            out["published"] = json!(true);
            0
        }
        Err(reason) => {
            out["status"] = json!("blocked");
            out["error"] = json!(reason);
            2
        }
    };
    writeln!(io::stdout().lock(), "{out}")?;
    Ok(code)
}

fn same_failure(original: &Value, trial: &Value) -> bool {
    // In addition to byte offsets and values, keep the first pixel, sample,
    // size change or shutdown direction. Do not print those private details.
    original["differences"] == trial["differences"] && original["details"] == trial["details"]
}

fn encode(path: &Path, source: &Replay, frames: &[Frame]) -> AppResult<Recording> {
    let mut recording = Recording::create_with_layout(
        path,
        source.content(),
        source.single_pad(),
        source.layout(),
    )?;
    for &frame in frames {
        recording.push(frame)?;
    }
    Ok(recording)
}

// Every proposal strictly removes frames or replaces controls with neutral.
// Start with the observed prefix, but count it only after a successful replay.
fn reduce(
    mut best: Vec<Frame>,
    truncated: bool,
    budget: u32,
    mut test: impl FnMut(&[Frame]) -> AppResult<bool>,
) -> AppResult<Option<Vec<Frame>>> {
    let mut remaining = budget;
    let mut changed = false;
    if truncated {
        remaining -= 1;
        if !test(&best)? {
            return Err("unstable prefix".into());
        }
        changed = true;
    }
    // A necessary hold may include unrelated buttons. Try dropping each
    // button or complete analog axis across all players (v1 frame layout).
    for control in 0..20 {
        if remaining == 0 {
            break;
        }
        let mut trial = best.clone();
        for frame in &mut trial {
            for pad in frame.0.as_chunks_mut::<10>().0 {
                if control < 16 {
                    pad[control / 8] &= !(1 << (control % 8));
                } else {
                    let axis = 2 + 2 * (control - 16);
                    pad[axis..axis + 2].fill(0);
                }
            }
        }
        if trial != best {
            remaining -= 1;
            if test(&trial)? {
                best = trial;
                changed = true;
            }
        }
    }
    // Try whole holds before individual steps. Deletion also tries to move
    // the failure earlier, but never substitutes a different first mismatch.
    let mut width = best.len();
    while width > 0 && remaining > 0 {
        let mut start = 0;
        while start < best.len() && remaining > 0 {
            let end = (start + width).min(best.len());
            if best[start..end].iter().any(|f| *f != Frame::default()) {
                let mut trial = best.clone();
                trial[start..end].fill(Frame::default());
                remaining -= 1;
                if test(&trial)? {
                    best = trial;
                    changed = true;
                }
            }
            if remaining > 0 && end - start < best.len() {
                let mut trial = best.clone();
                trial.drain(start..end);
                remaining -= 1;
                if test(&trial)? {
                    best = trial;
                    changed = true;
                    continue;
                }
            }
            start = end;
        }
        width /= 2;
    }
    Ok(changed.then_some(best))
}

// Only fixed error labels cross the reporting boundary. Loader, worker and
// filesystem errors can include private paths, options and content names.
fn minimize(args: &ArgMatches, out: &mut Value) -> Result<(), &'static str> {
    let output = args.get_one::<PathBuf>("output").unwrap();
    let budget = *args.get_one::<u32>("attempts").unwrap();
    if output.extension().is_none_or(|ext| ext != "rfr") || output.try_exists().unwrap_or(true) {
        return Err("expected a new .rfr output");
    }
    let path = |key| args.get_one::<PathBuf>(key).map(PathBuf::as_path);
    let project =
        Project::load(path("project"), path("local")).map_err(|_| "cannot load project")?;
    let selection = replay::select(&project, "minimize", args)
        .map_err(|_| "select one frozen project case; specify --suite if ambiguous")?;
    let [(name, suite)] = selection.as_slice() else {
        return Err("select one suite");
    };
    if suite.kind != "frozen" {
        return Err("minimization requires a frozen suite");
    }
    let blocked = "frozen replay blocked; check project pins and suite run";
    let (code, report) = replay::investigate(&project, suite, args).map_err(|_| blocked)?;
    let row = &report["cases"][0];
    out["suite"] = json!(name);
    out["case"] = row["id"].clone();
    out["original"] = json!({"status":row["status"], "frame":row["frame"],
        "channels":row["compare"], "differences":row["differences"],
        "lock_checksum":report["lock_checksum"], "reference_blake3":report["reference_blake3"],
        "candidate_blake3":report["candidate_blake3"]});
    if let Some(pins) = report.get("firmware") {
        out["original"]["firmware"] = pins.clone();
    }
    if code == 0 {
        return Err("original case passed");
    }
    if code != 1
        || row["status"] != "fail"
        || row["differences"].as_array().is_none_or(Vec::is_empty)
    {
        return Err(blocked);
    }
    let frame = row["frame"].as_u64().ok_or(blocked)?;
    // Bound the two in-memory input buffers independently of compressed size.
    if !(1..=1_000_000).contains(&frame) {
        return Err("need a divergence at step 1 through 1000000");
    }
    let root = project.workspace(suite);
    let lock = Frozen::load(&root.join("lock.json")).map_err(|_| blocked)?;
    if report["lock_checksum"] != lock.checksum {
        return Err(blocked);
    }
    let case = lock
        .plan
        .cases
        .iter()
        .find(|c| row["id"] == c.id)
        .ok_or(blocked)?;
    let pin = &lock.expected[&case.id];
    let mut source = Replay::open(&root.join(&case.recording)).map_err(|_| blocked)?;
    if source.frames() != pin.frames
        || blake3::Hash::from(source.checksum()).to_string() != pin.recording_checksum
    {
        return Err(blocked);
    }
    out["original"]["frames"] = json!(pin.frames);
    out["original"]["recording_checksum"] = json!(pin.recording_checksum);
    let frames = (0..frame)
        .map(|_| source.read_frame().map(Frame))
        .collect::<io::Result<Vec<_>>>()
        .map_err(|_| blocked)?;
    let firmware =
        crate::firmware::Firmware::verified(&project.paths.firmware, &lock.plan.firmware)
            .map_err(|_| blocked)?;
    let reference = Core {
        firmware: &firmware,
        path: project.reference().map_err(|_| blocked)?,
        options: &lock.plan.reference_options,
    };
    let candidate = Core {
        firmware: &firmware,
        path: project.candidate().map_err(|_| blocked)?,
        options: &project.modes[&suite.mode].candidate_options,
    };
    let compare = |path: &Path| suite::variant(&root, case, pin, path, &reference, &candidate);
    let mut attempts = 0;
    let mut accepted = Value::Null;
    let result = reduce(frames, frame < pin.frames, budget, |trial| {
        attempts += 1;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("trial.rfr");
        encode(&path, &source, trial)?.publish(trial.len(), |_| Ok(()))?;
        let result = compare(&path)?;
        if attempts == 1 && frame < pin.frames && result["frame"] != frame {
            return Err("unstable prefix".into());
        }
        if same_failure(row, &result) {
            accepted = result;
            return Ok(true);
        }
        Ok(false)
    });
    out["attempts"] = json!(attempts);
    let best = result
        .map_err(|_| "trial blocked or unstable")?
        .ok_or("no reduction found within budget")?;
    let verify = |path: &Path| -> AppResult<()> {
        // Reopen the exact file about to be atomically published. Require
        // repeatability at the same step as the winning search attempt.
        if compare(path)? != accepted
            || suite::digest(reference.path)? != lock.reference_blake3
            || report["candidate_blake3"] != suite::digest(candidate.path)?
        {
            return Err("unstable evidence".into());
        }
        project.check_pins(suite)?;
        Ok(())
    };
    encode(output, &source, &best)
        .and_then(|recording| recording.publish(best.len(), verify))
        .map_err(|_| "final validation or no-clobber publication failed")?;
    out["evidence"] = json!({"frames":best.len(), "frame":accepted["frame"],
        "recording_checksum":accepted["recording_checksum"], "differences":accepted["differences"],
        "rechecked":true});
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_requires_every_channel_and_both_byte_values_but_not_timing() {
        let original = json!({"frame":7, "details":[], "differences":[
            {"channel":"video"}, {"channel":"system", "offset":0, "reference":1, "candidate":2}
        ]});
        let mut earlier = original.clone();
        earlier["frame"] = json!(3);
        assert!(same_failure(&original, &earlier));
        for field in ["offset", "reference", "candidate"] {
            let mut changed = earlier.clone();
            changed["differences"][1][field] = json!(9);
            assert!(!same_failure(&original, &changed));
        }
        earlier["differences"].as_array_mut().unwrap().remove(0);
        assert!(!same_failure(&original, &earlier));
    }

    #[test]
    fn interval_deletion_can_move_a_required_press_earlier() -> AppResult<()> {
        let mut frames = vec![Frame::default(); 8];
        frames[7].0[0] = 1;
        let reduced = reduce(frames, false, 32, |trial| {
            Ok(trial.last().unwrap().0[0] == 1)
        })?
        .unwrap();
        assert_eq!(reduced.len(), 1);
        assert_eq!(reduced[0].0[0], 1);
        Ok(())
    }
}
