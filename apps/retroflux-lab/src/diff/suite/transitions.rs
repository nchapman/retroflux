//! Lifecycle diagnostics. No transition changes the frozen route or the
//! next probe: every experiment starts with new workers and empty directories.
mod windows;

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::ArgMatches;
use serde::Serialize;
use windows::Window;

use super::super::{
    Channel, Frame, Peer, channels, memory_error,
    peer::{SaveCheck, Summary, WorkerSettings},
};
use super::evaluate::{Core, fingerprint};
use super::{AppResult, Batch, Case, Pin, Replay, Row};

const WINDOW: u64 = 60;

#[derive(Clone, Copy)]
enum StateProbe {
    StateOnly,
    SaveOwnership,
    FullContext,
}

#[derive(Serialize)]
pub(super) struct Probe {
    pub(super) name: &'static str,
    pub(super) status: &'static str,
    pub(super) exercised: bool,
    pub(super) detail: String,
    pub(super) checkpoint: Option<u64>,
    window_end: Option<u64>,
    first_mismatch: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    difference: Option<super::Difference>,
    timings_ns: BTreeMap<&'static str, u64>,
    bytes: Option<u64>,
}

impl Probe {
    fn check(name: &'static str, run: impl FnOnce(&mut Self) -> AppResult<()>) -> Self {
        let mut probe = Self {
            name,
            status: "pass",
            exercised: false,
            detail: String::new(),
            checkpoint: None,
            window_end: None,
            first_mismatch: None,
            difference: None,
            timings_ns: BTreeMap::new(),
            bytes: None,
        };
        if let Err(error) = run(&mut probe) {
            if probe.status == "fail" {
                probe.detail.push_str(&format!("; teardown: {error}"));
            } else {
                probe.detail = error.to_string();
            }
            probe.status = "blocked";
            probe.exercised = false;
        }
        probe
    }

    pub fn print(&self, verbose: bool) {
        print!("  {} {}", self.status.to_uppercase(), self.name);
        if let Some(at) = self.checkpoint {
            print!(" checkpoint {at}");
            if let Some(end) = self.window_end {
                if end == at + 1 {
                    print!(" (frame {end})");
                } else {
                    print!(" (frames {}–{end})", at + 1);
                }
            }
        }
        if verbose || self.status != "pass" || self.checkpoint.is_none() {
            print!(": {}", self.detail);
        }
        if verbose && (self.bytes.is_some() || !self.timings_ns.is_empty()) {
            print!("\n    ");
            if let Some(size) = self.bytes {
                let unit = if size == 1 { "byte" } else { "bytes" };
                print!("{size} {unit}");
            }
            for (op, ns) in &self.timings_ns {
                print!("  {op} {ns} ns");
            }
        }
        println!();
    }

    fn skip(&mut self, reason: &str) {
        self.status = "skip";
        self.detail = reason.into();
    }

    fn compare(
        &mut self,
        phase: &str,
        frame: u64,
        channels: &[Channel],
        left: &Summary,
        right: &Summary,
    ) -> AppResult<bool> {
        if let Some(error) = memory_error(channels, left, right, frame) {
            return Err(error.into());
        }
        if left.shutdown && right.shutdown {
            return Err(format!("{phase}: shutdown at frame {frame}").into());
        }
        let channel = if left.shutdown != right.shutdown {
            "shutdown"
        } else if let Some(index) = left
            .hashes
            .iter()
            .zip(&right.hashes)
            .position(|(a, b)| a != b)
        {
            if channels[index] == Channel::Rumble {
                self.difference = Some(super::super::capture::difference(
                    Channel::Rumble,
                    &left.hashes[index],
                    &right.hashes[index],
                ));
            }
            channels[index].name()
        } else {
            return Ok(true);
        };
        self.status = "fail";
        self.first_mismatch = Some(frame);
        self.detail = format!("{phase}: {channel} differs at frame {frame}");
        if let Some(diff) = &self.difference {
            self.detail.push_str(&format!(": {}", diff.detail));
        }
        Ok(false)
    }
}

struct Route<'a> {
    single_pad: bool,
    layout: retroflux_recording::ControllerLayout,
    verbose_core_logs: Option<bool>,
    recording: PathBuf,
    content: Option<PathBuf>,
    expected: &'a Pin,
    candidate: &'a Core<'a>,
    channels: Vec<Channel>,
    memory: &'a [Channel],
}

impl Route<'_> {
    // A clean terminal step still permits a final RAM read, but neither
    // reset nor state restoration is valid on an ended session.
    fn live_frames(&self) -> u64 {
        self.expected
            .frames
            .saturating_sub(u64::from(self.expected.shutdown))
    }

    fn open(&self) -> AppResult<Replay> {
        let recording = Replay::open(&self.recording)?;
        recording.check_layout(self.single_pad, &self.layout)?;
        if recording.frames() != self.expected.frames
            || blake3::Hash::from(recording.checksum()).to_string()
                != self.expected.recording_checksum
        {
            return Err("recording differs from frozen lock".into());
        }
        Ok(recording)
    }

    fn start(
        &self,
        core: &Core<'_>,
        side: &'static str,
        channels: &[Channel],
    ) -> AppResult<(Peer, Summary)> {
        let mut peer = Peer::launch(
            side,
            core.path,
            core.options.iter(),
            self.content.as_ref(),
            channels,
            WorkerSettings {
                private: false,
                audio_probe: false,
                recording: true,
                single_pad: self.single_pad,
                devices: if side == "reference" {
                    &self.layout.reference
                } else {
                    &self.layout.candidate
                },
                verbose_core_logs: self.verbose_core_logs,
            },
            core.firmware,
        )?;
        let initial = peer.receive(0)?;
        if let Some(i) = channels.iter().position(|c| *c == Channel::Rumble)
            && initial.unavailable & (1 << i) != 0
        {
            peer.close()?;
            return Err(format!("rumble unavailable on {side} at frame 0").into());
        }
        if blake3::Hash::from(initial.content.ok_or("missing content identity")?).to_string()
            != self.expected.content
        {
            return Err("content differs from frozen recording".into());
        }
        Ok((peer, initial))
    }

    // A reset isn't necessarily a cold boot. Compare the two live cores only
    // after demonstrating a matching lead-in on the original recording.
    fn reset(&self, reference: &Core<'_>, probe: &mut Probe) -> AppResult<()> {
        let mut recording = self.open()?;
        let count = WINDOW.min(self.live_frames());
        let channels = &self.channels;
        let (mut a, mut left) = self.start(reference, "reference", channels)?;
        let (mut b, mut right) = self.start(self.candidate, "candidate", channels)?;
        if a.options()? != self.expected.options {
            return Err("reference options changed".into());
        }
        let mut inputs = Vec::new();
        for frame in 0..=count {
            if frame > 0 {
                let input = Frame(recording.read_frame()?);
                inputs.push(input);
                left = step(&mut a, frame, input)?;
                right = step(&mut b, frame, input)?;
            }
            if self.expected.observations.get(frame as usize) != Some(&fingerprint(&left)) {
                return Err(
                    format!("reference diverged from frozen baseline at frame {frame}").into(),
                );
            }
            if !probe.compare("before reset", frame, channels, &left, &right)? {
                break;
            }
        }
        if probe.status == "pass" && count == 0 {
            probe.skip("no steps before shutdown");
        }
        if probe.status == "pass" {
            a.reset()?;
            probe.timings_ns.insert("reset", b.reset()?);
            probe.exercised = true;
            probe.detail = format!("matched {count} steps after reset at frame {count}");
            for (frame, input) in (1..).zip(inputs) {
                let left = step(&mut a, frame, input)?;
                let right = step(&mut b, frame, input)?;
                if !probe.compare("after reset", frame, channels, &left, &right)? {
                    break;
                }
            }
        }
        a.close()?;
        b.close()
    }

    // Probes with their own observation lists still need the frozen host's
    // feedback capability: a core may change behavior when it is advertised.
    fn probe_channels(&self, mut channels: Vec<Channel>) -> Vec<Channel> {
        if self.channels.contains(&Channel::Rumble) {
            channels.push(Channel::Rumble);
        }
        channels
    }

    fn state(&self, probe: &mut Probe, check: StateProbe, window: Window) -> AppResult<()> {
        let Window { at, end } = window;
        probe.checkpoint = Some(at);
        if at >= end {
            return Err(format!("checkpoint {at} must precede the last live step ({end})").into());
        }
        probe.window_end = Some(end);
        let mut recording = self.open()?;
        let mut channels = self.probe_channels(vec![Channel::Video, Channel::Audio, Channel::Av]);
        if !matches!(check, StateProbe::SaveOwnership) {
            channels.extend(super::replay_memory::selected(
                self.memory,
                matches!(check, StateProbe::FullContext),
            ));
        }
        let (mut peer, initial) = self.start(self.candidate, "candidate", &channels)?;
        let initial_memory = advance(&mut recording, &mut peer, at, &channels, initial)?;
        let Some((ns, size)) = peer.measured_checkpoint(!matches!(check, StateProbe::StateOnly))?
        else {
            probe.skip("state capture unsupported");
            return peer.close();
        };
        probe.timings_ns.insert("capture", ns);
        probe.bytes = Some(size);
        let mut segment = Vec::new();
        for frame in at + 1..=end {
            let input = Frame(recording.read_frame()?);
            let before = step(&mut peer, frame, input)?;
            super::replay_memory::validate(&before, &channels, frame)?;
            if before.shutdown {
                return Err(format!("shutdown before restore at frame {frame}").into());
            }
            segment.push((frame, input, before));
        }
        if matches!(check, StateProbe::SaveOwnership) {
            match peer.check_saves()? {
                SaveCheck::Absent => probe.skip("no save RAM or RTC"),
                SaveCheck::Unchanged => probe.skip("segment left save RAM and RTC unchanged"),
                SaveCheck::Preserved => {
                    probe.detail = "state-only restore preserved current save RAM and RTC".into();
                }
                SaveCheck::Changed => {
                    probe.status = "fail";
                    probe.first_mismatch = Some(end);
                    probe.detail =
                        format!("state-only restore changed save RAM or RTC after frame {end}");
                }
            }
            probe.exercised = probe.status != "skip";
            return Ok(());
        }
        probe.timings_ns.insert("restore", peer.measured_restore()?);
        probe.exercised = true;
        if let Some(error) =
            super::replay_memory::difference(&mut peer, &channels, &initial_memory, at)?
        {
            probe.status = "fail";
            probe.first_mismatch = Some(at);
            probe.detail = error;
            return peer.close();
        }
        probe.detail = format!(
            "replayed {} {} from frame {at}",
            segment.len(),
            if segment.len() == 1 { "step" } else { "steps" }
        );
        for (frame, input, before) in segment {
            let after = step(&mut peer, frame, input)?;
            super::replay_memory::validate(&after, &channels, frame)?;
            if !probe.compare("after restore", frame, &channels, &before, &after)? {
                break;
            }
        }
        peer.close()
    }

    fn battery(&self, probe: &mut Probe) -> AppResult<()> {
        let mut recording = self.open()?;
        let channels = self.probe_channels(vec![Channel::Av]);
        let (mut writer, loaded) = self.start(self.candidate, "candidate", &channels)?;
        let (_, initial) = writer.battery(None)?;
        if initial.is_empty() {
            probe.skip("no save RAM");
            return writer.close();
        }
        let frames = recording.frames();
        advance(&mut recording, &mut writer, frames, &channels, loaded)?;
        let (ns, bytes) = writer.battery(None)?;
        writer.close()?;
        if initial.len() != bytes.len() {
            return Err("save RAM size changed during replay".into());
        }
        if initial == bytes {
            probe.skip("recording left save RAM unchanged");
            return Ok(());
        }
        probe.bytes = Some(bytes.len() as u64);
        probe.timings_ns.insert("capture", ns);
        let (mut reader, _) = self.start(self.candidate, "candidate", &channels)?;
        let (ns, restored) = reader.battery(Some(&bytes))?;
        reader.close()?;
        probe.timings_ns.insert("restore", ns);
        probe.exercised = true;
        if restored != bytes {
            probe.status = "fail";
            probe.detail = "save RAM differs after cold restore".into();
        } else {
            probe.detail = "changed save RAM matched after cold restore".into();
        }
        Ok(())
    }
}

fn step(peer: &mut Peer, frame: u64, input: Frame) -> AppResult<Summary> {
    peer.step(input)?;
    peer.receive(frame)
}

fn advance(
    recording: &mut Replay,
    peer: &mut Peer,
    frames: u64,
    channels: &[Channel],
    mut summary: Summary,
) -> AppResult<Summary> {
    super::replay_memory::validate(&summary, channels, 0)?;
    for frame in 1..=frames {
        summary = step(peer, frame, Frame(recording.read_frame()?))?;
        super::replay_memory::validate(&summary, channels, frame)?;
        if summary.shutdown && frame < recording.frames() {
            return Err(format!("shutdown at frame {frame}").into());
        }
    }
    Ok(summary)
}

pub(super) fn requested(args: &ArgMatches) -> Vec<&'static str> {
    let host_owned = args.get_flag("host-owned-saves");
    let mut names = vec![
        "reset",
        if host_owned {
            "save-ownership"
        } else {
            "state"
        },
        "battery",
    ];
    if host_owned || args.get_flag("full-context") {
        names.push("full-context");
    }
    names
}

pub(super) fn run(batch: &Batch<'_>, case: &Case, row: &mut Row<'_>) -> AppResult<()> {
    let route = Route {
        single_pad: case.single_pad,
        layout: case.layout()?,
        verbose_core_logs: batch.verbose_core_logs,
        recording: batch.root.join(&case.recording),
        content: case.content.as_ref().map(|path| batch.root.join(path)),
        expected: &batch.expected[&case.id],
        candidate: batch.candidate.as_ref().unwrap(),
        channels: channels(&case.compare)?,
        memory: batch.replay_memory.as_slice(),
    };
    let windows = route.windows(batch.args);
    for name in requested(batch.args) {
        let check = match name {
            "reset" => {
                row.transitions
                    .push(Probe::check(name, |p| route.reset(&batch.reference, p)));
                continue;
            }
            "battery" => {
                row.transitions
                    .push(Probe::check(name, |p| route.battery(p)));
                continue;
            }
            "state" => StateProbe::StateOnly,
            "save-ownership" => StateProbe::SaveOwnership,
            "full-context" => StateProbe::FullContext,
            _ => unreachable!(),
        };
        match &windows {
            Err(error) => row
                .transitions
                .push(Probe::check(name, |_| Err(error.to_string().into()))),
            Ok(windows) if windows.is_empty() => row.transitions.push(Probe::check(name, |p| {
                p.skip(if batch.args.get_flag("discover-save-change") {
                    "no discovered checkpoint: no live save RAM or RTC change"
                } else {
                    "need at least two live frames"
                });
                Ok(())
            })),
            Ok(windows) => {
                for &window in windows {
                    row.transitions
                        .push(Probe::check(name, |p| route.state(p, check, window)));
                }
            }
        }
    }
    for status in ["blocked", "fail"] {
        if row.transitions.iter().any(|p| p.status == status) {
            row.status = status;
            break;
        }
    }
    Ok(())
}
