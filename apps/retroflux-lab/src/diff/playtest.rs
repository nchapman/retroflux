//! Keep checkpoints in a separate preview worker. The live core and the
//! independent power-on verifier never load or capture state.
mod action;
mod direct;
mod endpoint;
mod journal;
mod planner;
mod player;
pub(super) use endpoint::decision_url;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};

use super::peer::{Peer, Summary};
use super::{AppResult, Frame, Replay, recording::Recording};
use crate::firmware::Firmware;
use action::Gesture;
use journal::Journal;
use player::{Choice, Decision, Filmstrip, Player, Screen};
use serde_json::json;

pub(super) const MAX_DECISIONS: u32 = 256;
const TIME_BUDGET: &str = "playtest exceeded its session time budget";
// Allow a full run at the longest hold to seed a continuation.
const MAX_PREFIX_FRAMES: u64 = MAX_DECISIONS as u64 * 60;

fn session_budget(
    decisions: u32,
    prefix_frames: u64,
    hold: u32,
    replays_per_turn: usize,
    planner_every: Option<u32>,
) -> Duration {
    // Allow for checkpoint fallback: each choice can replay the prefix and
    // then 1, 2, ... turns of holds. An undo rebuilds at most one such path.
    let turns = u64::from(decisions);
    let path_frames = turns * prefix_frames + u64::from(hold) * turns * (turns + 1) / 2;
    const OLD_MAX_PATH_FRAMES: u64 = 128 * 10_000 + 60 * 128 * 129 / 2;
    let replay_seconds = match replays_per_turn {
        0 => 0, // Direct controls without undo.
        1 => 600 * path_frames / OLD_MAX_PATH_FRAMES,
        choices => 600 * path_frames * choices as u64 / (8 * OLD_MAX_PATH_FRAMES),
    };
    let seconds = (600 * turns / 128)
        .max(600 * prefix_frames / 10_000)
        .max(replay_seconds);
    // Budget a chat call like a move (600 / 128 seconds, rounded up).
    // Review the opening and every window, including a partial final one.
    let reviews = planner_every.map_or(0, |n| 1 + decisions.div_ceil(n));
    Duration::from_secs(seconds.max(600) + 5 * u64::from(reviews))
}

pub(super) fn endpoint_args() -> [Arg; 2] {
    [
        Arg::new("endpoint")
            .long("endpoint")
            .value_name("URL")
            .help("Trusted HTTP decision endpoint (model only; defaults to RETROFLUX_DECISION_URL or DECISION_URL)"),
        Arg::new("env-file")
            .long("env-file")
            .value_name("PATH")
            .value_parser(value_parser!(PathBuf))
            .conflicts_with("endpoint")
            .help("Read the decision URL from this trusted .env instead of the environment (model only)"),
    ]
}

pub(super) fn single_pad_arg() -> Arg {
    Arg::new("single-pad")
        .long("single-pad")
        .action(ArgAction::SetTrue)
        .help("Pin P1 digital joypad and disconnect P2 (requires advertised ports and .rfr)")
}

pub(super) fn command(core: Arg, content: Arg) -> Command {
    Command::new("playtest")
        .about("Prototype: choose inputs and verify a new recording from power-on")
        .arg(core)
        .arg(single_pad_arg().conflicts_with_all(["reference-controller", "candidate-controller"]))
        .args(super::controllers::arguments())
        .arg(Arg::new("rumble").long("rumble").action(ArgAction::SetTrue)
            .help("Require motor feedback and verify frame-end levels during playtest"))
        .arg(crate::firmware::argument())
        .arg(content)
        .arg(
            Arg::new("record-input")
                .long("record-input")
                .required(true)
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf))
                .help("New recording; published only after successful replay"),
        )
        .arg(Arg::new("capture-decisions").long("capture-decisions").value_name("DIR.rfdecisions")
            .value_parser(value_parser!(PathBuf))
            .help("Write a private local decision journal with screenshots to a new directory"))
        .arg(Arg::new("live").long("live").action(ArgAction::SetTrue)
            .conflicts_with_all(["experiment", "preview", "preview-jobs", "preview-grid", "preview-after", "prefer-new-views", "probe-control", "until-goal", "planner-rewind", "planner-recovery"])
            .help("Choose from played screens only, without simulating alternatives (--player model)"))
        .arg(Arg::new("divergent-input").long("divergent-input").value_name("PATH")
            .value_parser(value_parser!(PathBuf)).requires("live")
            .help("Save unverified inputs separately on live replay divergence (still fails)"))
        .arg(
            Arg::new("prefix-input")
                .long("prefix-input")
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf))
                .help(
                    "Replay a recording before choosing, including its inputs in the new recording",
                ),
        )
        .arg(
            Arg::new("experiment")
                .long("experiment")
                .value_parser(["direct", "rewind", "memory"])
                .conflicts_with_all(["choice", "prefer-new-views", "preview-grid", "preview", "preview-jobs", "reference-controller", "candidate-controller", "single-pad", "rumble"])
                .help("Model-only NES pad instead of previews: direct, visual undo, or undo with discarded-branch memory (hold >= 3)"),
        )
        .arg(
            Arg::new("choice")
                .long("choice")
                .required_unless_present("experiment")
                .action(ArgAction::Append)
                .value_name("ACTION")
                .help("idle or simultaneous inputs such as right+a or p1:lx=-123+p2:b (p1–p4, default p1; lx/ly/rx/ry: -32768..32767; suffix a button with ! for a fresh press or ~ for a one-frame tap; left*2>down taps twice before holding down; repeat for 2–8 choices)"),
        )
        .arg(
            Arg::new("decisions")
                .long("decisions")
                .required_unless_present("until-goal")
                .value_parser(value_parser!(u32).range(1..=i64::from(MAX_DECISIONS)))
                .help("Maximum decisions (1–256)"),
        )
        .arg(
            Arg::new("until-goal")
                .long("until-goal")
                .value_name("STOP_FILE")
                .value_parser(value_parser!(PathBuf))
                .requires("planner-every")
                .conflicts_with("decisions")
                .help("Play until the planner reports success or you create STOP_FILE to save progress; enables planner rewind"),
        )
        .arg(
            Arg::new("hold")
                .long("hold")
                .default_value("3")
                .value_parser(value_parser!(u32).range(1..=60))
                .help("Steps per choice (1–60)"),
        )
        .arg(
            Arg::new("preview-jobs")
                .long("preview-jobs")
                .default_value("1")
                .value_parser(value_parser!(u8).range(1..=8))
                .help(
                    "Maximum parallel power-on preview workers per decision (not model requests)",
                ),
        )
        .arg(
            Arg::new("preview")
                .long("preview")
                .default_value("auto")
                .value_parser(["auto", "replay"])
                .help("Try worker-local checkpoints or always preview from power-on"),
        )
        .arg(
            Arg::new("player")
                .long("player")
                .default_value("novelty")
                .value_parser(["novelty", "first", "model"])
                .help("Explore unseen images, always take choice zero, or use a decision endpoint"),
        )
        .args(endpoint_args())
        .arg(
            Arg::new("planner-every")
                .long("planner-every")
                .value_name("TURNS")
                .value_parser(value_parser!(u32).range(1..=8))
                .conflicts_with("experiment")
                .help("Ask the same llama-swap model via chat for advice and goal review every 1–8 turns; stop on reported success (model only)"),
        )
        .arg(
            Arg::new("player-tip")
                .long("player-tip")
                .value_name("TEXT")
                .requires("planner-every")
                .conflicts_with("experiment")
                .help("Prepend a brief controls tip to planner advice on every move (model only)"),
        )
        .arg(
            Arg::new("preview-after")
                .long("preview-after")
                .value_name("CHOICE")
                .conflicts_with_all(["probe-control", "experiment"])
                .help("Show the model each preview followed by this speculative choice; play only the first turn"),
        )
        .arg(
            Arg::new("probe-control")
                .long("probe-control")
                .value_names(["FIRST", "SECOND"])
                .num_args(2)
                .requires("until-goal")
                .help("Compare two available follow-up controls after each preview to flag possible loss of control"),
        )
        .arg(
            Arg::new("planner-recovery")
                .long("planner-recovery")
                .requires("until-goal")
                .action(ArgAction::SetTrue)
                .help("Diagnose failure first, then compare up to three played before/after pairs in a separate planner call"),
        )
        .arg(
            Arg::new("planner-rewind")
                .long("planner-rewind")
                .requires("planner-every")
                .action(ArgAction::SetTrue)
                .help("Let the planner expire advice early and go back up to ten game seconds; discarded moves still count"),
        )
        .arg(
            Arg::new("preview-grid")
                .long("preview-grid")
                .action(ArgAction::SetTrue)
                .help("Pack small decision views into labeled 2×2 grids without resizing (model only)"),
        )
        .arg(
            Arg::new("prefer-new-views")
                .long("prefer-new-views")
                .action(ArgAction::SetTrue)
                .help("Hint when a preview looks different from the recent filmstrip (model only)"),
        )
        .arg(
            Arg::new("goal")
                .long("goal")
                .required_if_eq("player", "model")
                .help("Brief controls and game objective for the decision model"),
        )
        .arg(
            Arg::new("set-option")
                .long("set-option")
                .action(ArgAction::Append)
                .value_name("KEY=VALUE")
                .help("Override an oracle default in all runs (repeatable)"),
        )
}

fn actions(args: &ArgMatches) -> AppResult<Vec<(&str, Gesture)>> {
    let hold = *args.get_one::<u32>("hold").unwrap();
    let mut actions = Vec::new();
    for name in args.get_many::<String>("choice").unwrap() {
        let input = Gesture::new(name, hold)?;
        if actions.iter().any(|&(_, other)| other == input) {
            return Err(format!("duplicate choice {name}").into());
        }
        actions.push((name.as_str(), input));
    }
    if !(2..=8).contains(&actions.len()) {
        return Err("expected 2–8 distinct --choice arguments".into());
    }
    Ok(actions)
}

struct Route<'a> {
    single_pad: bool,
    layout: retroflux_recording::ControllerLayout,
    firmware: &'a Firmware,
    start: Summary,
    steps: Vec<(Frame, Summary)>,
    deadline: Instant,
}

impl Route<'_> {
    fn advance(&self, core: &mut Peer, frame: usize, input: Frame) -> AppResult<Summary> {
        if Instant::now() >= self.deadline {
            return Err(TIME_BUDGET.into());
        }
        core.step(input)?;
        core.receive(frame as u64)
    }

    fn extend_from_recording(
        &mut self,
        live: &mut Peer,
        mut prefix: Replay,
        recording: &mut Recording,
        seen: &mut HashSet<[u8; 32]>,
    ) -> AppResult<()> {
        prefix.check_layout(self.single_pad, &self.layout)?;
        prefix.check_content(self.start.content.unwrap())?;
        for frame in 1..=prefix.frames() {
            let input = Frame(prefix.read_frame()?);
            let actual = self.advance(live, frame as usize, input)?;
            if actual.shutdown {
                return Err(format!("core shut down during prefix at frame {frame}").into());
            }
            recording.push(input)?;
            seen.insert(actual.hashes[0]);
            self.steps.push((input, actual));
        }
        eprintln!(
            "Replayed {} prefix frames before decisions",
            prefix.frames()
        );
        Ok(())
    }

    // Verify every prefix, not just the point where the next decision starts.
    fn replay(&self, args: &ArgMatches, mut recording: Option<Replay>) -> AppResult<Peer> {
        let label = if recording.is_some() {
            "replay"
        } else {
            "preview"
        };
        let mut core = Peer::oracle(args, label, self.firmware, &self.layout.reference)?;
        check(label, 0, &self.start, &core.receive(0)?)?;
        for (i, &(input, ref expected)) in self.steps.iter().enumerate() {
            if let Some(file) = &mut recording
                && Frame(file.read_frame()?) != input
            {
                return Err(format!("recorded input differs at frame {}", i + 1).into());
            }
            let actual = self.advance(&mut core, i + 1, input)?;
            check(label, i + 1, expected, &actual)?;
        }
        Ok(core)
    }

    fn open_recording(&self, path: &Path) -> AppResult<Replay> {
        let recording = Replay::open(path)?;
        recording.check_layout(self.single_pad, &self.layout)?;
        recording.check_content(self.start.content.unwrap())?;
        if recording.frames() != self.steps.len() as u64 {
            return Err("recording length differs from route".into());
        }
        Ok(recording)
    }

    fn verify(
        &self,
        args: &ArgMatches,
        path: &Path,
        capture: &mut Option<Journal>,
    ) -> AppResult<()> {
        let result = self
            .open_recording(path)
            .and_then(|file| self.replay(args, Some(file)))
            .and_then(Peer::close);
        if let Some(log) = capture {
            let verdict = match &result {
                Ok(()) => "matched",
                Err(error) if error.is::<Divergence>() => "diverged",
                Err(_) => "failed",
            };
            log.event(
                "replay",
                json!({"verdict":verdict,"frames":self.steps.len()}),
            )?;
        }
        result
    }

    // A diagnostic recording must match the inputs, not the divergent observations.
    fn retain_divergent(&self, mut output: Recording) -> AppResult<()> {
        for &(input, _) in &self.steps {
            output.push(input)?;
        }
        output.publish(self.steps.len(), |path| {
            let mut replay = self.open_recording(path)?;
            for &(input, _) in &self.steps {
                if Frame(replay.read_frame()?) != input {
                    return Err("diagnostic input differs from route".into());
                }
            }
            Ok(())
        })
    }
}

#[derive(Debug)]
struct Divergence(String);

impl std::fmt::Display for Divergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Divergence {}

fn check(label: &str, frame: usize, expected: &Summary, actual: &Summary) -> AppResult<()> {
    if actual != expected {
        let mut differences = Vec::new();
        for (changed, name) in [
            (expected.content != actual.content, "content"),
            (expected.invalid != actual.invalid, "invalid observation"),
            (expected.shutdown != actual.shutdown, "shutdown"),
            (
                expected.unavailable != actual.unavailable,
                "channel availability",
            ),
            (
                expected.hashes.len() != actual.hashes.len(),
                "channel count",
            ),
        ] {
            if changed {
                differences.push(name);
            }
        }
        // Peer::oracle sends these in order, with rumble optional.
        for (i, name) in ["video", "audio", "AV metadata", "rumble"]
            .iter()
            .enumerate()
        {
            if expected.hashes.get(i) != actual.hashes.get(i) {
                differences.push(name);
            }
        }
        let channels = differences.join(", ");
        return Err(Divergence(format!(
            "{label} diverged at frame {frame} ({channels}); refusing unstable route"
        ))
        .into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Horizon<'a> {
    live: bool,
    hold: u32,
    probes: Option<[Gesture; 2]>,
    after: Option<(&'a str, Gesture)>,
}

impl<'a> Horizon<'a> {
    fn new(args: &ArgMatches, actions: &[(&'a str, Gesture)], hold: u32) -> AppResult<Self> {
        let Some(mut names) = args.get_many::<String>("probe-control") else {
            let after = args
                .get_one::<String>("preview-after")
                .map(|name| {
                    if args.get_one::<String>("player").map(String::as_str) != Some("model") {
                        return Err("--preview-after requires --player model");
                    }
                    actions
                        .iter()
                        .find(|(label, _)| label == name)
                        .copied()
                        .ok_or("--preview-after requires an available choice")
                })
                .transpose()?;
            return Ok(Self {
                live: args.get_flag("live"),
                hold,
                probes: None,
                after,
            });
        };
        let mut lookup = || {
            let name = names.next().unwrap();
            actions
                .iter()
                .find(|(label, _)| label == name)
                .map(|(_, input)| *input)
                .ok_or("--probe-control requires two available choices")
        };
        let probes = [lookup()?, lookup()?];
        if probes[0] == probes[1] {
            return Err("--probe-control requires two different choices".into());
        }
        Ok(Self {
            live: false,
            hold,
            probes: Some(probes),
            after: None,
        })
    }

    fn look_ahead(
        self,
        route: &Route,
        worker: &mut Peer,
        input: Gesture,
        player: &Player,
        choice: &mut Choice<'a>,
    ) -> AppResult<bool> {
        if let Some((name, follow)) = self.after {
            if self.probe(route, worker, input, follow)?.is_none() {
                choice.after = Some(player::FollowUp::Shutdown(name));
                return Ok(false);
            }
            choice.after = Some(player::FollowUp::Preview(name, player.screen(worker)?));
        }
        Ok(true)
    }

    // Only speculative workers run the second hold. Compare late video,
    // not transient button effects, audio or internal emulator state.
    fn probe(
        self,
        route: &Route,
        peer: &mut Peer,
        gesture: Gesture,
        follow: Gesture,
    ) -> AppResult<Option<Vec<[u8; 32]>>> {
        let previous = route.steps.last().map_or(Frame::default(), |step| step.0);
        let end = gesture.frames(previous, self.hold).last().unwrap();
        let mut views = Vec::new();
        for (i, input) in follow.frames(end, self.hold).enumerate() {
            let step =
                route.advance(peer, route.steps.len() + self.hold as usize + i + 1, input)?;
            if step.shutdown {
                return Ok(None);
            }
            if i >= self.hold as usize / 2 {
                views.push(step.hashes[0]);
            }
        }
        Ok(Some(views))
    }
}

fn preview(
    route: &Route,
    branch: &mut Peer,
    gesture: Gesture,
    hold: u32,
    player: &Player,
) -> AppResult<(Vec<Summary>, Screen)> {
    let mut steps = Vec::new();
    let previous = route.steps.last().map_or(Frame::default(), |step| step.0);
    for input in gesture.frames(previous, hold) {
        let result = route.advance(branch, route.steps.len() + steps.len() + 1, input)?;
        let shutdown = result.shutdown;
        steps.push(result);
        if shutdown {
            break;
        }
    }
    Ok((steps, player.screen(branch)?))
}

fn replay_choices<'a>(
    route: &Route,
    args: &ArgMatches,
    actions: &[(&'a str, Gesture)],
    horizon: Horizon<'a>,
    player: &Player,
    seen: &HashSet<[u8; 32]>,
) -> AppResult<Vec<Choice<'a>>> {
    let hold = horizon.hold;
    let jobs = usize::from(*args.get_one::<u8>("preview-jobs").unwrap());
    let simulate = |(buttons, input)| -> AppResult<Choice<'a>> {
        let mut worker = route.replay(args, None)?;
        let (steps, picture) = preview(route, &mut worker, input, hold, player)?;
        let mut choice = Choice::observe(buttons, steps, seen, picture);
        if !choice.shutdown {
            // A terminal speculative follow-up has no picture to offer.
            horizon.look_ahead(route, &mut worker, input, player, &mut choice)?;
        }
        if let Some([a, b]) = horizon.probes
            && !choice.shutdown
        {
            let first = horizon.probe(route, &mut worker, input, a)?;
            worker.close()?;
            worker = route.replay(args, None)?;
            let (repeat, _) = preview(route, &mut worker, input, hold, player)?;
            for (i, (expected, actual)) in choice.steps.iter().zip(&repeat).enumerate() {
                check("control probe", route.steps.len() + i + 1, expected, actual)?;
            }
            let second = horizon.probe(route, &mut worker, input, b)?;
            choice.responsive = first.zip(second).map(|(x, y)| x != y);
        }
        worker.close()?;
        Ok(choice)
    };
    if jobs == 1 {
        return actions.iter().copied().map(simulate).collect();
    }
    // Only simulate in parallel. Keep the model's labels and tie breaks in
    // declaration order, and join every worker before committing an input.
    let mut choices = Vec::with_capacity(actions.len());
    for batch in actions.chunks(jobs) {
        std::thread::scope(|scope| -> AppResult<()> {
            let mut workers = Vec::new();
            for &action in batch {
                workers.push(std::thread::Builder::new().spawn_scoped(scope, move || {
                    simulate(action).map_err(|err| err.to_string())
                })?);
            }
            for worker in workers {
                choices.push(worker.join().map_err(|_| "preview worker panicked")??);
            }
            Ok(())
        })?;
    }
    Ok(choices)
}

struct Checkpoints {
    branch: Peer,
    // Some cores omit audio resampler history from otherwise useful states.
    // Keep one uninterrupted oracle for exact selected-step checks.
    witness: Peer,
}

impl Checkpoints {
    fn new(route: &Route, args: &ArgMatches) -> AppResult<Self> {
        Ok(Self {
            branch: route.replay(args, None)?,
            witness: route.replay(args, None)?,
        })
    }

    fn choices<'a>(
        &mut self,
        route: &Route,
        actions: &[(&'a str, Gesture)],
        horizon: Horizon<'a>,
        player: &Player,
        seen: &HashSet<[u8; 32]>,
    ) -> AppResult<Option<Vec<Choice<'a>>>> {
        let hold = horizon.hold;
        if !self.branch.checkpoint()? {
            return Ok(None);
        }
        let mut choices = Vec::new();
        for &(buttons, input) in actions {
            let (steps, picture) = preview(route, &mut self.branch, input, hold, player)?;
            // Shutdown is terminal for this worker. Never mix restored and
            // replay-only outcomes if any branch can't be rewound.
            let mut choice = Choice::observe(buttons, steps, seen, picture);
            if choice.shutdown
                || !horizon.look_ahead(route, &mut self.branch, input, player, &mut choice)?
            {
                return Ok(None);
            }
            if let Some([a, b]) = horizon.probes {
                let Some(first) = horizon.probe(route, &mut self.branch, input, a)? else {
                    return Ok(None);
                };
                if !self.branch.restore()? {
                    return Ok(None);
                }
                let (repeat, _) = preview(route, &mut self.branch, input, hold, player)?;
                if repeat.last().unwrap().shutdown
                    || repeat.last().unwrap().hashes[0] != choice.steps.last().unwrap().hashes[0]
                {
                    return Ok(None);
                }
                let Some(second) = horizon.probe(route, &mut self.branch, input, b)? else {
                    return Ok(None);
                };
                choice.responsive = Some(first != second);
            }
            if !self.branch.restore()? {
                return Ok(None);
            }
            choices.push(choice);
        }
        Ok(Some(choices))
    }

    fn commit_step(
        &mut self,
        route: &Route,
        input: Frame,
        preview: &Summary,
        actual: &Summary,
    ) -> AppResult<()> {
        let frame = route.steps.len() + 1;
        let observed = route.advance(&mut self.witness, frame, input)?;
        check("uninterrupted witness", frame, &observed, actual)?;
        // The branch is back at the decision boundary. Follow the chosen
        // input so the next checkpoint costs one hold, not the whole route.
        let resumed = route.advance(&mut self.branch, frame, input)?;
        for (stage, result) in [("selected preview", preview), ("resumed branch", &resumed)] {
            // Oracle channels are video, audio, AV, optional rumble. Only speculative audio
            // may differ; the witness and final replay include it.
            let channel = if result.shutdown != actual.shutdown {
                "shutdown"
            } else if result.unavailable != actual.unavailable {
                "channel availability"
            } else if result.hashes[0] != actual.hashes[0] {
                "video"
            } else if result.hashes[2] != actual.hashes[2] {
                "AV metadata"
            } else if result.hashes.get(3) != actual.hashes.get(3) {
                "rumble"
            } else {
                continue;
            };
            return Err(format!(
                "checkpoint preview diverged at frame {frame} ({stage}: {channel}); retry with --preview replay"
            )
            .into());
        }
        Ok(())
    }

    fn close(self) -> AppResult<()> {
        self.branch.close()?;
        self.witness.close()
    }
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<()> {
    let firmware = Firmware::standalone(args)?;
    crate::firmware::print(&firmware.pins);
    run_with_firmware(args, &firmware)
}

pub(super) fn run_with_firmware(args: &ArgMatches, firmware: &Firmware) -> AppResult<()> {
    let mut capture = args
        .get_one::<PathBuf>("capture-decisions")
        .map(|dir| Journal::create(dir, args))
        .transpose()?;
    let result = play(args, firmware, &mut capture);
    if let Some(log) = capture.as_mut() {
        log.finish(&result, args.get_one::<PathBuf>("record-input").unwrap())?;
    }
    result
}

fn play(args: &ArgMatches, firmware: &Firmware, capture: &mut Option<Journal>) -> AppResult<()> {
    let experiment = args.get_one::<String>("experiment");
    let actions = if experiment.is_none() {
        actions(args)?
    } else {
        Vec::new()
    };
    let path = args.get_one::<PathBuf>("record-input").unwrap();
    let hold = *args.get_one::<u32>("hold").unwrap();
    let horizon = Horizon::new(args, &actions, hold)?;
    if horizon.live && args.get_one::<String>("player").unwrap() != "model" {
        return Err("--live requires --player model".into());
    }
    let divergent = args.get_one::<PathBuf>("divergent-input");
    // Resolve aliases through relative paths and symlinked directories before play.
    let destination = |path: &Path| -> AppResult<_> {
        let path = std::path::absolute(path)?;
        if path.is_symlink() {
            return Err(format!("{} already exists", path.display()).into());
        }
        let name = path.file_name().ok_or("expected a recording filename")?;
        Ok((
            path.parent().unwrap().canonicalize()?,
            name.to_ascii_lowercase(),
        ))
    };
    if let Some(other) = divergent
        && destination(other)? == destination(path)?
    {
        return Err("--divergent-input must be distinct from --record-input".into());
    }
    let decisions = args.get_one::<u32>("decisions").copied();
    let stop_file = args.get_one::<PathBuf>("until-goal");
    if let Some(stop) = stop_file
        && (stop.try_exists()? || destination(stop)? == destination(path)?)
    {
        return Err("--until-goal needs a new stop file distinct from --record-input".into());
    }
    let layout = super::controllers::from_args(args)?;
    let player = Player::new(args)?;
    let planner_every = args.get_one::<u32>("planner-every").copied();
    let adaptive = args.get_flag("planner-rewind") || stop_file.is_some();
    let mut planner = planner_every
        .map(|interval| {
            planner::Planner::new(
                &player,
                interval,
                adaptive,
                args.get_flag("planner-recovery"),
                &actions,
                horizon,
            )
        })
        .transpose()?;
    if experiment.is_some() && (!matches!(player, Player::Model { .. }) || hold < 3) {
        return Err("--experiment requires --player model and --hold of at least 3".into());
    }
    let started = Instant::now();
    let prefix = args
        .get_one::<PathBuf>("prefix-input")
        .map(|path| Replay::open(path))
        .transpose()?;
    let prefix_frames = prefix.as_ref().map_or(0, Replay::frames);
    if prefix_frames > MAX_PREFIX_FRAMES && stop_file.is_none() {
        return Err(format!("playtest prefix exceeds {MAX_PREFIX_FRAMES} frames").into());
    }
    let replays_per_turn = match experiment.map(String::as_str) {
        None if horizon.live => 0,
        Some("direct") => 0,
        Some(_) => 1,
        // Rewind can rebuild live, branch and witness on every move.
        None if adaptive => actions.len() + 3,
        None => actions.len(),
    };
    let mut live = Peer::oracle(args, "live", firmware, &layout.reference)?;
    let mut route = Route {
        layout,
        single_pad: args.get_flag("single-pad"),
        firmware,
        start: live.receive(0)?,
        steps: Vec::new(),
        deadline: started
            + session_budget(
                decisions.unwrap_or(1),
                prefix_frames.min(MAX_PREFIX_FRAMES),
                hold,
                replays_per_turn,
                if adaptive { Some(1) } else { planner_every },
            ),
    };
    if let Some(log) = capture {
        log.opening(args, &route, prefix_frames, &player)?;
    }
    if args.get_flag("rumble") && route.start.unavailable != 0 {
        return Err("rumble unavailable on reference at frame 0".into());
    }
    let create = |path: &Path| {
        Recording::create_with_layout(
            path,
            route.start.content.unwrap(),
            route.single_pad,
            &route.layout,
        )
    };
    let mut recording = create(path)?;
    let diagnostic = divergent.map(|other| create(other)).transpose()?;
    let mut seen = HashSet::new();
    if let Some(prefix) = prefix {
        route.extend_from_recording(&mut live, prefix, &mut recording, &mut seen)?;
    }
    let prefix_len = route.steps.len();
    if let Some(mode) = experiment {
        direct::play(args, mode, &player, &mut route, live, capture)?;
        // Prefix inputs are already recorded. Append only the surviving branch.
        for (input, _) in &route.steps[prefix_len..] {
            recording.push(*input)?;
        }
        let steps = route.steps.len();
        recording.publish(steps, |path| route.verify(args, path, capture))?;
        eprintln!(
            "Verified {steps} frames from power-on in {:.2}s",
            started.elapsed().as_secs_f64()
        );
        return Ok(());
    }
    let opening = player.screen(&mut live)?;
    if let Some(coach) = &mut planner {
        coach.start(
            route.steps.len(),
            live.game_seconds()?,
            &opening,
            capture,
            route.deadline,
        )?;
    }
    let mut filmstrip = Filmstrip::new(opening);
    let mut counts = vec![0; actions.len()];
    let mut checkpoints = if !horizon.live && args.get_one::<String>("preview").unwrap() == "auto" {
        Some(Checkpoints::new(&route, args)?)
    } else {
        None
    };
    let mut retry: Option<Vec<String>> = None;
    let mut discarded = 0;
    for decision in 1u64.. {
        if let Some(stop) = stop_file {
            // Continuous play has a watchdog per move, not a deadline for winning.
            route.deadline = Instant::now() + Duration::from_secs(600);
            if stop.try_exists()? {
                if let Some(log) = capture {
                    log.stop = "stop_file";
                }
                eprintln!("Stop requested; saving progress without a goal verdict");
                break;
            }
            if route.steps.len() as u64 + u64::from(hold) > retroflux_recording::MAX_STEPS {
                if let Some(log) = capture {
                    log.stop = "capacity";
                }
                eprintln!("Recording capacity reached without a goal verdict");
                break;
            }
        }
        let last = decisions.map(u64::from) == Some(decision);
        // Branch at the exact decision chosen by the planner. Never reduce
        // the player's options to a single forced input.
        let alternatives;
        let actions = if let Some(failed) = retry.take()
            && actions.len() >= 3
        {
            let excluded = &failed[..failed.len().min(actions.len() - 2)];
            alternatives = actions
                .iter()
                .copied()
                .filter(|(name, _)| !excluded.iter().any(|previous| previous == name))
                .collect::<Vec<_>>();
            &alternatives
        } else {
            &actions
        };
        let choices = if horizon.live {
            actions
                .iter()
                .map(|&(buttons, _)| Choice::unplayed(buttons))
                .collect()
        } else if let Some(workers) = &mut checkpoints
            && let Some(choices) = workers.choices(&route, actions, horizon, &player, &seen)?
        {
            if decision == 1 {
                eprintln!("Using checkpoint previews");
            }
            choices
        } else {
            if let Some(workers) = checkpoints.take() {
                workers.close()?;
                eprintln!("Checkpoint unavailable or branch ended; using replay previews");
            }
            replay_choices(&route, args, actions, horizon, &player, &seen)?
        };
        let previous = route.steps.last().map(|step| step.0);
        let held =
            previous.and_then(|last| actions.iter().position(|(_, action)| action.held(last)));
        let mut turn = Decision {
            live: horizon.live,
            held,
            hold,
            filmstrip: &filmstrip,
            choices,
        };
        let advice = planner.as_ref().map(planner::Planner::advice);
        if let Some(log) = capture {
            log.decision(
                &turn,
                actions,
                previous.unwrap_or_default(),
                route.steps.len(),
                advice.as_deref(),
                &counts,
            )?;
        }
        let selected = player.choose(&turn, &counts, advice.as_deref(), route.deadline, capture)?;
        if let Some(log) = capture {
            log.event(
                "selected",
                json!({"key":player::key(selected),"action":actions[selected].0}),
            )?;
        }
        if let Some(coach) = &mut planner {
            coach.mark_fork(&turn, selected);
        }
        let (buttons, gesture) = actions[selected];
        let mut outcome = turn.choices.swap_remove(selected);
        let before = route.steps.len();
        let inputs = gesture.frames(previous.unwrap_or_default(), hold);
        for (i, input) in inputs.enumerate() {
            let frame = route.steps.len() + 1;
            let actual = route.advance(&mut live, frame, input)?;
            if !horizon.live {
                let expected = &outcome.steps[i];
                if let Some(workers) = &mut checkpoints {
                    workers.commit_step(&route, input, expected, &actual)?;
                } else {
                    check("selected preview", frame, expected, &actual)?;
                }
            }
            outcome.shutdown = actual.shutdown;
            seen.insert(actual.hashes[0]);
            route.steps.push((input, actual));
            if outcome.shutdown {
                break;
            }
        }
        if horizon.live {
            outcome.screen = player.screen(&mut live)?;
        }
        if let Some(log) = capture {
            log.played(&route, before, buttons, &outcome.screen)?;
            if outcome.shutdown {
                log.stop = "shutdown";
            }
        }
        let played = route.steps.len() - before;
        counts[selected] += 1;
        eprintln!(
            "Decision {decision}: {buttons} × {} → frame {}",
            played,
            route.steps.len()
        );
        if let Some(coach) = &mut planner {
            match coach.observe(
                (route.steps.len(), live.game_seconds()?),
                buttons,
                capture,
                &outcome.screen,
                outcome.shutdown || last,
                route.deadline,
            )? {
                planner::Directive::Continue => {}
                planner::Directive::BreakWait => {
                    eprintln!("Planner: break wait at frame {}", route.steps.len());
                    retry = Some(vec!["idle".into()]);
                }
                planner::Directive::Achieved => {
                    if let Some(log) = capture {
                        log.stop = "goal_claim";
                    }
                    break;
                }
                planner::Directive::Rewind {
                    frame,
                    seconds,
                    failed,
                } => {
                    let removed = (route.steps.len() - frame) / hold as usize;
                    discarded += removed;
                    eprintln!(
                        "Planner rewind: discard {removed} moves → frame {frame} (total discarded: {discarded})"
                    );
                    live.close()?;
                    route.steps.truncate(frame);
                    if let Some(workers) = checkpoints.take() {
                        workers.close()?;
                        checkpoints = Some(Checkpoints::new(&route, args)?);
                    }
                    live = route.replay(args, None)?;
                    if live.game_seconds()? != seconds {
                        return Err("game time diverged on planner rewind".into());
                    }
                    if let Some(log) = capture {
                        log.rewind(frame)?;
                    }
                    filmstrip = Filmstrip::new(player.screen(&mut live)?);
                    seen = route.steps.iter().map(|(_, step)| step.hashes[0]).collect();
                    retry = Some(failed);
                    continue;
                }
            }
        }
        if outcome.shutdown {
            eprintln!("Core requested shutdown");
            break;
        }
        if last {
            break;
        }
        if capture.is_some() || matches!(player, Player::Model { .. }) {
            filmstrip.advance(buttons, played, outcome.screen);
        }
    }
    if let Some(workers) = checkpoints {
        workers.close()?;
    }
    live.close()?;
    if stop_file.is_some() {
        route.deadline = Instant::now() + Duration::from_secs(600);
    }
    // Prefix frames have already been written; discarded branches never enter the recording.
    for (input, _) in &route.steps[prefix_len..] {
        recording.push(*input)?;
    }
    seen.remove(blake3::hash(&[]).as_bytes());
    let steps = route.steps.len();
    if let Err(err) = recording.publish(steps, |path| route.verify(args, path, capture)) {
        // Never redirect the verified recording. Only an observation mismatch
        // permits writing a separate, explicitly unverified diagnostic route.
        if err.is::<Divergence>()
            && let Some(output) = diagnostic
        {
            let destination = output.path().to_owned();
            route
                .retain_divergent(output)
                .map_err(|failure| format!("{err}; failed to save divergent input: {failure}"))?;
            if let Some(log) = capture {
                log.event(
                    "diagnostic",
                    json!({"unverified_blake3": super::suite::digest(&destination)?}),
                )?;
            }
            return Err(format!("{err}; saved UNVERIFIED input: {}", destination.display()).into());
        }
        return Err(err);
    }
    eprintln!(
        "Verified {steps} frames from power-on (video,audio,av,shutdown); {} distinct video observations in {:.2}s: {}",
        seen.len(),
        started.elapsed().as_secs_f64(),
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_longer_sessions_get_more_wall_time() {
        for (turns, prefix, seconds) in [
            (1, 0, 600),
            (128, 10_000, 600),
            (192, 0, 900),
            (1, 15_360, 921),
            (256, 0, 1200),
            (256, 15_360, 1995),
        ] {
            assert_eq!(
                session_budget(turns, prefix, 60, 8, None),
                Duration::from_secs(seconds)
            );
        }
    }

    #[test]
    fn planner_budget_counts_opening_and_partial_final_review() {
        for (turns, interval, calls) in [(9, 4, 4), (16, 8, 3), (256, 1, 257)] {
            let budget = |every| session_budget(turns, 0, 30, 4, every);
            assert_eq!(
                budget(Some(interval)) - budget(None),
                Duration::from_secs(5 * calls)
            );
        }
    }

    #[test]
    fn repeated_previews_of_a_long_prefix_get_extra_time() {
        assert_eq!(
            session_budget(160, 15_000, 60, 2, None),
            Duration::from_secs(900)
        );
        let budget = session_budget(160, 15_000, 60, 8, None);
        assert!(budget > Duration::from_secs(900));
        assert!(budget <= Duration::from_secs(1200));
        // Rewind can rebuild the route once per turn, not once per choice.
        assert_eq!(session_budget(160, 15_000, 60, 1, None), budget);
    }

    #[test]
    fn unstable_preview_names_only_the_diverging_channels() {
        let observed = || Summary {
            content: None,
            invalid: None,
            shutdown: false,
            unavailable: 0,
            hashes: vec![[0; 32]; 4],
        };
        let mut actual = observed();
        actual.hashes[0][0] = 1;
        actual.hashes[2][0] = 2;
        let error = check("preview", 4604, &observed(), &actual).unwrap_err();
        assert_eq!(
            error.to_string(),
            "preview diverged at frame 4604 (video, AV metadata); refusing unstable route"
        );

        let mut actual = observed();
        actual.hashes[3][0] = 1;
        let error = check("replay", 2, &observed(), &actual).unwrap_err();
        assert_eq!(
            error.to_string(),
            "replay diverged at frame 2 (rumble); refusing unstable route"
        );

        actual.hashes.pop();
        actual.hashes[1][0] = 1;
        actual.content = Some([1; 32]);
        actual.invalid = Some((0, "invalid".into()));
        actual.shutdown = true;
        actual.unavailable = 1;
        let error = check("preview", 0, &observed(), &actual).unwrap_err();
        assert_eq!(
            error.to_string(),
            "preview diverged at frame 0 (content, invalid observation, shutdown, channel availability, channel count, audio, rumble); refusing unstable route"
        );
    }
}
