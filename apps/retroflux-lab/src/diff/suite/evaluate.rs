//! Replay one reviewed route. Fingerprint the complete ordered stream, not
//! just the last screen: two builds can diverge and later converge again.
use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use super::super::{
    AppResult, Channel, Difference, Peer, Replay, channels, compare_frames,
    peer::{Summary, WorkerSettings},
};
use super::manifest::{Case, Pin};

pub(crate) struct Core<'a> {
    pub path: &'a Path,
    pub options: &'a [String],
    pub firmware: &'a crate::firmware::Firmware,
}

#[derive(Default, Serialize)]
pub(super) struct Views {
    pub distinct: usize,
    pub unchanged_tail: u64,
}

pub(super) fn fingerprint(summary: &Summary) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(&[u8::from(summary.shutdown)]);
    hash.update(summary.hashes.as_flattened());
    hash.finalize().to_string()
}

struct Observations {
    pin: Pin,
    video: Option<usize>,
    previous: Option<[u8; 32]>,
    last_change: u64,
    empty_hash: [u8; 32],
    seen: HashSet<[u8; 32]>,
}

impl Observations {
    fn new(channels: &[Channel], recording_checksum: String, frames: u64) -> Self {
        Self {
            pin: Pin {
                recording_checksum,
                frames,
                content: String::new(),
                shutdown: false,
                options: Default::default(),
                observations: Vec::new(),
            },
            video: channels.iter().position(|c| *c == Channel::Video),
            previous: None,
            last_change: 0,
            empty_hash: *blake3::hash(&[]).as_bytes(),
            seen: HashSet::new(),
        }
    }

    fn record(&mut self, frame: u64, summary: &Summary, expected: Option<&Pin>) -> AppResult<()> {
        // Check the reference before blaming the candidate, even when the
        // comparison stops at a mismatch well before the end of the recording.
        let digest = fingerprint(summary);
        if let Some(pin) = expected {
            if pin.observations.get(usize::try_from(frame)?) != Some(&digest) {
                return Err(
                    format!("reference diverged from frozen baseline at frame {frame}").into(),
                );
            }
        } else {
            self.pin.observations.push(digest);
        }
        if let Some(index) = self.video {
            let image = summary.hashes[index];
            // No presentation leaves the previous image visible. Count exact
            // observations only: even an animated clock may change a hash.
            if image != self.empty_hash && Some(image) != self.previous {
                self.seen.insert(image);
                self.previous = Some(image);
                self.last_change = frame;
            }
        }
        Ok(())
    }
}

pub(super) struct Outcome {
    pub frame: u64,
    pub differences: Vec<Difference>,
    pub views: Option<Views>,
    pub pin: Pin,
    pub candidate_options: std::collections::BTreeMap<String, String>,
}

pub(crate) fn open_recording(
    path: &Path,
    case: &Case,
    expected: Option<&Pin>,
) -> AppResult<Replay> {
    let recording = Replay::open(path)?;
    recording.check_layout(case.single_pad, &case.layout()?)?;
    let frames = recording.frames();
    if expected.is_some_and(|pin| !pin.matches_recording(&recording)) {
        return Err("recording differs from frozen lock".into());
    }
    if let Some((decisions, hold)) = case.decisions.zip(case.hold)
        && u64::from(decisions * hold) != frames
    {
        return Err(format!(
            "recording length {frames} does not match {decisions} × {hold} frames"
        )
        .into());
    }
    if let Some(m) = case.milestones.iter().find(|m| m.frame > frames) {
        return Err(format!(
            "milestone {:?} at {} exceeds {frames} frames",
            m.label, m.frame
        )
        .into());
    }
    Ok(recording)
}

#[test]
fn frozen_recording_requires_its_own_content_pin_before_launch() -> AppResult<()> {
    use retroflux_recording::{Frame, Recording};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("input.rfr");
    let mut writer = Recording::create(&path, [1; 32])?;
    writer.push(Frame::default())?;
    writer.publish(1, |_| Ok(()))?;
    let case: Case = serde_json::from_value(serde_json::json!({
        "id": "test", "recording": "input.rfr", "goal": "load"
    }))?;
    let replay = open_recording(&path, &case, None)?;
    let mut pin = Pin {
        recording_checksum: blake3::Hash::from(replay.checksum()).to_string(),
        frames: replay.frames(),
        content: blake3::Hash::from(replay.content()).to_string(),
        options: Default::default(),
        shutdown: false,
        observations: vec![],
    };
    open_recording(&path, &case, Some(&pin))?;
    pin.content = blake3::Hash::from([2; 32]).to_string();
    assert!(open_recording(&path, &case, Some(&pin)).is_err());
    Ok(())
}

pub(super) fn evaluate(
    root: &Path,
    case: &Case,
    reference: &Core<'_>,
    candidate: Option<&Core<'_>>,
    expected: Option<&Pin>,
    verbose_core_logs: Option<bool>,
) -> AppResult<Outcome> {
    let recording = open_recording(&root.join(&case.recording), case, expected)?;
    let frames = recording.frames();
    let recording_checksum = blake3::Hash::from(recording.checksum()).to_string();
    let content = case.content.as_ref().map(|file| root.join(file));
    if let Some(path) = &content
        && !path.is_file()
    {
        return Err(format!("missing content: {}", path.display()).into());
    }
    let channels = channels(&case.compare)?;
    let launch = |side, core: &Core<'_>, devices: &[(u32, u32)]| {
        Peer::launch(
            side,
            core.path,
            core.options.iter(),
            content.as_ref(),
            &channels,
            WorkerSettings {
                private: false,
                audio_probe: false,
                recording: true,
                single_pad: recording.single_pad(),
                devices,
                verbose_core_logs,
            },
            core.firmware,
        )
    };
    let mut observations = Observations::new(&channels, recording_checksum, frames);
    let mut candidate_options = Default::default();
    let result = compare_frames(
        (
            launch("reference", reference, &recording.layout().reference)?,
            // Inspection and freeze replay the reference twice, even when the
            // eventual candidate uses different device IDs or startup options.
            match candidate {
                Some(core) => launch("candidate", core, &recording.layout().candidate)?,
                None => launch("reference replay", reference, &recording.layout().reference)?,
            },
        ),
        &channels,
        frames,
        Some(recording),
        &[],
        None,
        |frame, summary, left, right| {
            if frame == 0 {
                let pin = &mut observations.pin;
                pin.content =
                    blake3::Hash::from(summary.content.ok_or("missing content identity")?)
                        .to_string();
                pin.options = left.options()?;
                if candidate.is_some() {
                    candidate_options = right.options()?;
                }
                if let Some(expected) = expected {
                    if expected.content != pin.content || expected.options != pin.options {
                        return Err("reference content or options changed since freeze".into());
                    }
                } else if candidate.is_none() && pin.options != right.options()? {
                    return Err("unstable reference options".into());
                }
            }
            observations.record(frame, summary, expected)
        },
    )?;
    if result.differences.is_empty() && result.frame != frames {
        return Err(format!(
            "both cores shut down at frame {} before recording end {frames}",
            result.frame
        )
        .into());
    }
    observations.pin.shutdown = result.shutdown;
    Ok(Outcome {
        frame: result.frame,
        differences: result.differences,
        views: observations.video.map(|_| Views {
            distinct: observations.seen.len(),
            unchanged_tail: result.frame - observations.last_change,
        }),
        pin: observations.pin,
        candidate_options,
    })
}
