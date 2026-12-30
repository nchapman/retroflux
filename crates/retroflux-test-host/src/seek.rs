//! Disposable, verified checkpoint seeks for trusted native recording diagnostics.
//! See `docs/seeking.md`. Never use a seek instead of a cold acceptance run.

mod observe;

use std::marker::PhantomData;
use std::path::Path;

use observe::Transcript;
use retroflux_core::{AvInfo, Rtc, SaveRam, SaveState, Step};
use retroflux_recording::{Frame, MAGIC, Replay, content_id};
use retroflux_sdk::{
    Content, CoreError, Emulator, FixedClock, Load, MemoryMap, NativeSession, SessionClock,
    StatePortability,
};

/// Bounds retained inputs, observations, checkpoint records and payloads together.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_bytes: usize,
    /// Minimum steps between checkpoints. Raised if necessary to fit the budget.
    pub interval: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 128 * 1024 * 1024,
            interval: 120,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BuildStats {
    pub checksum: [u8; 32],
    /// One full power-on replay, paid once before the first seek.
    pub steps: usize,
    pub checkpoints: usize,
    pub interval: usize,
    pub retained_bytes: usize,
}

/// An owned observation after `frame` completed steps, never a resumable session.
#[derive(Debug, PartialEq)]
pub struct Diagnostic {
    pub frame: usize,
    pub input: Frame,
    pub av: AvInfo,
    pub step: Step,
    /// Local BLAKE3 digest of ordered video, audio, AV and message callbacks.
    pub output: [u8; 32],
    pub system_ram: Vec<u8>,
    pub video_ram: Vec<u8>,
    pub save_ram: Vec<u8>,
    pub rtc: Vec<u8>,
}

#[derive(Debug)]
pub struct SeekResult {
    pub diagnostic: Diagnostic,
    /// Steps actually skipped relative to a fresh replay to this frame.
    /// Zero means this seek ran from power-on.
    pub skipped: usize,
    /// Includes all post-restore validation steps, including the target.
    pub executed: usize,
}

struct Entry {
    input: Frame,
    output: [u8; 32],
    machine: [u8; 32],
}

struct Checkpoint {
    after: usize,
    state: Vec<u8>,
    save_ram: Vec<u8>,
    rtc: Vec<u8>,
}

impl Checkpoint {
    fn capture<E: Emulator>(
        session: &mut NativeSession<E>,
        after: usize,
    ) -> Result<Self, CoreError> {
        Transcript::default().with_host(Frame::default(), |host| {
            let mut save_ram = vec![0; session.battery().len()];
            let mut rtc = vec![0; session.rtc().len()];
            session.read_save_ram(host, &mut save_ram)?;
            session.read_rtc(host, &mut rtc)?;
            let state = session.capture_state(host)?;
            Ok(Self {
                after,
                state,
                save_ram,
                rtc,
            })
        })
    }

    fn restore<E: Emulator>(
        &self,
        session: &mut NativeSession<E>,
        map: &MemoryMap,
        expected: &Entry,
    ) -> Result<(), CoreError> {
        Transcript::default().with_host(Frame::default(), |host| {
            session.restore_save_ram(host, &self.save_ram)?;
            session.restore_rtc(host, &self.rtc)?;
            session.restore_state(host, &self.state)?;
            if session.capture_state(host)? != self.state
                || observe::machine(session, map)? != expected.machine
            {
                return Err(
                    format!("checkpoint restore mismatch after frame {}", self.after).into(),
                );
            }
            Ok(())
        })
    }
}

/// Bound to one emulator type, loaded content, startup choices and immutable input timeline.
/// Drop and rebuild to change any of them. No external states are accepted.
pub struct SeekIndex<'a, E> {
    load: Load<'a>,
    clock: SessionClock,
    entries: Vec<Entry>,
    checkpoints: Vec<Checkpoint>,
    stats: BuildStats,
    invalid: bool,
    emulator: PhantomData<E>,
}

impl<'a, E: Emulator> SeekIndex<'a, E> {
    /// Verify the recording and index one full cold run. Requires save states
    /// that can be restored in a fresh session.
    pub fn build(
        path: &Path,
        content: Content<'a>,
        options: &'a [(&'a str, &'a str)],
        limits: Limits,
    ) -> Result<Self, CoreError> {
        Self::build_with_firmware(path, content, options, &[], limits)
    }

    /// Like [`Self::build`], borrowing the same firmware for the cold run and
    /// every fresh session. Like content, borrowed bytes are outside the cache budget.
    pub fn build_with_firmware(
        path: &Path,
        content: Content<'a>,
        options: &'a [(&'a str, &'a str)],
        firmware: &'a [(&'a str, &'a [u8])],
        limits: Limits,
    ) -> Result<Self, CoreError> {
        Self::build_with_clock(path, content, options, firmware, None, limits)
    }

    /// Pin the same wall time for indexing and every fresh replay, including
    /// machine construction. `None` keeps the SDK's system clock.
    pub fn build_with_clock(
        path: &Path,
        content: Content<'a>,
        options: &'a [(&'a str, &'a str)],
        firmware: &'a [(&'a str, &'a [u8])],
        clock: Option<FixedClock>,
        limits: Limits,
    ) -> Result<Self, CoreError> {
        if limits.interval == 0 {
            return Err("checkpoint interval must be positive".into());
        }
        if E::STATE_PORTABILITY == StatePortability::SameSession {
            return Err("cannot seek with states restricted to the same session".into());
        }
        let mut replay = Replay::open(path)?;
        replay.check_controllers(false)?;
        replay.check_content(content_id(match content {
            Content::None => None,
            Content::Bytes(bytes) => Some(bytes),
        })?)?;
        let steps = usize::try_from(replay.frames())?;
        let load = Load::content(content).options(options).firmware(firmware);
        let clock = clock.map(SessionClock::new).unwrap_or_default();
        let mut session = NativeSession::<E>::load(load.clock(&clock))?;
        if session.state_bytes() == 0 {
            return Err("save states are unsupported".into());
        }
        let map = session.memory_map()?;
        let initial_mode = session.av_info();
        let entry_bytes = steps
            .checked_mul(size_of::<Entry>())
            .ok_or("recording too long")?;
        let checkpoint_bytes = size_of::<Checkpoint>()
            + session.state_bytes()
            + session.battery().len()
            + session.rtc().len();
        let available = limits
            .max_bytes
            .checked_sub(entry_bytes)
            .ok_or("input index exceeds seek budget")?;
        let slots = available / checkpoint_bytes;
        if steps > limits.interval && slots == 0 {
            return Err("seek budget cannot fit one checkpoint".into());
        }
        let interval = limits.interval.max(steps.div_ceil(slots + 1));
        let count = (steps - 1) / interval;
        let mut entries = Vec::new();
        let mut checkpoints = Vec::new();
        entries.try_reserve_exact(steps)?;
        checkpoints.try_reserve_exact(count)?;

        // Replay verifies on open, then decodes again. Bind the bytes actually
        // played to the verified identity even if the file changed during load.
        let mut hash = blake3::Hasher::new();
        hash.update(MAGIC);
        hash.update(&replay.content());
        for after in 1..=steps {
            let input = Frame(replay.read_frame()?);
            hash.update(&input.0);
            let entry = advance(&mut session, &map, input)?;
            if after < steps && session.is_shutdown() {
                return Err(format!("shutdown before end of recording at frame {after}").into());
            }
            entries.push(entry);
            if after < steps && after.is_multiple_of(interval) {
                // Native restores cannot change a newly loaded machine's mode.
                if session.av_info() != initial_mode {
                    return Err(format!("incompatible checkpoint AV mode at frame {after}").into());
                }
                checkpoints.push(Checkpoint::capture(&mut session, after)?);
            }
        }
        if hash.finalize().as_bytes() != &replay.checksum() {
            return Err("recording changed during indexing".into());
        }
        Ok(Self {
            load,
            clock,
            entries,
            checkpoints,
            stats: BuildStats {
                checksum: replay.checksum(),
                steps,
                checkpoints: count,
                interval,
                retained_bytes: entry_bytes + count * checkpoint_bytes,
            },
            invalid: false,
            emulator: PhantomData,
        })
    }

    pub fn stats(&self) -> BuildStats {
        self.stats
    }

    /// Seek to a one-based recorded step. Any core or verification error
    /// invalidates this index; an out-of-range request does not.
    pub fn seek(&mut self, frame: usize) -> Result<SeekResult, CoreError> {
        self.replay(frame, frame, advance)
    }

    /// Replay a one-based inclusive diagnostic window, emitting only the
    /// requested steps. Discard all sink output on error: verification runs
    /// after each step, so a failing step may already have emitted events.
    pub fn observe<O: ?Sized>(
        &mut self,
        first: usize,
        last: usize,
        observer: &mut O,
    ) -> Result<SeekResult, CoreError>
    where
        E: retroflux_sdk::ObservedEmulator<O>,
    {
        self.replay(first, last, |session, map, input| {
            advance_with(session, map, input, |session, host| {
                session.step_observed(host, observer)
            })
        })
    }

    fn replay(
        &mut self,
        first: usize,
        frame: usize,
        mut observed: impl FnMut(&mut NativeSession<E>, &MemoryMap, Frame) -> Result<Entry, CoreError>,
    ) -> Result<SeekResult, CoreError> {
        if self.invalid {
            return Err("seek index invalidated; rebuild from power-on".into());
        }
        if !(1..=self.entries.len()).contains(&frame) || !(1..=frame).contains(&first) {
            return Err("frame outside recording".into());
        }
        self.invalid = true;
        let mut session = NativeSession::<E>::load(self.load.clock(&self.clock))?;
        let map = session.memory_map()?;
        // Strictly earlier: even a checkpoint boundary must pass live playback.
        let count = self.checkpoints.partition_point(|c| c.after < first);
        let mut skipped = 0;
        if let Some(checkpoint) = self.checkpoints[..count].last() {
            skipped = checkpoint.after;
            checkpoint.restore(&mut session, &map, &self.entries[skipped - 1])?;
        }
        for i in skipped..frame {
            let expected = &self.entries[i];
            let actual = if i + 1 < first {
                advance(&mut session, &map, expected.input)?
            } else {
                observed(&mut session, &map, expected.input)?
            };
            if actual.output != expected.output || actual.machine != expected.machine {
                return Err(format!("replay mismatch at frame {}", i + 1).into());
            }
        }
        let target = &self.entries[frame - 1];
        let memory = map.view(&session)?;
        let diagnostic = Diagnostic {
            frame,
            input: target.input,
            av: session.av_info(),
            step: if session.is_shutdown() {
                Step::Shutdown
            } else {
                Step::Continue
            },
            output: target.output,
            system_ram: memory.system_ram().bytes().into_owned(),
            video_ram: memory.video_ram().bytes().into_owned(),
            save_ram: session.battery().iter().map(|c| c.get()).collect(),
            rtc: session.rtc().iter().map(|c| c.get()).collect(),
        };
        self.invalid = false;
        Ok(SeekResult {
            diagnostic,
            skipped,
            executed: frame - skipped,
        })
    }
}

fn advance<E: Emulator>(
    session: &mut NativeSession<E>,
    map: &MemoryMap,
    input: Frame,
) -> Result<Entry, CoreError> {
    advance_with(session, map, input, |session, host| session.step(host))
}

fn advance_with<E: Emulator>(
    session: &mut NativeSession<E>,
    map: &MemoryMap,
    input: Frame,
    step: impl FnOnce(&mut NativeSession<E>, &mut retroflux_core::Host<'_>) -> Result<Step, CoreError>,
) -> Result<Entry, CoreError> {
    let transcript = Transcript::default();
    transcript.with_host(input, |host| step(session, host))?;
    Ok(Entry {
        input,
        output: transcript.digest(),
        machine: observe::machine(session, map)?,
    })
}

#[cfg(test)]
mod tests;
