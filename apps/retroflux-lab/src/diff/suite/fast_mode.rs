//! Use a lock as a corpus, not as a source of portable machine states. The
//! port's exact engine supplies those, even when an upstream core froze it.
mod score;

use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use retroflux_libretro::parse_option_overrides;
use serde::Serialize;
use serde_json::json;

use super::super::{
    Channel, Frame, Peer, Replay,
    peer::{Context, Summary, WORK_CLOCK, WorkerSettings},
};
use super::{AppResult, Case, Frozen, Pin, digest, open_recording, parent};
use crate::firmware::Firmware;
use score::{Run, Score, score};

pub(super) fn command(candidate: Arg, candidate_option: Arg, single: Arg) -> Command {
    let core = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .value_parser(value_parser!(PathBuf))
            .help("Trusted libretro library; executes native code in a child process")
    };
    let option = |name: &'static str| {
        Arg::new(name)
            .long(name)
            .action(ArgAction::Append)
            .value_name("KEY=VALUE")
    };
    Command::new("fast-mode")
        .about("Check a timing-loose candidate against exact replay and nudged exact controls")
        .arg(
            Arg::new("manifest")
                .required(true)
                .value_name("LOCK")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(core("exact").required(true))
        .arg(
            option("exact-option")
                .help("Port's exact settings, also applied to controls (repeatable)"),
        )
        .arg(
            option("control")
                .required(true)
                .help("One independent timing override on exact (repeat for each nudge)"),
        )
        .arg(candidate)
        .arg(candidate_option)
        .arg(
            core("baseline")
                .help("Also measure this trusted previous build with the candidate options"),
        )
        .arg(crate::firmware::argument())
        .arg(single)
        .arg(
            Arg::new("window")
                .long("window")
                .value_parser(value_parser!(u64).range(1..=3600))
                .default_value("600")
                .help("Frames per window, including a shorter final window"),
        )
        .arg(
            Arg::new("from-frame")
                .long("from-frame")
                .value_parser(value_parser!(u64).range(1..))
                .requires("case")
                .help("Replay just one window starting here (one-based)"),
        )
        .arg(
            Arg::new("slip")
                .long("slip")
                .value_parser(value_parser!(u64).range(0..=30))
                .default_value("4")
                .help("Maximum alignment offset in frames"),
        )
        .arg(Arg::new("json").long("json").action(ArgAction::SetTrue))
}

struct Build<'a> {
    path: &'a Path,
    options: Vec<String>,
    hash: String,
}

impl<'a> Build<'a> {
    fn new(path: &'a Path, options: Vec<String>) -> AppResult<Self> {
        parse_option_overrides(options.iter().map(String::as_str))?;
        Ok(Self {
            path,
            options,
            hash: digest(path)?,
        })
    }
}

struct Route<'a> {
    case: &'a Case,
    pin: &'a Pin,
    firmware: &'a Firmware,
    content: Option<PathBuf>,
    recording: Replay,
}

impl Route<'_> {
    fn launch(&self, build: &Build<'_>, options: &[String]) -> AppResult<Peer> {
        if digest(build.path)? != build.hash {
            return Err("library changed during fast-mode replay".into());
        }
        let mut peer = Peer::launch(
            "fast-mode",
            build.path,
            options.iter(),
            self.content.as_ref(),
            &[Channel::Video, Channel::Audio],
            WorkerSettings {
                recording: true,
                single_pad: self.recording.single_pad(),
                devices: &self.recording.layout().candidate,
                verbose_core_logs: Some(false),
                ..Default::default()
            },
            self.firmware,
        )?;
        let start = peer.receive(0)?;
        let id = start.content.ok_or("missing content identity")?;
        self.recording.check_content(id)?;
        if blake3::Hash::from(id).to_string() != self.pin.content || start.shutdown {
            return Err("content differs from frozen lock or core shut down on load".into());
        }
        Ok(peer)
    }

    fn inputs(&mut self, n: u64) -> AppResult<Vec<Frame>> {
        (0..n)
            .map(|_| Ok(Frame(self.recording.read_frame()?)))
            .collect()
    }
}

// A NULL presentation after restore is a skip until the loader has seen
// pixels on the new timeline. Compare what is visible, not callback history.
fn visible(summary: &mut Summary, previous: &mut [u8; 32]) -> bool {
    let video = &mut summary.hashes[0];
    if video == blake3::hash(&[]).as_bytes() {
        *video = *previous;
    }
    let changed = video != previous;
    *previous = *video;
    changed
}

struct Window<'a> {
    first: u64,
    context: Context,
    inputs: Vec<Frame>,
    uninterrupted: Vec<Summary>,
    route: &'a Route<'a>,
}

impl Window<'_> {
    fn measure(&self, build: &Build<'_>, options: &[String], verify: bool) -> AppResult<Run> {
        let mut peer = self.route.launch(build, options)?;
        peer.import(&self.context)
            .map_err(|e| format!("cannot restore exact context: {e}"))?;
        let mut run = Run::start(&self.context.screen)?;
        let mut previous = *blake3::hash(&self.context.screen).as_bytes();
        for (i, &input) in self.inputs.iter().enumerate() {
            let frame = self.first + i as u64;
            let (mut summary, ns) = peer.timed_step(input, frame)?;
            let changed = visible(&mut summary, &mut previous);
            if summary.shutdown != self.uninterrupted[i].shutdown {
                return Err(format!("shutdown changed at frame {frame}").into());
            }
            if verify && summary != self.uninterrupted[i] {
                return Err(format!(
                    "restored exact output differs from uninterrupted replay at frame {frame}"
                )
                .into());
            }
            let video = if changed {
                peer.inspect(0)?
            } else {
                Vec::new()
            };
            run.push(&video, &peer.inspect(1)?, ns)?;
        }
        peer.close()?;
        Ok(run)
    }
}

#[derive(Serialize)]
struct Row {
    case: String,
    first: u64,
    frames: u64,
    #[serde(flatten)]
    result: Score,
    exact_ns: u64,
    candidate_ns: u64,
    baseline_ns: Option<u64>,
    candidate_over_baseline: Option<f64>,
    replay: String,
}

// Build a POSIX command from the parsed arguments. Never execute it here.
fn replay(args: &ArgMatches, case: &str, first: u64) -> AppResult<String> {
    let mut text = String::from("retroflux-lab suite fast-mode");
    for key in [
        "manifest",
        "exact",
        "exact-option",
        "control",
        "candidate",
        "candidate-option",
        "baseline",
        "firmware",
        "window",
        "slip",
    ] {
        for value in args.get_raw(key).into_iter().flatten() {
            let escaped = value
                .to_str()
                .ok_or("replay command needs UTF-8 paths")?
                .replace('\'', "'\\''");
            if key != "manifest" {
                text.push_str(&format!(" --{key}"));
            }
            text.push_str(&format!(" '{escaped}'"));
        }
    }
    Ok(format!("{text} --case={case} --from-frame {first}"))
}

struct Experiment<'a> {
    args: &'a ArgMatches,
    exact: Build<'a>,
    candidate: Build<'a>,
    baseline: Option<Build<'a>>,
    controls: Vec<String>,
    slip: usize,
}

impl Experiment<'_> {
    fn case(&self, mut route: Route<'_>, rows: &mut Vec<Row>) -> AppResult<()> {
        let window = *self.args.get_one::<u64>("window").unwrap();
        let selected = self.args.get_one::<u64>("from-frame").copied();
        let mut first = selected.unwrap_or(1);
        if first > route.pin.frames {
            return Err("window starts beyond recording".into());
        }
        let mut source = route.launch(&self.exact, &self.exact.options)?;
        let defaults = source.options()?;
        let mut controls = Vec::new();
        for control in &self.controls {
            let (key, value) = control
                .split_once('=')
                .ok_or("expected --control KEY=VALUE")?;
            if defaults.get(key).is_none_or(|current| current == value) {
                return Err(
                    format!("control {control} must change an advertised exact option").into(),
                );
            }
            let mut options =
                parse_option_overrides(self.exact.options.iter().map(String::as_str))?;
            options.insert(key.into(), value.into());
            let settings = options
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>();
            if controls.contains(&settings) {
                return Err("duplicate control".into());
            }
            controls.push(settings);
        }
        for frame in 1..first {
            source.step(Frame(route.recording.read_frame()?))?;
            if source.receive(frame)?.shutdown {
                return Err("shutdown before selected window".into());
            }
        }
        while first <= route.pin.frames {
            let frames = window.min(route.pin.frames - first + 1);
            let inputs = route.inputs(frames)?;
            let context = source
                .export()
                .map_err(|e| format!("cannot capture exact state before frame {first}: {e}"))?;
            let mut uninterrupted = Vec::new();
            let mut previous = *blake3::hash(&context.screen).as_bytes();
            for (i, &input) in inputs.iter().enumerate() {
                let frame = first + i as u64;
                source.step(input)?;
                let mut summary = source.receive(frame)?;
                visible(&mut summary, &mut previous);
                if summary.shutdown && frame != route.pin.frames {
                    return Err(format!("early shutdown at frame {frame}").into());
                }
                uninterrupted.push(summary);
            }
            let probe = Window {
                first,
                context,
                inputs,
                uninterrupted,
                route: &route,
            };
            let mut exact = vec![probe.measure(&self.exact, &self.exact.options, true)?];
            for settings in &controls {
                exact.push(probe.measure(&self.exact, settings, false)?);
            }
            let candidate = probe.measure(&self.candidate, &self.candidate.options, false)?;
            let baseline_ns = if let Some(build) = &self.baseline {
                Some(probe.measure(build, &build.options, false)?.ns)
            } else {
                None
            };
            rows.push(Row {
                case: route.case.id.clone(),
                first,
                frames,
                result: score(&candidate, &exact, self.slip, first),
                exact_ns: exact[0].ns,
                candidate_ns: candidate.ns,
                baseline_ns,
                candidate_over_baseline: baseline_ns
                    .filter(|&ns| ns != 0)
                    .map(|ns| candidate.ns as f64 / ns as f64),
                replay: replay(self.args, &route.case.id, first)?,
            });
            if selected.is_some() {
                break;
            }
            first += frames;
        }
        source.close()
    }
}

pub(super) fn run(args: &ArgMatches) -> AppResult<u8> {
    let path = |key: &str| args.get_one::<PathBuf>(key).unwrap().as_path();
    let options = |key: &str| {
        args.get_many::<String>(key)
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
    };
    let lock = path("manifest");
    let frozen = Frozen::load(lock)?;
    let firmware = Firmware::suite(args, None, &frozen.plan.firmware)?;
    let experiment = Experiment {
        args,
        exact: Build::new(path("exact"), options("exact-option"))?,
        candidate: Build::new(path("candidate"), options("candidate-option"))?,
        baseline: args
            .get_one::<PathBuf>("baseline")
            .map(|p| Build::new(p, options("candidate-option")))
            .transpose()?,
        controls: options("control"),
        slip: *args.get_one::<u64>("slip").unwrap() as usize,
    };
    let mut rows = Vec::new();
    for case in &frozen.plan.cases {
        if args
            .get_one::<String>("case")
            .is_some_and(|id| *id != case.id)
        {
            continue;
        }
        let pin = &frozen.expected[&case.id];
        let root = parent(lock);
        let route = Route {
            case,
            pin,
            firmware: &firmware,
            content: case.content.as_ref().map(|p| root.join(p)),
            recording: open_recording(&root.join(&case.recording), case, Some(pin))?,
        };
        experiment
            .case(route, &mut rows)
            .map_err(|e| format!("{}: {e}", case.id))?;
    }
    if rows.is_empty() {
        return Err("no matching frozen windows".into());
    }
    rows.sort_by(|a, b| b.result.excess.total_cmp(&a.result.excess));
    let outside = rows
        .iter()
        .take_while(|row| row.result.excess > 0.0)
        .count();
    if args.get_flag("json") {
        let report = json!({
            "version": 1,
            "lock": frozen.checksum,
            "exact": experiment.exact.hash,
            "candidate": experiment.candidate.hash,
            "baseline": experiment.baseline.map(|b| b.hash),
            "work_clock": format!("{WORK_CLOCK:?}"),
            "controls": experiment.controls,
            "slip": experiment.slip,
            "outside": outside,
            "windows": rows,
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Worker clock: {WORK_CLOCK:?}");
        for row in &rows {
            println!(
                "{} {} {}+{} frame {} excess {:.6}; exact {} ns, candidate {} ns{}",
                if row.result.excess > 0.0 {
                    "OUTSIDE"
                } else {
                    "PASS"
                },
                row.case,
                row.first,
                row.frames,
                row.result.frame,
                row.result.excess,
                row.exact_ns,
                row.candidate_ns,
                row.baseline_ns
                    .map(|v| format!(", baseline {v} ns"))
                    .unwrap_or_default()
            );
            if row.result.excess > 0.0 {
                println!(
                    "  {}\n  {}",
                    serde_json::to_string(&row.result)?,
                    row.replay
                );
            }
        }
        println!("{outside}/{} windows outside controls", rows.len());
    }
    Ok(u8::from(outside != 0))
}
