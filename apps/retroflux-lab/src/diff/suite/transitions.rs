//! Fixed lifecycle diagnostics. No transition changes the frozen route or the
//! next probe: every experiment starts with new workers and empty directories.
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use super::super::{
    Channel, Frame, Peer, channels, memory_error,
    peer::{SaveCheck, Summary},
};
use super::evaluate::{Core, fingerprint};
use super::{AppResult, Batch, Case, Pin, Replay, Row};

const WINDOW: u64 = 60;

enum StateProbe {
    StateOnly,
    SaveOwnership,
    FullContext,
}

#[derive(Serialize)]
pub(super) struct Probe {
    name: &'static str,
    status: &'static str,
    detail: String,
    timings_ns: BTreeMap<&'static str, u64>,
    bytes: Option<u64>,
}

impl Probe {
    fn check(name: &'static str, run: impl FnOnce(&mut Self) -> AppResult<()>) -> Self {
        let mut probe = Self {
            name,
            status: "pass",
            detail: String::new(),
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
        }
        probe
    }

    pub fn print(&self) {
        print!(
            "  {} {}: {}",
            self.status.to_uppercase(),
            self.name,
            self.detail
        );
        if let Some(size) = self.bytes {
            print!("; {size} bytes");
        }
        for (op, ns) in &self.timings_ns {
            print!("; {op} {ns} ns");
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
            channels[index].name()
        } else {
            return Ok(true);
        };
        self.status = "fail";
        self.detail = format!("{phase}: {channel} differs at frame {frame}");
        Ok(false)
    }
}

struct Route<'a> {
    movie: PathBuf,
    content: Option<PathBuf>,
    expected: &'a Pin,
    candidate: &'a Core<'a>,
    channels: Vec<Channel>,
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
        let movie = Replay::open(&self.movie)?;
        if movie.frames != self.expected.frames
            || blake3::Hash::from(movie.checksum).to_string() != self.expected.movie_checksum
        {
            return Err("movie differs from frozen recording".into());
        }
        Ok(movie)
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
            true,
        )?;
        let initial = peer.receive(0)?;
        if blake3::Hash::from(initial.content.ok_or("missing content identity")?).to_string()
            != self.expected.content
        {
            return Err("content differs from frozen recording".into());
        }
        Ok((peer, initial))
    }

    // A reset isn't necessarily a cold boot. Compare the two live cores only
    // after demonstrating a matching lead-in on the original movie.
    fn reset(&self, reference: &Core<'_>, probe: &mut Probe) -> AppResult<()> {
        let mut movie = self.open()?;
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
                let input = Frame(movie.read_frame()?);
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

    fn state(&self, probe: &mut Probe, check: StateProbe) -> AppResult<()> {
        let mut movie = self.open()?;
        let at = self.live_frames() / 2;
        if at == 0 {
            probe.skip("need at least two live frames");
            return Ok(());
        }
        let channels = [Channel::Video, Channel::Audio, Channel::Av];
        let (mut peer, _) = self.start(self.candidate, "candidate", &channels)?;
        advance(&mut movie, &mut peer, at)?;
        let Some((ns, size)) = peer.measured_checkpoint(!matches!(check, StateProbe::StateOnly))?
        else {
            probe.skip("state capture unsupported");
            return peer.close();
        };
        probe.timings_ns.insert("capture", ns);
        probe.bytes = Some(size);
        let mut segment = Vec::new();
        for frame in at + 1..=self.live_frames().min(at + WINDOW) {
            let input = Frame(movie.read_frame()?);
            let before = step(&mut peer, frame, input)?;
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
                    probe.detail = "state-only restore changed save RAM or RTC".into();
                }
            }
            return Ok(());
        }
        probe.timings_ns.insert("restore", peer.measured_restore()?);
        probe.detail = format!("replayed {} steps from frame {at}", segment.len());
        for (frame, input, before) in segment {
            let after = step(&mut peer, frame, input)?;
            if !probe.compare("after restore", frame, &channels, &before, &after)? {
                break;
            }
        }
        peer.close()
    }

    fn battery(&self, probe: &mut Probe) -> AppResult<()> {
        let mut movie = self.open()?;
        let (mut writer, _) = self.start(self.candidate, "candidate", &[Channel::Av])?;
        let (_, initial) = writer.battery(None)?;
        if initial.is_empty() {
            probe.skip("no save RAM");
            return writer.close();
        }
        let frames = movie.frames;
        advance(&mut movie, &mut writer, frames)?;
        let (ns, bytes) = writer.battery(None)?;
        writer.close()?;
        if initial.len() != bytes.len() {
            return Err("save RAM size changed during replay".into());
        }
        if initial == bytes {
            probe.skip("movie left save RAM unchanged");
            return Ok(());
        }
        probe.bytes = Some(bytes.len() as u64);
        probe.timings_ns.insert("capture", ns);
        let (mut reader, _) = self.start(self.candidate, "candidate", &[Channel::Av])?;
        let (ns, restored) = reader.battery(Some(&bytes))?;
        reader.close()?;
        probe.timings_ns.insert("restore", ns);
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

fn advance(movie: &mut Replay, peer: &mut Peer, frames: u64) -> AppResult<()> {
    for frame in 1..=frames {
        if step(peer, frame, Frame(movie.read_frame()?))?.shutdown && frame < movie.frames {
            return Err(format!("shutdown at frame {frame}").into());
        }
    }
    Ok(())
}

pub(super) fn run(batch: &Batch<'_>, case: &Case, row: &mut Row<'_>) -> AppResult<()> {
    let route = Route {
        movie: batch.root.join(&case.movie),
        content: case.content.as_ref().map(|path| batch.root.join(path)),
        expected: &batch.expected[&case.id],
        candidate: batch.candidate.as_ref().unwrap(),
        channels: channels(&case.compare)?,
    };
    let host_owned = batch.args.get_flag("host-owned-saves");
    row.transitions = vec![
        Probe::check("reset", |p| route.reset(&batch.reference, p)),
        if host_owned {
            Probe::check("save-ownership", |p| {
                route.state(p, StateProbe::SaveOwnership)
            })
        } else {
            Probe::check("state", |p| route.state(p, StateProbe::StateOnly))
        },
        Probe::check("battery", |p| route.battery(p)),
    ];
    if host_owned || batch.args.get_flag("full-context") {
        row.transitions.push(Probe::check("full-context", |p| {
            route.state(p, StateProbe::FullContext)
        }));
    }
    for status in ["blocked", "fail"] {
        if row.transitions.iter().any(|p| p.status == status) {
            row.status = status;
            break;
        }
    }
    Ok(())
}
