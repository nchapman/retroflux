//! Opt-in self-consistency tests for a trusted native port. These do not establish
//! parity with a reference emulator. See `docs/conformance.md` for the contracts.
//!
//! ```
//! use retroflux_sdk::{Content, CoreError, Emulator, ObservedEmulator};
//! use retroflux_test_host::conformance::{Channel, Checks, Frame, Reset};
//!
//! fn exercise<E: Emulator + ObservedEmulator<O>, O: ?Sized>(
//!     rom: &[u8], route: &[Frame], observer: &mut O,
//! ) -> Result<(), CoreError> {
//!     let checks = Checks::<E>::new(Content::Bytes(rom), route)
//!         .memory(&[Channel::System, Channel::Save]);
//!     checks.cold()?;
//!     checks.reset(10, Reset::KeepPersistence)?;
//!     checks.restore(10)?;
//!     checks.observed(observer)
//! }
//! ```

mod probe;

use std::cell::Cell;
use std::marker::PhantomData;

pub use retroflux_compare::Channel;
use retroflux_compare::{capture::Capture, difference};
use retroflux_core::{Host, MAX_STATE_BYTES, Rtc, SaveRam, SaveState, Session};
pub use retroflux_recording::Frame;
use retroflux_sdk::{
    Content, CoreError, Emulator, Execution, ExecutionPhase, NativeSession, ObservedEmulator,
    StateContext, StateSupport, Step,
};

/// The expected machine immediately after reset, before replaying the suffix.
#[derive(Clone, Copy, Debug)]
pub enum Reset {
    /// A new load with the pre-reset battery and RTC bytes.
    KeepPersistence,
    /// The uninterrupted machine (a declared no-op reset).
    Unchanged,
}

/// Each check starts independent sessions with identical content, options and firmware.
/// Frame zero is load; frame N is the boundary after N inputs. Empty scripts and
/// shutdown before the last input are errors. Only the first failure is returned.
pub struct Checks<'a, E> {
    content: Content<'a>,
    frames: &'a [Frame],
    options: &'a [(&'a str, &'a str)],
    firmware: &'a [(&'a str, &'a [u8])],
    memory: &'a [Channel],
    state: bool,
    emulator: PhantomData<E>,
}

impl<'a, E: Emulator> Checks<'a, E> {
    pub fn new(content: Content<'a>, frames: &'a [Frame]) -> Self {
        Self {
            content,
            frames,
            options: &[],
            firmware: &[],
            memory: &[],
            state: false,
            emulator: PhantomData,
        }
    }

    /// Validated startup overrides for every load.
    pub fn options(mut self, options: &'a [(&'a str, &'a str)]) -> Self {
        self.options = options;
        self
    }

    /// Named files validated by the SDK on every load, including fresh sessions
    /// for reset and restore. Defaults to no firmware.
    pub fn firmware(mut self, files: &'a [(&'a str, &'a [u8])]) -> Self {
        self.firmware = files;
        self
    }

    /// Require nonempty, stable memory observations at load and every boundary.
    /// Only System, Vram, Save and Rtc are valid. Battery and RTC are compared
    /// whenever present, even if not explicitly required.
    pub fn memory(mut self, channels: &'a [Channel]) -> Self {
        self.memory = channels;
        self
    }

    /// Additionally require identical serialized machine bytes at every boundary.
    /// Select only for formats with deterministic serialization.
    pub fn with_state(mut self) -> Self {
        self.state = true;
        self
    }

    /// Compare two independent power-on runs, including selected memory checks.
    pub fn cold(&self) -> Result<(), CoreError> {
        self.run("cold", None, NativeSession::step)
    }

    /// Compare normal stepping against diagnostic execution with this observer.
    /// The caller owns event assertions and any observer storage.
    pub fn observed<O: ?Sized>(&self, observer: &mut O) -> Result<(), CoreError>
    where
        E: ObservedEmulator<O>,
    {
        self.run("observed", None, |session, host| {
            session.step_observed(host, observer)
        })
    }

    /// Reset after `at` inputs and test the declared expectation and remaining route.
    pub fn reset(&self, at: usize, expected: Reset) -> Result<(), CoreError> {
        self.run(
            "reset",
            Some((at, Change::Reset(expected))),
            NativeSession::step,
        )
    }

    /// Resume a fresh load from machine, battery and RTC snapshots taken after
    /// `at` inputs. Compare against uninterrupted execution through the suffix.
    pub fn restore(&self, at: usize) -> Result<(), CoreError> {
        self.run("restore", Some((at, Change::Restore)), NativeSession::step)
    }

    /// Run `predicted` after `at` inputs, then restore the other session's
    /// rollback checkpoint and replay that window with the route's inputs.
    /// Require deterministic rollback bytes even without `.with_state()`.
    pub fn rollback(&self, at: usize, predicted: &[Frame]) -> Result<(), CoreError> {
        if E::STATE_SUPPORT != StateSupport::Deterministic {
            return Err("rollback: requires StateSupport::Deterministic".into());
        }
        let Some(corrected) = self
            .frames
            .get(at..)
            .and_then(|rest| rest.get(..predicted.len()))
        else {
            return Err("rollback: prediction extends beyond route length".into());
        };
        if predicted == corrected {
            return Err("rollback: need at least one different predicted input".into());
        }
        self.run(
            "rollback",
            Some((at, Change::Rollback(predicted))),
            NativeSession::step,
        )
    }

    /// Restore the machine at `at` in place after advancing to `newer`. Require
    /// a change in battery or RTC and compare against the earlier machine with
    /// the newer storage, replaying the suffix from `at`.
    pub fn restore_with_newer_persistence(&self, at: usize, newer: usize) -> Result<(), CoreError> {
        if newer <= at || newer > self.frames.len() {
            return Err("restore_with_newer_persistence: need at < newer <= route length".into());
        }
        self.run(
            "restore_with_newer_persistence",
            Some((at, Change::Rewind(newer))),
            NativeSession::step,
        )
    }

    /// Test a format-specific invalid edit after `at` inputs, then compare the
    /// remaining route against uninterrupted execution. Requires deterministic
    /// serialization and at least one input after the edit.
    pub fn rejects_corruption(
        &self,
        at: usize,
        corrupt: impl FnOnce(&mut [u8]),
    ) -> Result<(), CoreError> {
        if at >= self.frames.len() {
            return Err("rejects_corruption: need at least one input after the edit".into());
        }
        let mut edit = probe::Edit {
            at,
            completed: 0,
            corrupt: Some(corrupt),
            memory: self.memory,
        };
        Checks::<probe::Probe<E>>::new(self.content, self.frames)
            .options(self.options)
            .firmware(self.firmware)
            .memory(self.memory)
            .with_state()
            .run("rejects_corruption", None, |session, host| {
                session.step_observed(host, &mut edit)
            })
    }

    fn run(
        &self,
        name: &str,
        change: Option<(usize, Change<'_>)>,
        mut step: impl FnMut(&mut NativeSession<E>, &mut Host<'_>) -> Result<Step, CoreError>,
    ) -> Result<(), CoreError> {
        if self.frames.is_empty() || change.is_some_and(|(at, _)| at >= self.frames.len()) {
            return Err(
                format!("{name}: need at least one input after the starting boundary").into(),
            );
        }
        for (i, channel) in self.memory.iter().enumerate() {
            if !matches!(
                channel,
                Channel::System | Channel::Vram | Channel::Save | Channel::Rtc
            ) || self.memory[..i].contains(channel)
            {
                return Err(
                    format!("{name}: invalid or duplicate memory channel {channel:?}").into(),
                );
            }
        }
        let mut left = Machine::load(self).map_err(|e| format!("{name} frame 0 reference: {e}"))?;
        let mut right =
            Machine::load(self).map_err(|e| format!("{name} frame 0 candidate: {e}"))?;
        let replay = match change {
            Some((at, Change::Rollback(inputs))) => Some(at..at + inputs.len()),
            _ => None,
        };
        for frame in 0..=self.frames.len() {
            let context = |e: CoreError| format!("{name} frame {frame}: {e}");
            if frame > 0 {
                let mut input = self.frames[frame - 1];
                left.capture.begin();
                right.capture.begin();
                left.session
                    .step(&mut left.capture.host(&mut input))
                    .map_err(|e| format!("{name} frame {frame} reference: {e}"))?;
                let mut host = right.capture.host(&mut input);
                if replay
                    .as_ref()
                    .is_some_and(|window| window.contains(&(frame - 1)))
                {
                    right.session.step_in(
                        &mut host,
                        Execution {
                            phase: ExecutionPhase::Replay,
                            ..Execution::default()
                        },
                    )
                } else {
                    step(&mut right.session, &mut host)
                }
                .map_err(|e| format!("{name} frame {frame} candidate: {e}"))?;
            }
            self.compare(&mut left, &mut right, replay.is_some())
                .map_err(context)?;
            if left.session.is_shutdown() && frame < self.frames.len() {
                return Err(format!("{name} frame {frame}: shutdown before route end").into());
            }
            if let Some((at, action)) = change
                && at == frame
            {
                self.change(at, action, &mut left, &mut right)
                    .map_err(|e| match action {
                        Change::Rollback(_) => format!("{name} frame {frame} checkpoint: {e}"),
                        _ => format!("{name} frame {frame} during {action:?}: {e}"),
                    })?;
            }
        }
        Ok(())
    }

    fn change(
        &self,
        at: usize,
        action: Change<'_>,
        left: &mut Machine<E>,
        right: &mut Machine<E>,
    ) -> Result<(), CoreError> {
        match action {
            Change::Rollback(predicted) => {
                let state = left.rollback_state()?;
                // Discard predicted presentations, including the image a repeat would use.
                let mut capture = right.capture.clone();
                for (i, mut input) in predicted.iter().copied().enumerate() {
                    let frame = at + i + 1;
                    capture.begin();
                    right
                        .session
                        .step(&mut capture.host(&mut input))
                        .map_err(|e| format!("prediction frame {frame}: {e}"))?;
                    capture
                        .finish()
                        .map_err(|e| format!("prediction frame {frame}: {e}"))?;
                    if right.session.is_shutdown() {
                        return Err(format!("shutdown at prediction frame {frame}").into());
                    }
                }
                right
                    .session
                    .unserialize_for(StateContext::Rollback, &state)?;
            }
            Change::Reset(expected) => {
                right.session.reset()?;
                if matches!(expected, Reset::KeepPersistence) {
                    let mut fresh = Machine::load(self)?;
                    fresh.copy_persistence(&left.session)?;
                    *left = fresh;
                }
            }
            Change::Rewind(newer) => {
                let state = right.state()?;
                for index in at..newer {
                    let mut input = self.frames[index];
                    right.capture.begin();
                    right.session.step(&mut right.capture.host(&mut input))?;
                    right.capture.finish()?;
                    if right.session.is_shutdown() {
                        return Err(format!("shutdown advancing to frame {}", index + 1).into());
                    }
                }
                if left.session.battery() == right.session.battery()
                    && left.session.rtc() == right.session.rtc()
                {
                    return Err("neither battery nor RTC changed".into());
                }
                left.copy_persistence(&right.session)?;
                right
                    .session
                    .restore_state(&mut right.capture.host(&mut Frame::default()), &state)?;
            }
            Change::Restore => {
                let state = right.state()?;
                let mut fresh = Machine::load(self)?;
                fresh.copy_persistence(&right.session)?;
                fresh
                    .session
                    .restore_state(&mut fresh.capture.host(&mut Frame::default()), &state)?;
                *right = fresh;
            }
        }
        // No output from the preceding step belongs to this new boundary.
        left.capture.begin();
        right.capture.begin();
        self.compare(left, right, matches!(action, Change::Rollback(_)))
    }

    fn compare(
        &self,
        left: &mut Machine<E>,
        right: &mut Machine<E>,
        rollback: bool,
    ) -> Result<(), CoreError> {
        if left.session.is_shutdown() != right.session.is_shutdown() {
            return Err("shutdown differs".into());
        }
        let a = left.capture.finish()?;
        let b = right.capture.finish()?;
        equal(
            Channel::Av,
            a.av.ok_or("reference AV unavailable")?,
            b.av.ok_or("candidate AV unavailable")?,
        )?;
        equal(Channel::Video, a.video, b.video)?;
        equal(Channel::Audio, a.audio, b.audio)?;
        for &channel in self.memory {
            if matches!(channel, Channel::System | Channel::Vram) {
                let reference = left.view(channel)?;
                let candidate = right.view(channel)?;
                equal(channel, reference, candidate)?;
                // An extra read on one side also tests for effects on later steps.
                equal(channel, candidate, right.view(channel)?)?;
            }
        }
        for (channel, a, b) in [
            (
                Channel::Save,
                left.session.battery(),
                right.session.battery(),
            ),
            (Channel::Rtc, left.session.rtc(), right.session.rtc()),
        ] {
            if (a.is_empty() || b.is_empty()) && self.memory.contains(&channel) {
                return Err(format!("{channel:?} unavailable").into());
            }
            if a != b {
                equal(channel, &copy(a), &copy(b))?;
            }
        }
        if rollback {
            equal_state(&left.rollback_state()?, &right.rollback_state()?)?;
        }
        if self.state {
            equal_state(&left.state()?, &right.state()?)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum Change<'a> {
    Rollback(&'a [Frame]),
    Reset(Reset),
    Restore,
    Rewind(usize),
}

struct Machine<E> {
    session: NativeSession<E>,
    capture: Capture,
    sizes: [usize; 2],
}

impl<E: Emulator> Machine<E> {
    fn load(checks: &Checks<'_, E>) -> Result<Self, CoreError> {
        let session = NativeSession::<E>::load_with_firmware(
            checks.content,
            checks.options,
            checks.firmware,
        )?;
        let mut capture = Capture::default();
        let mode = session.av_info();
        if !mode.is_valid() || !capture.host(&mut Frame::default()).av.configure(mode) {
            return Err("invalid initial AV mode".into());
        }
        let mut sizes = [0; 2];
        if checks.memory.contains(&Channel::System) {
            sizes[0] = session.system_ram().len();
        }
        if checks.memory.contains(&Channel::Vram) {
            sizes[1] = session.video_ram().len();
        }
        Ok(Self {
            session,
            capture,
            sizes,
        })
    }

    fn view(&self, channel: Channel) -> Result<&[u8], CoreError> {
        let (bytes, size) = match channel {
            Channel::System => (self.session.system_ram(), self.sizes[0]),
            Channel::Vram => (self.session.video_ram(), self.sizes[1]),
            _ => unreachable!(),
        };
        if size == 0 {
            return Err(format!("{channel:?} unavailable at load").into());
        }
        if size > 16 * 1024 * 1024 {
            return Err(format!("{channel:?} exceeds 16 MiB").into());
        }
        if bytes.len() != size {
            return Err(format!(
                "{channel:?} changed length ({size} at load, {} now)",
                bytes.len()
            )
            .into());
        }
        Ok(bytes)
    }

    fn state(&mut self) -> Result<Vec<u8>, CoreError> {
        self.session
            .capture_state(&mut self.capture.host(&mut Frame::default()))
    }

    fn rollback_state(&self) -> Result<Vec<u8>, CoreError> {
        let size = self.session.state_bytes_for(StateContext::Rollback);
        if !(1..=MAX_STATE_BYTES).contains(&size) {
            return Err("rollback state unavailable or oversized".into());
        }
        let mut bytes = vec![0; size];
        self.session
            .serialize_for(StateContext::Rollback, &mut bytes)?;
        Ok(bytes)
    }

    fn copy_persistence(&mut self, source: &NativeSession<E>) -> Result<(), CoreError> {
        let mut frame = Frame::default();
        let mut host = self.capture.host(&mut frame);
        self.session
            .restore_save_ram(&mut host, &copy(source.battery()))?;
        self.session.restore_rtc(&mut host, &copy(source.rtc()))
    }
}

fn copy(bytes: &[Cell<u8>]) -> Vec<u8> {
    bytes.iter().map(Cell::get).collect()
}

fn equal_state(a: &[u8], b: &[u8]) -> Result<(), CoreError> {
    if a.len() != b.len() {
        return Err(format!("serialized state differs: {} vs {} bytes", a.len(), b.len()).into());
    }
    if let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) {
        return Err(format!("serialized state differs at offset {i:#06x}").into());
    }
    Ok(())
}

fn equal(channel: Channel, a: &[u8], b: &[u8]) -> Result<(), CoreError> {
    if let Some(diff) = difference(channel, a, b) {
        return Err(format!("{channel:?}: {}", diff.detail).into());
    }
    Ok(())
}

/// Test one format-specific invalid payload on a disposable emulator, not a
/// `NativeSession` (hook failures are terminal unless opted into atomic restore). Requires stable
/// serialization. Checks AV and serialized bytes, not hidden or external state.
/// Check [`Emulator::unserialize`] directly: session termination alone cannot establish atomicity.
pub fn rejects_corruption<E: Emulator>(
    mut machine: E,
    corrupt: impl FnOnce(&mut [u8]),
) -> Result<(), CoreError> {
    check_rejection(&mut machine, corrupt)
}

fn check_rejection<E: Emulator>(
    machine: &mut E,
    corrupt: impl FnOnce(&mut [u8]),
) -> Result<(), CoreError> {
    let size = machine.state_bytes();
    if !(1..=MAX_STATE_BYTES).contains(&size) {
        return Err("state unavailable or oversized".into());
    }
    let mut original = vec![0; size];
    machine.serialize(&mut original)?;
    let mode = machine.av_info();
    machine.unserialize(&original)?;
    let mut bytes = vec![0; size];
    machine.serialize(&mut bytes)?;
    if bytes != original || mode != machine.av_info() {
        return Err("valid state did not round-trip".into());
    }
    corrupt(&mut bytes);
    if bytes == original {
        return Err("corruption did not change state bytes".into());
    }
    if machine.unserialize(&bytes).is_ok() {
        return Err("accepted corrupt state".into());
    }
    bytes.fill(0);
    machine.serialize(&mut bytes)?;
    if bytes != original || mode != machine.av_info() {
        return Err("rejected corrupt state but mutated machine".into());
    }
    Ok(())
}
