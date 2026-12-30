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

mod persistence;
mod probe;

use std::borrow::Cow;
use std::marker::PhantomData;
use std::path::Path;

use persistence::copy;
pub use retroflux_compare::Channel;
use retroflux_compare::{capture::Capture, difference};
use retroflux_core::{MAX_STATE_BYTES, SaveState, Session};
pub use retroflux_recording::Frame;
use retroflux_sdk::{
    Content, CoreError, Emulator, Execution, ExecutionPhase, LiveMemory, MemoryLayout,
    NativeSession, ObservedEmulator, StateContext, StatePortability, StateSupport, Step,
    SubsystemInput,
};

/// The expected machine immediately after reset, before replaying the suffix.
#[derive(Clone, Copy, Debug)]
pub enum Reset {
    /// A new load with the pre-reset persistent storage.
    KeepPersistence,
    /// The uninterrupted machine (a declared no-op reset).
    Unchanged,
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Content(Content<'a>),
    Path(&'a Path),
    Subsystem(u32, &'a [SubsystemInput<'a>]),
}

/// Each check starts independent sessions with identical content, options and firmware.
/// Frame zero is load; frame N is the boundary after N inputs. Empty scripts and
/// shutdown before the last input are errors. Only the first failure is returned.
#[must_use = "select a conformance check to run"]
pub struct Checks<'a, E> {
    source: Source<'a>,
    frames: &'a [Frame],
    options: &'a [(&'a str, &'a str)],
    firmware: &'a [(&'a str, &'a [u8])],
    memory: &'a [Channel],
    state: Option<StateContext>,
    emulator: PhantomData<E>,
}

impl<'a, E: Emulator> Checks<'a, E> {
    pub fn new(content: Content<'a>, frames: &'a [Frame]) -> Self {
        Self::from_source(Source::Content(content), frames)
    }

    /// Reopen an absolute full-path image independently for each load.
    pub fn from_path(path: &'a Path, frames: &'a [Frame]) -> Self {
        Self::from_source(Source::Path(path), frames)
    }

    /// Load slots in declaration order, reopening each path on every load.
    pub fn from_subsystem(id: u32, inputs: &'a [SubsystemInput<'a>], frames: &'a [Frame]) -> Self {
        Self::from_source(Source::Subsystem(id, inputs), frames)
    }

    fn from_source(source: Source<'a>, frames: &'a [Frame]) -> Self {
        Self {
            source,
            frames,
            options: &[],
            firmware: &[],
            memory: &[],
            state: None,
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
    /// Only System, Vram, Save and Rtc are valid. All persistent regions are compared
    /// whenever present, even if not explicitly required.
    pub fn memory(mut self, channels: &'a [Channel]) -> Self {
        self.memory = channels;
        self
    }

    /// Additionally require identical serialized machine bytes at every boundary.
    /// Select only for formats with deterministic serialization.
    pub fn with_state(mut self) -> Self {
        self.state = Some(StateContext::Normal);
        self
    }

    /// Compare two independent power-on runs, including selected memory checks.
    pub fn cold(&self) -> Result<(), CoreError> {
        self.run("cold", None, Machine::step)
    }

    /// Compare normal stepping against diagnostic execution with this observer.
    /// The caller owns event assertions and any observer storage.
    pub fn observed<O: ?Sized>(&self, observer: &mut O) -> Result<(), CoreError>
    where
        E: ObservedEmulator<O>,
    {
        self.run("observed", None, |machine, input, _| {
            machine
                .session
                .step_observed(&mut machine.capture.host(input), observer)
        })
    }

    /// Reset after `at` inputs and test the declared expectation and remaining route.
    pub fn reset(&self, at: usize, expected: Reset) -> Result<(), CoreError> {
        self.run("reset", Some((at, Change::Reset(expected))), Machine::step)
    }

    /// Resume a fresh load from machine and persistence snapshots taken after
    /// `at` inputs. Compare against uninterrupted execution through the suffix.
    pub fn restore(&self, at: usize) -> Result<(), CoreError> {
        if E::STATE_PORTABILITY == StatePortability::SameSession {
            return Err("restore: SameSession states cannot be restored on a fresh load".into());
        }
        self.run("restore", Some((at, Change::Restore)), Machine::step)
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
            Machine::step,
        )
    }

    /// Restore the machine at `at` in place after advancing to `newer`. Require
    /// a change in persistent storage and compare against the earlier machine with
    /// the newer storage, replaying the suffix from `at`.
    pub fn restore_with_newer_persistence(&self, at: usize, newer: usize) -> Result<(), CoreError> {
        if newer <= at || newer > self.frames.len() {
            return Err("restore_with_newer_persistence: need at < newer <= route length".into());
        }
        self.run(
            "restore_with_newer_persistence",
            Some((at, Change::Rewind(newer))),
            Machine::step,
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
        self.rejects_corruption_for(at, StateContext::Normal, corrupt)
    }

    /// As [`Self::rejects_corruption`], using the selected encoding throughout.
    /// The edit sees only machine bytes, not SDK-managed persistence.
    pub fn rejects_corruption_for(
        &self,
        at: usize,
        context: StateContext,
        corrupt: impl FnOnce(&mut [u8]),
    ) -> Result<(), CoreError> {
        if at >= self.frames.len() {
            return Err("rejects_corruption: need at least one input after the edit".into());
        }
        let mut checks = Checks::<probe::Probe<E>>::from_source(self.source, self.frames)
            .options(self.options)
            .firmware(self.firmware)
            .memory(self.memory);
        checks.state = Some(context);
        let mut corrupt = Some(corrupt);
        checks.run("rejects_corruption", None, |machine, input, completed| {
            if completed != at {
                return machine.step(input, completed);
            }
            let mut edit = probe::Edit {
                context,
                corrupt: corrupt.take(),
                views: &machine.views,
                subsystem: machine
                    .session
                    .subsystem_memory()
                    .map(|(id, bytes)| (id, copy(bytes)))
                    .collect(),
            };
            machine
                .session
                .step_observed(&mut machine.capture.host(input), &mut edit)
                .map_err(|e| format!("after frame {at}: {e}").into())
        })
    }

    fn run(
        &self,
        name: &str,
        change: Option<(usize, Change<'_>)>,
        mut step: impl FnMut(&mut Machine<E>, &mut Frame, usize) -> Result<Step, CoreError>,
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
                if replay
                    .as_ref()
                    .is_some_and(|window| window.contains(&(frame - 1)))
                {
                    right.session.step_in(
                        &mut right.capture.host(&mut input),
                        Execution {
                            phase: ExecutionPhase::Replay,
                            ..Execution::default()
                        },
                    )
                } else {
                    step(&mut right, &mut input, frame - 1)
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
                let state = left.state_for(StateContext::Rollback)?;
                // Discard predicted presentations, including the image a repeat would use.
                let mut capture = right.capture.clone();
                for (i, mut input) in predicted.iter().copied().enumerate() {
                    let frame = at + i + 1;
                    capture.begin();
                    right
                        .session
                        .step(&mut capture.host(&mut input))
                        .map_err(|e| format!("prediction frame {frame}: {e}"))?;
                    right
                        .verify_views()
                        .map_err(|e| format!("prediction frame {frame}: {e}"))?;
                    capture
                        .finish()
                        .map_err(|e| format!("prediction frame {frame}: {e}"))?;
                    if right.session.is_shutdown() {
                        return Err(format!("shutdown at prediction frame {frame}").into());
                    }
                }
                right.check_restore_mode(left, "prediction ended in")?;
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
                let mut state = vec![0; right.session.state_bytes()];
                right.session.serialize(&mut state)?;
                for index in at..newer {
                    let mut input = self.frames[index];
                    right.capture.begin();
                    right.session.step(&mut right.capture.host(&mut input))?;
                    right.capture.finish()?;
                    right.verify_views()?;
                    if right.session.is_shutdown() {
                        return Err(format!("shutdown advancing to frame {}", index + 1).into());
                    }
                }
                right.check_restore_mode(left, "advance ended in")?;
                if !left.copy_persistence(&right.session)? {
                    return Err(
                        "neither battery nor RTC changed and no subsystem memory changed".into(),
                    );
                }
                right.session.unserialize(&state)?;
            }
            Change::Restore => {
                let state = right.state()?;
                let mut fresh = Machine::load(self)?;
                fresh.check_restore_mode(right, "fresh load has")?;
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
        for (reference, candidate) in left.views.iter().zip(&right.views) {
            let channel = reference.channel;
            let a = reference.read(&left.session)?;
            let b = candidate.read(&right.session)?;
            equal(channel, &a, &b)?;
            // An extra read on one side also tests for effects on later steps.
            equal(channel, &b, &candidate.read(&right.session)?)?;
        }
        persistence::compare(&left.session, &right.session, self.memory)?;
        if rollback {
            equal_state(
                &left.state_for(StateContext::Rollback)?,
                &right.state_for(StateContext::Rollback)?,
            )?;
        }
        if let Some(context) = self.state {
            equal_state(&left.state_for(context)?, &right.state_for(context)?)?;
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
    views: Vec<View>,
}

impl<E: Emulator> Machine<E> {
    fn load(checks: &Checks<'_, E>) -> Result<Self, CoreError> {
        let options = checks.options;
        let firmware = checks.firmware;
        let session = match checks.source {
            Source::Content(content) => {
                NativeSession::<E>::load_with_firmware(content, options, firmware)
            }
            Source::Path(path) => NativeSession::load_path(path, options, firmware),
            Source::Subsystem(id, inputs) => {
                NativeSession::load_subsystem(id, inputs, options, firmware)
            }
        }?;
        let mut capture = Capture::default();
        let mode = session.av_info();
        if !mode.is_valid() || !capture.host(&mut Frame::default()).av.configure(mode) {
            return Err("invalid initial AV mode".into());
        }
        let mut views = Vec::new();
        for &channel in checks.memory {
            if matches!(channel, Channel::System | Channel::Vram) {
                views.push(View::load(&session, channel)?);
            }
        }
        Ok(Self {
            session,
            capture,
            views,
        })
    }

    fn step(&mut self, input: &mut Frame, _: usize) -> Result<Step, CoreError> {
        self.session.step(&mut self.capture.host(input))
    }

    fn verify_views(&self) -> Result<(), CoreError> {
        for view in &self.views {
            view.read(&self.session)?;
        }
        Ok(())
    }

    // The native decoder has no host with which to renegotiate video or timing.
    fn check_restore_mode(&self, checkpoint: &Self, operation: &str) -> Result<(), CoreError> {
        if self.session.av_info() != checkpoint.session.av_info() {
            return Err(format!("{operation} an incompatible AV mode for the checkpoint").into());
        }
        Ok(())
    }

    fn state(&mut self) -> Result<Vec<u8>, CoreError> {
        self.session
            .capture_state(&mut self.capture.host(&mut Frame::default()))
    }

    fn state_for(&self, context: StateContext) -> Result<Vec<u8>, CoreError> {
        let size = self.session.state_bytes_for(context);
        if size == 0 && context != StateContext::Normal {
            return Err(format!("{context:?} state unavailable or oversized")
                .to_lowercase()
                .into());
        }
        let mut bytes = vec![0; size];
        self.session.serialize_for(context, &mut bytes)?;
        Ok(bytes)
    }
}

// Keep the original allocation alive per load, so even a same-size replacement
// cannot reuse its address. Legacy observation slices have no address contract.
struct View {
    channel: Channel,
    live: Option<LiveMemory>,
    size: usize,
}

impl View {
    fn load<E: Emulator>(session: &NativeSession<E>, channel: Channel) -> Result<Self, CoreError> {
        let live = Self::select(session.memory_map()?.layout(), channel).cloned();
        let size = match &live {
            Some(memory) => memory.cells().len(),
            None => Self::legacy(session, channel).len(),
        };
        Ok(Self {
            channel,
            live,
            size,
        })
    }

    fn select(layout: &MemoryLayout, channel: Channel) -> Option<&LiveMemory> {
        match channel {
            Channel::System => layout.system.as_ref(),
            Channel::Vram => layout.video.as_ref(),
            _ => unreachable!(),
        }
    }

    fn legacy<E: Emulator>(session: &NativeSession<E>, channel: Channel) -> &[u8] {
        match channel {
            Channel::System => session.system_ram(),
            Channel::Vram => session.video_ram(),
            _ => unreachable!(),
        }
    }

    fn read<'a, E: Emulator>(
        &self,
        session: &'a NativeSession<E>,
    ) -> Result<Cow<'a, [u8]>, CoreError> {
        self.observe(session.memory_map()?.layout(), || {
            Self::legacy(session, self.channel)
        })
    }

    fn observe<'a>(
        &self,
        layout: &MemoryLayout,
        legacy: impl FnOnce() -> &'a [u8],
    ) -> Result<Cow<'a, [u8]>, CoreError> {
        let channel = self.channel;
        let size = self.size;
        if size == 0 {
            return Err(format!("{channel:?} unavailable at load").into());
        }
        if size > 16 * 1024 * 1024 {
            return Err(format!("{channel:?} exceeds 16 MiB").into());
        }
        match (&self.live, Self::select(layout, channel)) {
            (Some(original), Some(current)) if std::ptr::eq(original.cells(), current.cells()) => {
                Ok(Cow::Owned(copy(original.cells())))
            }
            (None, None) => {
                let bytes = legacy();
                if bytes.len() != size {
                    return Err(format!(
                        "{channel:?} changed length ({size} at load, {} now)",
                        bytes.len()
                    )
                    .into());
                }
                Ok(Cow::Borrowed(bytes))
            }
            _ => Err(format!("{channel:?} live allocation changed").into()),
        }
    }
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
/// Check [`Emulator::unserialize_for`] directly: session termination alone cannot establish atomicity.
pub fn rejects_corruption<E: Emulator>(
    machine: E,
    corrupt: impl FnOnce(&mut [u8]),
) -> Result<(), CoreError> {
    rejects_corruption_for(machine, StateContext::Normal, corrupt)
}

/// Test the selected machine encoding directly, without SDK-managed storage.
pub fn rejects_corruption_for<E: Emulator>(
    mut machine: E,
    context: StateContext,
    corrupt: impl FnOnce(&mut [u8]),
) -> Result<(), CoreError> {
    check_rejection(&mut machine, context, corrupt, |_| Ok(()))
}

fn check_rejection<E: Emulator>(
    machine: &mut E,
    context: StateContext,
    corrupt: impl FnOnce(&mut [u8]),
    verify: impl Fn(&E) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    let size = machine.state_bytes();
    if !(1..=MAX_STATE_BYTES).contains(&size) {
        return Err("state unavailable or oversized".into());
    }
    let mut original = vec![0; size];
    machine.serialize_for(context, &mut original)?;
    let mode = machine.av_info();
    machine.unserialize_for(context, &original)?;
    let mut bytes = vec![0; size];
    machine.serialize_for(context, &mut bytes)?;
    if bytes != original || mode != machine.av_info() {
        return Err("valid state did not round-trip".into());
    }
    verify(machine)?;
    corrupt(&mut bytes);
    if bytes == original {
        return Err("corruption did not change state bytes".into());
    }
    if machine.unserialize_for(context, &bytes).is_ok() {
        return Err("accepted corrupt state".into());
    }
    bytes.fill(0);
    machine.serialize_for(context, &mut bytes)?;
    if bytes != original || mode != machine.av_info() {
        return Err("rejected corrupt state but mutated machine".into());
    }
    verify(machine)
}
