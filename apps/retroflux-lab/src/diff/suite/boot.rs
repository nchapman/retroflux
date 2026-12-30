//! Neutral power-on regression, separate from reviewed gameplay. One atomic
//! directory per case lets a long recording batch resume without repinning.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_recording::{Frame, Recording, Replay};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::super::{Channel, Peer, peer::WorkerSettings};
use super::{AppResult, Core, Pin, digest, evaluate::fingerprint, parent, run_cases};
use crate::firmware::{self, Firmware};

pub(crate) fn command(reference: Arg, candidate: Arg, option: Arg) -> Command {
    let action = |name: &'static str, about: &'static str| {
        Command::new(name)
            .about(about)
            .arg(firmware::argument())
            .arg(
                Arg::new("plan")
                    .required(true)
                    .value_name("PLAN")
                    .value_parser(value_parser!(PathBuf)),
            )
            .arg(
                Arg::new("case")
                    .long("case")
                    .value_name("ID")
                    .help("Select one case by ID"),
            )
            .arg(
                Arg::new("jobs")
                    .long("jobs")
                    .short('j')
                    .value_name("N")
                    .default_value("1")
                    .value_parser(value_parser!(u32).range(1..=32))
                    .help("Run up to N cases at once (1–32)"),
            )
            .arg(Arg::new("json").long("json").action(ArgAction::SetTrue))
    };
    Command::new("boot")
        .about("Record or check neutral power-on output (not gameplay)")
        .subcommand_required(true)
        .subcommand(
            action(
                "record",
                "Verify two cold reference runs before pinning new cases",
            )
            .arg(reference),
        )
        .subcommand(
            action("check", "Replay only the candidate against frozen output")
                .arg(candidate)
                .arg(option),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u32,
    frames: u64,
    #[serde(default)]
    reference_options: Vec<String>,
    #[serde(default)]
    firmware: firmware::Pins,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    content: PathBuf,
}

impl Plan {
    fn load(path: &Path) -> AppResult<Self> {
        let plan: Self = serde_json::from_slice(&fs::read(path)?).map_err(|e| {
            format!(
                "invalid boot plan at line {}, column {}",
                e.line(),
                e.column()
            )
        })?;
        if plan.version != 1 || plan.cases.is_empty() || !(1..=10_000).contains(&plan.frames) {
            return Err(
                "expected boot plan version 1, 1–10000 frames and at least one case".into(),
            );
        }
        let mut ids = BTreeSet::new();
        for case in &plan.cases {
            let id = &case.id;
            if matches!(id.as_str(), "" | "." | "..")
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || !ids.insert(id.to_ascii_lowercase())
            {
                return Err("invalid or duplicate boot case ID".into());
            }
        }
        retroflux_libretro::parse_option_overrides(
            plan.reference_options.iter().map(String::as_str),
        )
        .map_err(|_| "invalid reference options")?;
        Ok(plan)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    version: u32,
    id: String,
    reference_blake3: String,
    reference_options: Vec<String>,
    // Preserve the checksum of version 1 locks recorded without firmware.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    firmware: firmware::Pins,
    // The file digest also works on resume without loading the core. The
    // replay ID in the pin separately covers the selected archive member.
    content_blake3: String,
    recording_blake3: String,
    expected: Pin,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    baseline: Baseline,
    checksum: String,
}

impl Baseline {
    fn checksum(&self) -> AppResult<String> {
        Ok(blake3::hash(&serde_json::to_vec(self)?).to_string())
    }

    fn load(dir: &Path) -> AppResult<Self> {
        let path = dir.join("lock.json");
        if !path.is_file() || path.is_symlink() {
            return Err("missing or invalid boot lock".into());
        }
        let lock: Lock =
            serde_json::from_slice(&fs::read(path)?).map_err(|_| "invalid boot lock")?;
        if lock.baseline.version != 1 || lock.baseline.checksum()? != lock.checksum {
            return Err("boot lock integrity check failed".into());
        }
        Ok(lock.baseline)
    }

    fn replay(&self, path: &Path) -> AppResult<Replay> {
        let pin = &self.expected;
        if !path.is_file() || path.is_symlink() {
            return Err("missing or invalid boot recording".into());
        }
        let replay = Replay::open(path).map_err(|_| "invalid boot recording")?;
        if replay.frames() != pin.frames
            || pin.observations.len() as u64 != pin.frames + 1
            || blake3::Hash::from(replay.content()).to_string() != pin.content
            || blake3::Hash::from(replay.checksum()).to_string() != pin.recording_checksum
            || digest(path).map_err(|_| "unreadable boot recording")? != self.recording_blake3
        {
            return Err("boot recording differs from lock".into());
        }
        Ok(replay)
    }
}

#[derive(Serialize)]
struct Row {
    status: &'static str,
    frame: Option<u64>,
    detail: String,
}

struct Batch<'a> {
    root: &'a Path,
    plan: &'a Plan,
    core: Core<'a>,
    reference_hash: Option<String>,
}

impl Batch<'_> {
    fn launch(&self, content: &PathBuf) -> AppResult<Peer> {
        Peer::launch(
            "boot",
            self.core.path,
            self.core.options.iter(),
            Some(content),
            &[Channel::Video, Channel::Audio, Channel::Av],
            WorkerSettings {
                recording: true,
                private: true,
                verbose_core_logs: Some(false),
                ..Default::default()
            },
            self.core.firmware,
        )
        .map_err(|_| "cannot launch boot worker".into())
    }

    fn record(&self, content: &PathBuf, input: &Path, row: &mut Row) -> AppResult<Pin> {
        let mut peer = self.launch(content)?;
        row.frame = Some(0);
        let initial = peer.receive(0)?;
        let id = initial.content.ok_or("missing content identity")?;
        let options = peer.options()?;
        let mut recording =
            Recording::create(input, id).map_err(|_| "cannot create boot recording")?;
        let mut observations = vec![fingerprint(&initial)];
        let mut shutdown = initial.shutdown;
        for frame in 1..=self.plan.frames {
            if shutdown {
                return Err("early reference shutdown".into());
            }
            row.frame = Some(frame);
            peer.step(Frame::default())?;
            let summary = peer.receive(frame)?;
            observations.push(fingerprint(&summary));
            shutdown = summary.shutdown;
            recording.push(Frame::default())?;
        }
        peer.close_bounded()?;
        recording
            .publish(self.plan.frames as usize, |_| Ok(()))
            .map_err(|_| "cannot finalize boot recording")?;
        let replay = Replay::open(input).map_err(|_| "invalid new recording")?;
        Ok(Pin {
            content: blake3::Hash::from(id).to_string(),
            options,
            observations,
            shutdown,
            recording_checksum: blake3::Hash::from(replay.checksum()).to_string(),
            frames: self.plan.frames,
        })
    }

    fn compare(
        &self,
        content: &PathBuf,
        mut replay: Replay,
        pin: &Pin,
        row: &mut Row,
    ) -> AppResult<()> {
        row.frame = Some(0);
        let mut peer = self.launch(content)?;
        for frame in 0..=pin.frames {
            row.frame = Some(frame);
            if frame > 0 {
                peer.step(Frame(replay.read_frame()?))?;
            }
            let summary = peer.receive(frame)?;
            if frame == 0 {
                replay.check_content(summary.content.ok_or("missing content identity")?)?;
                if self.reference_hash.is_some() && peer.options()? != pin.options {
                    return Err("unstable reference options".into());
                }
            }
            if summary.shutdown && frame < pin.frames {
                return Err("early shutdown".into());
            }
            if fingerprint(&summary) != pin.observations[frame as usize] {
                if self.reference_hash.is_some() {
                    return Err("reference self-replay differs".into());
                }
                row.status = "fail";
                return Err("candidate output differs".into());
            }
        }
        peer.close_bounded()
    }

    fn visit(&self, case: &Case, row: &mut Row) -> AppResult<&'static str> {
        let content = self.root.join(&case.content);
        if !content.is_file() {
            return Err("missing content".into());
        }
        let content_hash = digest(&content).map_err(|_| "cannot read content")?;
        let boots = self.root.join("boots");
        let dir = boots.join(&case.id);
        if let Some(hash) = &self.reference_hash
            && !dir.try_exists()?
        {
            let temp = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(&boots)
                .map_err(|_| "cannot create private boot directory")?;
            let input = temp.path().join("input.rfr");
            let expected = self.record(&content, &input, row)?;
            let baseline = Baseline {
                version: 1,
                id: case.id.clone(),
                reference_blake3: hash.clone(),
                reference_options: self.plan.reference_options.clone(),
                firmware: self.core.firmware.pins.clone(),
                content_blake3: content_hash,
                recording_blake3: digest(&input).map_err(|_| "cannot read new recording")?,
                expected,
            };
            self.compare(&content, baseline.replay(&input)?, &baseline.expected, row)?;
            // A long batch may outlive a local rebuild or content update.
            if digest(self.core.path).map_err(|_| "cannot read reference core")? != *hash
                || digest(&content).map_err(|_| "cannot read content")? != baseline.content_blake3
            {
                return Err("reference build or content changed during recording".into());
            }
            let lock = Lock {
                checksum: baseline.checksum()?,
                baseline,
            };
            fs::write(temp.path().join("lock.json"), serde_json::to_vec(&lock)?)?;
            // Rename never replaces a nonempty directory, even with concurrent recorders.
            fs::rename(temp.path(), dir)?;
            return Ok("recorded");
        }
        if !dir.is_dir() || dir.is_symlink() {
            return Err("missing or invalid boot directory".into());
        }
        let baseline = Baseline::load(&dir)?;
        if baseline.firmware != self.core.firmware.pins {
            return Err("boot firmware differs from lock".into());
        }
        if baseline.id != case.id
            || baseline.expected.frames != self.plan.frames
            || baseline.reference_options != self.plan.reference_options
            || baseline.content_blake3 != content_hash
        {
            return Err("boot plan or content differs from lock".into());
        }
        let replay = baseline.replay(&dir.join("input.rfr"))?;
        if let Some(hash) = &self.reference_hash {
            if *hash != baseline.reference_blake3 {
                return Err("reference build differs from lock".into());
            }
            return Ok("cached");
        }
        self.compare(&content, replay, &baseline.expected, row)?;
        Ok("matched")
    }
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<u8> {
    let (action, args) = args.subcommand().expect("required by clap");
    let path = args.get_one::<PathBuf>("plan").unwrap();
    let root = parent(path);
    let plan = Plan::load(path)?;
    let single = args.get_one::<String>("case");
    let mut selected: Vec<_> = plan
        .cases
        .iter()
        .filter(|c| single.is_none_or(|id| id == &c.id))
        .map(|case| {
            (
                case,
                Row {
                    status: "blocked",
                    frame: None,
                    detail: String::new(),
                },
            )
        })
        .collect();
    if selected.is_empty() {
        return Err("unknown boot case".into());
    }
    let boots = root.join("boots");
    if boots.is_symlink() {
        return Err("expected a private boots directory, not a symlink".into());
    }
    let firmware = Firmware::suite(args, None, &plan.firmware)?;
    let candidate_options: Vec<String>;
    let (path, options, reference_hash) = if action == "record" {
        let path = args.get_one::<PathBuf>("reference").unwrap();
        let hash = digest(path).map_err(|_| "cannot read reference core")?;
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&boots)?;
        (path, &plan.reference_options, Some(hash))
    } else {
        candidate_options = args
            .get_many::<String>("candidate-option")
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        retroflux_libretro::parse_option_overrides(candidate_options.iter().map(String::as_str))
            .map_err(|_| "invalid candidate options")?;
        (
            args.get_one::<PathBuf>("candidate").unwrap(),
            &candidate_options,
            None,
        )
    };
    let batch = Batch {
        root,
        plan: &plan,
        core: Core {
            path,
            options,
            firmware: &firmware,
        },
        reference_hash,
    };
    let jobs = *args.get_one::<u32>("jobs").unwrap() as usize;
    run_cases(&mut selected, jobs, |(case, row)| {
        row.detail = match batch.visit(case, row) {
            Ok(detail) => {
                row.status = "pass";
                detail.into()
            }
            Err(error) => error.to_string(),
        };
    })?;
    let cases: BTreeMap<_, _> = selected
        .into_iter()
        .map(|(case, row)| (&case.id, row))
        .collect();
    let passed = cases.values().filter(|r| r.status == "pass").count();
    let failed = cases.values().filter(|r| r.status == "fail").count();
    let blocked = cases.len() - passed - failed;
    let code = if blocked > 0 {
        2
    } else if failed > 0 {
        1
    } else {
        0
    };
    if args.get_flag("json") {
        let mut report = json!({
            "version": 1, "action": action, "frames": plan.frames,
            "selected": cases.len(), "total": plan.cases.len(), "cases": cases,
            "passed": passed, "failed": failed, "blocked": blocked, "exit_code": code,
        });
        if !firmware.pins.is_empty() {
            report["firmware"] = json!(firmware.pins);
        }
        println!("{report}");
    } else {
        firmware::print(&firmware.pins);
        for (id, row) in cases {
            let frame = row
                .frame
                .map(|n| format!(" at frame {n}"))
                .unwrap_or_default();
            println!("{id}: {} — {}{frame}", row.status, row.detail);
        }
        println!("{passed} passed, {failed} failed, {blocked} blocked");
    }
    Ok(code)
}
