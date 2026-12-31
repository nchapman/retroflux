//! Real-time playback without an event loop, devices, or a particular core adapter.
//!
//! Keep one [`Player`] on the session's owner thread. Configure it during load
//! through [`Player::host`] (or supply the initial mode with [`Player::configure`]).
//! Apply commands between steps, wake at [`Player::deadline`], and call
//! [`Player::tick`]. Send the returned frame receiver to any presentation host.
//! The caller owns the session, so it can access optional capabilities between
//! ticks and perform final capture and teardown even after a clean shutdown.

use std::borrow::BorrowMut;
use std::time::{Duration, Instant};

use retroflux_core::{
    AudioSink, AvInfo, AvSink, Host, InputSource, RumbleMotor, Session, Step, VideoSink,
};
use retroflux_runtime::PlaybackClock;
use retroflux_video::{FramePublisher, FrameReceiver, frame_channel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Pause,
    Resume,
    /// Schedule one immediate step, then stay paused. Tick before the next command.
    Advance,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Playing,
    Paused,
    Advancing,
    Finished,
}

/// Cumulative measurements, independent of how often the client draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub steps: usize,
    pub stalls: usize,
    pub worst_late: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick {
    /// False for an early wake, a paused player or a finished session.
    pub stepped: bool,
    /// A new image or geometry is available. Includes the last step on shutdown.
    pub published: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum Error<E> {
    #[error("missing initial AV settings")]
    Unconfigured,
    #[error("{0}")]
    Step(E),
    #[error("{0}")]
    Video(&'static str),
    #[error("invalid frame deadline")]
    Deadline,
}

/// Default for players without rumble or core notifications.
pub struct NoFeedback;

impl AvSink for NoFeedback {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }
}

struct Output<F> {
    clock: PlaybackClock,
    feedback: F,
}

impl<F: AvSink> AvSink for Output<F> {
    fn configure(&mut self, info: AvInfo) -> bool {
        let mut next = self.clock.clone();
        if !next.configure(info) || !self.feedback.configure(info) {
            return false;
        }
        self.clock = next;
        true
    }

    fn supports_rumble(&self) -> bool {
        self.feedback.supports_rumble()
    }

    fn rumble_needs_refresh(&self, port: u32, motor: RumbleMotor) -> bool {
        self.feedback.rumble_needs_refresh(port, motor)
    }

    fn set_rumble(&mut self, port: u32, motor: RumbleMotor, strength: u16) -> bool {
        self.feedback.set_rumble(port, motor, strength)
    }

    fn message(&mut self, text: &str, frames: u32) -> bool {
        self.feedback.message(text, frames)
    }
}

pub struct Player<F = NoFeedback, V = FramePublisher> {
    output: Output<F>,
    video: V,
    state: State,
    due: Instant,
    stats: Stats,
}

impl Player {
    pub fn new(now: Instant) -> (Self, FrameReceiver) {
        Self::with_feedback(now, NoFeedback)
    }
}

impl<F: AvSink> Player<F> {
    /// Forward mode negotiation, messages and rumble to a host service. No
    /// `Send` bound is required on this service or on the session.
    pub fn with_feedback(now: Instant, feedback: F) -> (Self, FrameReceiver) {
        let (video, frames) = frame_channel();
        let player = Self {
            output: Output {
                clock: PlaybackClock::default(),
                feedback,
            },
            video,
            state: State::Playing,
            due: now,
            stats: Stats::default(),
        };
        (player, frames)
    }

    /// Wrap the publisher on the session thread before configuring a session.
    /// The adapter can offer graphics services while the player still owns
    /// publication, pacing, and capture of the retained image.
    pub fn map_video<V: VideoSink + BorrowMut<FramePublisher>>(
        self,
        wrap: impl FnOnce(FramePublisher) -> V,
    ) -> Player<F, V> {
        Player {
            output: self.output,
            video: wrap(self.video),
            state: self.state,
            due: self.due,
            stats: self.stats,
        }
    }
}

impl<F: AvSink, V: VideoSink + BorrowMut<FramePublisher>> Player<F, V> {
    /// Configure the adapter or inspect its transport statistics.
    pub fn video_sink_mut(&mut self) -> &mut V {
        &mut self.video
    }

    /// Use the same video and AV services for load, reset, restore and close.
    pub fn host<'a>(
        &'a mut self,
        audio: &'a mut dyn AudioSink,
        input: &'a mut dyn InputSource,
    ) -> Host<'a> {
        Host {
            video: &mut self.video,
            av: &mut self.output,
            audio,
            input,
        }
    }

    #[must_use]
    pub fn configure(&mut self, mode: AvInfo) -> bool {
        self.output.configure(mode)
    }

    pub fn mode(&self) -> Option<AvInfo> {
        self.output.clock.current()
    }

    pub fn video(&self) -> &FramePublisher {
        self.video.borrow()
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// No deadline means to wait for commands, not to spin.
    pub fn deadline(&self) -> Option<Instant> {
        matches!(self.state, State::Playing | State::Advancing).then_some(self.due)
    }

    pub fn command(&mut self, command: Command, now: Instant) {
        if self.state == State::Finished {
            return;
        }
        self.state = match command {
            Command::Pause => State::Paused,
            Command::Resume => State::Playing,
            Command::Advance => State::Advancing,
            Command::Stop => State::Finished,
        };
        self.restart(now);
    }

    /// Rebase after a discontinuity (e.g. state load), or defer the next
    /// step until an audio queue drains. Never consumes an input frame.
    pub fn restart(&mut self, due: Instant) {
        self.output.clock.restart();
        self.due = due;
    }

    /// Set a fast-forward ratio, zero for unpaced execution, or None for normal speed.
    pub fn set_speed(&mut self, ratio: Option<f32>, now: Instant) {
        self.output.clock.set_speed(ratio);
        self.restart(now);
    }

    /// Run at most one due step. A step or publication error ends playback.
    pub fn tick<S: Session>(
        &mut self,
        now: Instant,
        session: &mut S,
        audio: &mut dyn AudioSink,
        input: &mut dyn InputSource,
    ) -> Result<Tick, Error<S::Error>> {
        self.tick_with(now, audio, input, |mut host, _, _| session.step(&mut host))
    }

    /// As [`Self::tick`], with a wrapper for per-step input recording, audio
    /// synchronization, etc. The callback receives the mode at step start and
    /// whether the clock detected a stall. It must execute exactly one step.
    /// Frames are published with the *final* negotiated geometry.
    pub fn tick_with<E>(
        &mut self,
        now: Instant,
        audio: &mut dyn AudioSink,
        input: &mut dyn InputSource,
        step: impl FnOnce(Host<'_>, AvInfo, bool) -> Result<Step, E>,
    ) -> Result<Tick, Error<E>> {
        if self.deadline().is_none_or(|due| now < due) {
            return Ok(Tick::default());
        }
        let mode = self.mode().ok_or(Error::Unconfigured)?;
        let stalled = self.output.clock.stalled(now);
        let late = self.output.clock.lateness(now);
        let manual = self.state == State::Advancing;
        // Never retry a partially executed step, even if publication fails.
        self.state = State::Finished;
        let result = step(self.host(audio, input), mode, stalled).map_err(Error::Step)?;
        let geometry = self.mode().unwrap().geometry;
        let published = self
            .video
            .borrow_mut()
            .publish_sampled(geometry, now)
            .map_err(Error::Video)?;
        self.stats.steps += 1;
        self.stats.stalls += usize::from(stalled);
        self.stats.worst_late = self.stats.worst_late.max(late);
        if result == Step::Continue {
            if manual {
                self.state = State::Paused;
            } else {
                self.due = self
                    .output
                    .clock
                    .next_deadline(now)
                    .ok_or(Error::Deadline)?;
                self.state = State::Playing;
            }
        }
        Ok(Tick {
            stepped: true,
            published,
        })
    }
}
